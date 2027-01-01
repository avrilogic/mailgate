//! Stores audit entries in PostgreSQL.

use mailgate_core::audit::{self, Entry, Filter, Outcome};
use mailgate_core::kernel::{Actor, Result, Time, async_trait, fault};
use sqlx::postgres::PgRow;
use sqlx::{PgPool, Row};

pub struct Store(PgPool);

impl Store {
    pub fn new(db: PgPool) -> Store {
        Store(db)
    }
}

fn restore(row: &PgRow) -> Result<Entry> {
    let name: &str = row.try_get("outcome")?;
    let outcome = Outcome::ALL.into_iter().find(|o| o.name() == name);
    Ok(Entry {
        id: row.try_get("id")?,
        account: row.try_get("account_id")?,
        at: row.try_get("at")?,
        connection: row.try_get("connection_id")?,
        action: row.try_get("action")?,
        mailbox: row.try_get("mailbox_id")?,
        object: row.try_get("object")?,
        outcome: outcome.ok_or_else(|| fault(format!("unknown outcome {name:?}")))?,
        detail: row.try_get("detail")?,
    })
}

#[async_trait]
impl audit::Store for Store {
    async fn insert(&self, e: &Entry) -> Result<()> {
        sqlx::query(
            "INSERT INTO audit_entries (id, account_id, at, connection_id, action, mailbox_id, \
             object, outcome, detail) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        )
        .bind(e.id)
        .bind(e.account)
        .bind(e.at)
        .bind(e.connection)
        .bind(&e.action)
        .bind(e.mailbox)
        .bind(&e.object)
        .bind(e.outcome.name())
        .bind(&e.detail)
        .execute(&self.0)
        .await?;
        Ok(())
    }

    async fn prune(&self, before: Time) -> Result<u64> {
        let prune = sqlx::query("DELETE FROM audit_entries WHERE at < $1").bind(before);
        Ok(prune.execute(&self.0).await?.rows_affected())
    }

    async fn list(&self, actor: &Actor, f: &Filter) -> Result<Vec<Entry>> {
        let rows = sqlx::query(
            "SELECT id, account_id, at, connection_id, action, mailbox_id, object, outcome, \
             detail FROM audit_entries WHERE account_id = $1 \
             AND ($2::uuid IS NULL OR connection_id = $2) \
             AND ($3::uuid IS NULL OR mailbox_id = $3) \
             AND ($4::uuid IS NULL OR id < $4) ORDER BY id DESC LIMIT $5",
        )
        .bind(actor.id)
        .bind(f.connection)
        .bind(f.mailbox)
        .bind(f.before)
        .bind(i64::from(f.limit));
        rows.fetch_all(&self.0).await?.iter().map(restore).collect()
    }
}

#[cfg(test)]
mod tests {
    use audit::Store as _;
    use mailgate_core::kernel::Uuid;
    use time::macros::datetime;

    use super::*;
    use crate::db::testdb;

    const AT: Time = datetime!(2026-12-29 12:00:00.000678 UTC);

    async fn account(db: &PgPool) -> Actor {
        let id = Uuid::now_v7();
        let insert = "INSERT INTO accounts (id, email, name, password_hash, is_admin, created_at) \
                      VALUES ($1, $1::text, '', '', false, now())";
        sqlx::query(insert).bind(id).execute(db).await.unwrap();
        Actor {
            id,
            ..Actor::default()
        }
    }

    #[tokio::test]
    async fn pages_filters_and_pruning() {
        testdb::with(async |db| {
            let s = Store::new(db.clone());
            let (me, other) = (account(&db).await, account(&db).await);
            let (connection, mailbox) = (Some(Uuid::now_v7()), Some(Uuid::now_v7()));
            let entry = |actor: &Actor, days, connection, mailbox, outcome| Entry {
                id: Uuid::now_v7(),
                account: actor.id,
                at: AT - time::Duration::days(days),
                connection,
                action: "get_message".into(),
                mailbox,
                object: "INBOX/1".into(),
                outcome,
                detail: "no".into(),
            };
            let old = entry(&me, 2, connection, None, Outcome::Ok);
            let mid = entry(&me, 1, None, mailbox, Outcome::Refused);
            let new = entry(&me, 0, connection, mailbox, Outcome::Failed);
            let theirs = entry(&other, 0, connection, mailbox, Outcome::Ok);
            for e in [&old, &mid, &new, &theirs] {
                s.insert(e).await.unwrap();
            }

            let all = Filter {
                limit: 9,
                ..Filter::default()
            };
            let before = Some(new.id);
            for (f, want) in [
                (all, vec![&new, &mid, &old]),
                (Filter { limit: 2, ..all }, vec![&new, &mid]),
                (Filter { connection, ..all }, vec![&new, &old]),
                (Filter { mailbox, ..all }, vec![&new, &mid]),
                (Filter { before, ..all }, vec![&mid, &old]),
            ] {
                let got = s.list(&me, &f).await.unwrap();
                assert_eq!(got.iter().collect::<Vec<_>>(), want, "{f:?}");
            }

            assert_eq!(s.prune(mid.at).await.unwrap(), 1);
            assert_eq!(s.list(&me, &all).await.unwrap(), [new, mid]);
        })
        .await;
    }
}
