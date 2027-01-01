//! Stores sent reports and the installation id in PostgreSQL.

use std::collections::HashMap;

use mailgate_core::kernel::{Actor, Result, Time, Uuid, async_trait, fault};
use mailgate_core::report::{Reply, Sent, Status, Store, Target, Update};
use sqlx::PgPool;

pub struct Reports(pub PgPool);

fn known<T>(value: Option<T>, name: &str) -> Result<T> {
    value.ok_or_else(|| fault(format!("unknown value {name:?} in a stored report")))
}

#[async_trait]
impl Store for Reports {
    async fn insert(&self, s: &Sent) -> Result<()> {
        sqlx::query(
            "INSERT INTO reports (id, account_id, target, ticket_id, number, title, status, \
             issue_url, created_at, updated_at) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) \
             ON CONFLICT (target, ticket_id) DO NOTHING",
        )
        .bind(s.id)
        .bind(s.account_id)
        .bind(s.target.name())
        .bind(&s.ticket_id)
        .bind(s.number)
        .bind(&s.title)
        .bind(s.status.name())
        .bind(&s.issue_url)
        .bind(s.created_at)
        .bind(s.updated_at)
        .execute(&self.0)
        .await?;
        Ok(())
    }

    async fn list(&self, actor: &Actor) -> Result<Vec<Sent>> {
        type Row = (
            Uuid,
            String,
            String,
            i32,
            String,
            String,
            String,
            Time,
            Time,
        );
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT id, target, ticket_id, number, title, status, issue_url, created_at, updated_at \
             FROM reports WHERE account_id = $1 ORDER BY id DESC LIMIT 200",
        )
        .bind(actor.id)
        .fetch_all(&self.0)
        .await?;
        let replies: Vec<(Uuid, Time, String, String)> = sqlx::query_as(
            "SELECT r.report_id, r.at, r.text, r.author FROM report_replies r \
             JOIN reports p ON p.id = r.report_id WHERE p.account_id = $1 ORDER BY r.at",
        )
        .bind(actor.id)
        .fetch_all(&self.0)
        .await?;
        let mut of: HashMap<Uuid, Vec<Reply>> = HashMap::new();
        for (report, at, text, author) in replies {
            let at = Some(at);
            of.entry(report)
                .or_default()
                .push(Reply { text, author, at });
        }
        let restore = |r: Row| {
            let (id, target, ticket_id, number, title, status, issue_url, created_at, updated_at) =
                r;
            Ok(Sent {
                id,
                account_id: actor.id,
                target: known(Target::named(&target), &target)?,
                ticket_id,
                number,
                title,
                status: known(Status::named(&status), &status)?,
                issue_url,
                replies: of.remove(&id).unwrap_or_default(),
                created_at,
                updated_at,
            })
        };
        rows.into_iter().map(restore).collect()
    }

    async fn open(&self, target: Target) -> Result<Vec<String>> {
        let tickets = sqlx::query_scalar(
            "SELECT ticket_id FROM reports WHERE target = $1 \
             AND status NOT IN ('done', 'declined', 'deleted') ORDER BY id DESC LIMIT 1000",
        );
        Ok(tickets.bind(target.name()).fetch_all(&self.0).await?)
    }

    async fn apply(&self, target: Target, u: &Update, now: Time) -> Result<Option<Uuid>> {
        let mut tx = self.0.begin().await?;
        let row: Option<(Uuid, Uuid, String, String)> = sqlx::query_as(
            "SELECT id, account_id, status, issue_url FROM reports \
             WHERE target = $1 AND ticket_id = $2",
        )
        .bind(target.name())
        .bind(&u.ticket_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((id, account, old_status, old_issue)) = row else {
            return Ok(None); // sent before mailgate kept reports, or by someone else
        };
        let status = u.status.map_or(&*old_status, |s| s.name());
        let issue = match u.issue_url.as_str() {
            "" => &old_issue,
            issue => issue,
        };
        if (status, issue) != (&*old_status, &*old_issue) {
            sqlx::query(
                "UPDATE reports SET status = $2, issue_url = $3, updated_at = $4 WHERE id = $1",
            )
            .bind(id)
            .bind(status)
            .bind(issue)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        }
        let mut new = 0;
        for reply in &u.replies {
            let insert = sqlx::query(
                "INSERT INTO report_replies (report_id, at, text, author, digest) \
                 VALUES ($1, $2, $3, $4, md5($3)) ON CONFLICT DO NOTHING",
            )
            .bind(id)
            .bind(reply.at.unwrap_or(now))
            .bind(&reply.text)
            .bind(&reply.author);
            new += insert.execute(&mut *tx).await?.rows_affected();
        }
        tx.commit().await?;
        Ok((new > 0).then_some(account))
    }

    async fn cursor(&self) -> Result<i64> {
        let cursor = sqlx::query_scalar("SELECT cursor FROM report_cursor WHERE single");
        Ok(cursor.fetch_optional(&self.0).await?.unwrap_or(0))
    }

    async fn save_cursor(&self, cursor: i64) -> Result<()> {
        sqlx::query(
            "INSERT INTO report_cursor (single, cursor) VALUES (true, $1) \
             ON CONFLICT (single) DO UPDATE SET cursor = EXCLUDED.cursor",
        )
        .bind(cursor)
        .execute(&self.0)
        .await?;
        Ok(())
    }
}

/// Returns the id this installation has towards the author's outpost. The first
/// time it stores `candidate` as that.
pub async fn installation(db: &PgPool, candidate: &str, now: Time) -> Result<String> {
    sqlx::query(
        "INSERT INTO installation (single, id, created_at) VALUES (true, $1, $2) \
         ON CONFLICT (single) DO NOTHING",
    )
    .bind(candidate)
    .bind(now)
    .execute(db)
    .await?;
    let id = sqlx::query_scalar("SELECT id FROM installation WHERE single");
    Ok(id.fetch_one(db).await?)
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;
    use crate::db::testdb;

    #[tokio::test]
    async fn reports() {
        testdb::with(async |pool| {
            let now = datetime!(2026-12-15 12:00 UTC);
            let [a, b] = [Uuid::now_v7(), Uuid::now_v7()].map(|id| Actor {
                id,
                ..Actor::default()
            });
            for account in [&a, &b] {
                sqlx::query(
                    "INSERT INTO accounts (id, email, name, password_hash, is_admin, created_at) \
                     VALUES ($1, $1::text || '@x.test', 'A', '', false, $2)",
                )
                .bind(account.id)
                .bind(now)
                .execute(&pool)
                .await
                .unwrap();
            }
            for candidate in ["mg-1", "mg-2"] {
                let id = installation(&pool, candidate, now).await.unwrap();
                assert_eq!(id, "mg-1");
            }
            let s = Reports(pool);
            let mut sent = Sent {
                id: Uuid::now_v7(),
                account_id: a.id,
                target: Target::Operator,
                ticket_id: "t1".into(),
                number: 7,
                title: "Export fails".into(),
                status: Status::New,
                issue_url: String::new(),
                replies: Vec::new(),
                created_at: now,
                updated_at: now,
            };
            s.insert(&sent).await.unwrap();
            assert_eq!(s.list(&a).await.unwrap(), [sent.clone()]);
            assert_eq!(s.open(Target::Operator).await.unwrap(), ["t1"]);

            let reply = Reply {
                text: "Fixed in 1.4".into(),
                author: "Support".into(),
                at: Some(now),
            };
            let answered = Update {
                ticket_id: "t1".into(),
                replies: vec![reply.clone()],
                ..Update::default()
            };
            let done = Update {
                status: Some(Status::Done),
                issue_url: "https://git.example.org/1".into(),
                ..answered.clone()
            };
            let later = now + time::Duration::HOUR;
            let apply = async |target, u| s.apply(target, u, later).await.unwrap();
            assert_eq!(apply(Target::Operator, &done).await, Some(a.id));
            let again = apply(Target::Operator, &answered).await;
            assert_eq!(again, None, "the same reply twice is not new");
            let other = apply(Target::Author, &done).await;
            assert_eq!(other, None, "another target's ticket is unknown");

            sent.status = Status::Done;
            sent.issue_url = done.issue_url;
            sent.replies = vec![reply];
            sent.updated_at = later;
            assert_eq!(s.list(&a).await.unwrap(), [sent]);
            assert_eq!(s.list(&b).await.unwrap(), []);
            assert!(s.open(Target::Operator).await.unwrap().is_empty());

            assert_eq!(s.cursor().await.unwrap(), 0);
            for cursor in [41, 42] {
                s.save_cursor(cursor).await.unwrap();
                assert_eq!(s.cursor().await.unwrap(), cursor);
            }
        })
        .await;
    }
}
