use mailgate_core::kernel::{Actor, Error, Kind, Result, Time, Uuid, async_trait, refusal};
use mailgate_core::mail::{
    AttachmentFile, AttachmentInfo, Content, Draft, DraftCopy, DraftData, DraftFilter, DraftState,
    Drafts,
};
use serde::{Deserialize, Serialize};
use sqlx::postgres::{PgArguments, PgRow};
use sqlx::query::Query;
use sqlx::{PgExecutor, PgPool, Postgres, Row};

use super::word;

pub struct DraftRows(PgPool);

impl DraftRows {
    pub fn new(db: PgPool) -> DraftRows {
        DraftRows(db)
    }
}

/// The list of files is written as jsonb and read as text.
macro_rules! columns {
    ($files:literal) => {
        concat!(
            "id, account_id, version, state, to_addresses, cc_addresses, bcc_addresses, subject, \
             text, html, decided_at, decision_note, copy_uid, copy_validity, copy_error, \
             attempts, last_error, sending_since, sent_at, updated_at, ",
            $files,
            ", mailbox_id, in_reply_to, refs, message_id, connection_id, created_at"
        )
    };
}

macro_rules! select {
    ($rest:literal) => {
        concat!(
            "SELECT ",
            columns!("attachments::text"),
            " FROM drafts ",
            $rest
        )
    };
}

/// A file as the column `attachments` lists it.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Listed {
    id: Uuid,
    name: String,
    r#type: String,
    size: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    sha256: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    link: bool,
}

fn listed(files: &[AttachmentInfo]) -> Result<String> {
    let list = files.iter().cloned().map(|a| Listed {
        id: a.id,
        name: a.name,
        r#type: a.content_type,
        size: a.size,
        sha256: a.sha256,
        link: a.link,
    });
    Ok(serde_json::to_string(&list.collect::<Vec<_>>())?)
}

fn files(list: &str) -> Result<Vec<AttachmentInfo>> {
    let list: Vec<Listed> = serde_json::from_str(list)?;
    let info = |f: Listed| AttachmentInfo {
        id: f.id,
        name: f.name,
        content_type: f.r#type,
        size: f.size,
        sha256: f.sha256,
        link: f.link,
    };
    Ok(list.into_iter().map(info).collect())
}

fn restore(row: &PgRow) -> Result<Draft> {
    let text = |column: &str| row.try_get::<String, _>(column);
    let list = |column: &str| row.try_get::<Vec<String>, _>(column);
    Ok(Draft::restore(DraftData {
        id: row.try_get("id")?,
        mailbox_id: row.try_get("mailbox_id")?,
        account_id: row.try_get("account_id")?,
        version: row.try_get("version")?,
        state: word(row, "state", DraftState::parse)?,
        content: Content {
            to: list("to_addresses")?,
            cc: list("cc_addresses")?,
            bcc: list("bcc_addresses")?,
            subject: text("subject")?,
            text: text("text")?,
            html: text("html")?,
        },
        in_reply_to: text("in_reply_to")?,
        references: list("refs")?,
        message_id: text("message_id")?,
        connection: row.try_get("connection_id")?,
        decided_at: row.try_get("decided_at")?,
        decision_note: text("decision_note")?,
        attachments: files(row.try_get("attachments")?)?,
        copy: DraftCopy {
            uid: row.try_get::<i64, _>("copy_uid")?.try_into()?,
            validity: row.try_get::<i64, _>("copy_validity")?.try_into()?,
        },
        copy_error: text("copy_error")?,
        attempts: row.try_get("attempts")?,
        last_error: text("last_error")?,
        sending_since: row.try_get("sending_since")?,
        sent_at: row.try_get("sent_at")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    }))
}

/// Which draft as $1 to $3, and everything that may change as $4 to $21.
fn bound<'q>(
    sql: &'static str,
    account: Uuid,
    d: &'q DraftData,
) -> Result<Query<'q, Postgres, PgArguments>> {
    let c = &d.content;
    Ok(sqlx::query(sql)
        .bind(d.id)
        .bind(account)
        .bind(d.version)
        .bind(d.state.as_str())
        .bind(&c.to)
        .bind(&c.cc)
        .bind(&c.bcc)
        .bind(&c.subject)
        .bind(&c.text)
        .bind(&c.html)
        .bind(d.decided_at)
        .bind(&d.decision_note)
        .bind(i64::from(d.copy.uid))
        .bind(i64::from(d.copy.validity))
        .bind(&d.copy_error)
        .bind(d.attempts)
        .bind(&d.last_error)
        .bind(d.sending_since)
        .bind(d.sent_at)
        .bind(d.updated_at)
        .bind(listed(&d.attachments)?))
}

fn changed() -> Error {
    refusal(
        Kind::Conflict,
        "the draft was changed in the meantime; read it again",
    )
}

/// Writes the draft if nobody changed it since it was read.
pub(super) async fn save(db: impl PgExecutor<'_>, actor: &Actor, d: &Draft) -> Result<Draft> {
    let save = bound(
        concat!(
            "UPDATE drafts SET version = version + 1, state = $4, to_addresses = $5, \
             cc_addresses = $6, bcc_addresses = $7, subject = $8, text = $9, html = $10, \
             decided_at = $11, decision_note = $12, copy_uid = $13, copy_validity = $14, \
             copy_error = $15, attempts = $16, last_error = $17, sending_since = $18, \
             sent_at = $19, updated_at = $20, attachments = $21::text::jsonb \
             WHERE id = $1 AND account_id = $2 AND version = $3 RETURNING ",
            columns!("attachments::text")
        ),
        actor.id,
        d.data(),
    )?;
    restore(&save.fetch_optional(db).await?.ok_or_else(changed)?)
}

#[async_trait]
impl Drafts for DraftRows {
    async fn insert_draft(&self, d: &Draft) -> Result<()> {
        let d = d.data();
        let insert = bound(
            concat!(
                "INSERT INTO drafts (",
                columns!("attachments"),
                ") VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, \
                 $17, $18, $19, $20, $21::text::jsonb, $22, $23, $24, $25, $26, $27)"
            ),
            d.account_id,
            d,
        )?;
        let insert = insert
            .bind(d.mailbox_id)
            .bind(&d.in_reply_to)
            .bind(&d.references)
            .bind(&d.message_id)
            .bind(d.connection)
            .bind(d.created_at);
        insert.execute(&self.0).await?;
        Ok(())
    }

    async fn get_draft(&self, actor: &Actor, id: Uuid) -> Result<Draft> {
        let get = sqlx::query(select!("WHERE id = $1 AND account_id = $2"));
        let get = get.bind(id).bind(actor.id);
        let missing = || refusal(Kind::NotFound, "there is no such draft");
        restore(&get.fetch_optional(&self.0).await?.ok_or_else(missing)?)
    }

    async fn save_draft(&self, actor: &Actor, d: &Draft) -> Result<Draft> {
        save(&self.0, actor, d).await
    }

    async fn delete_draft(&self, actor: &Actor, d: &Draft) -> Result<()> {
        let sql = "DELETE FROM drafts WHERE id = $1 AND account_id = $2 AND version = $3";
        let d = d.data();
        let delete = sqlx::query(sql).bind(d.id).bind(actor.id).bind(d.version);
        match delete.execute(&self.0).await?.rows_affected() {
            0 => Err(changed()),
            _ => Ok(()),
        }
    }

    async fn save_draft_files(
        &self,
        actor: &Actor,
        d: &Draft,
        add: &[AttachmentFile],
        remove: &[Uuid],
    ) -> Result<Draft> {
        let mut tx = self.0.begin().await?;
        let saved = save(&mut *tx, actor, d).await?;
        for f in add {
            let sql = "INSERT INTO draft_files (id, draft_id, account_id, data) \
                       VALUES ($1, $2, $3, $4)";
            let insert = sqlx::query(sql).bind(f.info.id).bind(d.data().id);
            let insert = insert.bind(actor.id).bind(&f.data);
            insert.execute(&mut *tx).await?;
        }
        for id in remove {
            for sql in [
                "DELETE FROM draft_files WHERE id = $1 AND account_id = $2",
                "DELETE FROM shared_files WHERE id = $1 AND account_id = $2",
            ] {
                let delete = sqlx::query(sql).bind(id).bind(actor.id);
                delete.execute(&mut *tx).await?;
            }
        }
        tx.commit().await?;
        Ok(saved)
    }

    async fn draft_files(&self, actor: &Actor, draft: Uuid) -> Result<Vec<(Uuid, Vec<u8>)>> {
        let sql = "SELECT id, data FROM draft_files WHERE draft_id = $1 AND account_id = $2";
        let files = sqlx::query_as(sql).bind(draft).bind(actor.id);
        Ok(files.fetch_all(&self.0).await?)
    }

    async fn sent_without_approval(
        &self,
        actor: &Actor,
        mailbox: Uuid,
        since: Time,
    ) -> Result<i64> {
        let sql = "SELECT count(*) FROM drafts \
                   WHERE account_id = $1 AND mailbox_id = $2 AND state = 'sent' AND sent_at >= $3 \
                   AND decision_note IN ('allowlist', 'direct')";
        let count = sqlx::query_scalar(sql).bind(actor.id).bind(mailbox);
        Ok(count.bind(since).fetch_one(&self.0).await?)
    }

    // No mailbox means all, no states every state.
    async fn list_drafts(&self, actor: &Actor, f: &DraftFilter) -> Result<Vec<Draft>> {
        let sql = select!(
            "WHERE account_id = $1 \
             AND ($2::uuid IS NULL OR mailbox_id = $2) \
             AND (cardinality($3::text[]) = 0 OR state = ANY($3::text[])) \
             AND ($4::uuid IS NULL OR id < $4) \
             ORDER BY id DESC LIMIT $5"
        );
        let states: Vec<&str> = f.states.iter().map(|s| s.as_str()).collect();
        let list = sqlx::query(sql).bind(actor.id).bind(f.mailbox).bind(states);
        let rows = list.bind(f.before).bind(f.limit).fetch_all(&self.0).await?;
        rows.iter().map(restore).collect()
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::mailboxes::tests::mailbox;
    use super::super::tests::{account, at, count, run};
    use super::*;
    use crate::db::testdb;

    fn file(name: &str, sha256: &str, link: bool) -> AttachmentInfo {
        AttachmentInfo {
            id: Uuid::now_v7(),
            name: name.into(),
            content_type: "text/plain".into(),
            size: 5,
            sha256: sha256.into(),
            link,
        }
    }

    /// A draft with every field filled.
    fn full(account: Uuid, mailbox: Uuid) -> DraftData {
        let list = |s: &str| vec![s.to_owned(), format!("2{s}")];
        DraftData {
            id: Uuid::now_v7(),
            mailbox_id: mailbox,
            account_id: account,
            version: 4,
            state: DraftState::Failed,
            content: Content {
                to: list("to@example.org"),
                cc: list("cc@example.org"),
                bcc: list("bcc@example.org"),
                subject: "Grüße \"x\" {1,2}".into(),
                text: "a\r\nb".into(),
                html: "<p>a</p>".into(),
            },
            in_reply_to: "<2@example.org>".into(),
            references: list("<1@example.org>"),
            message_id: "<3@example.org>".into(),
            connection: Some(Uuid::now_v7()),
            decided_at: Some(at(1)),
            decision_note: "direct".into(),
            attachments: vec![file("ä <&>.txt", "00ff", true), file("b", "", false)],
            copy: DraftCopy {
                uid: u32::MAX,
                validity: 7,
            },
            copy_error: "no folder".into(),
            attempts: 2,
            last_error: "broken".into(),
            sending_since: Some(at(2)),
            sent_at: Some(at(3)),
            created_at: at(0),
            updated_at: at(4),
        }
    }

    /// A stored draft as somebody writes it.
    pub async fn draft(db: &PgPool, account: Uuid, mailbox: Uuid) -> Draft {
        let d = Draft::restore(DraftData {
            version: 1,
            state: DraftState::Draft,
            attachments: Vec::new(),
            ..full(account, mailbox)
        });
        DraftRows::new(db.clone()).insert_draft(&d).await.unwrap();
        d
    }

    fn refused<T>(done: Result<T>) -> Option<Kind> {
        done.err().and_then(|e| e.kind())
    }

    #[tokio::test]
    async fn round_trip_and_version() {
        testdb::with(async |db| {
            let (ada, bob) = (account(&db).await, account(&db).await);
            let first = mailbox(&db, ada.id).await;
            let s = DraftRows::new(db.clone());
            let mut d = full(ada.id, first);
            s.insert_draft(&Draft::restore(d.clone())).await.unwrap();
            assert_eq!(s.get_draft(&ada, d.id).await.unwrap().data(), &d);

            // What does not change stays, everything else goes.
            d.state = DraftState::Draft;
            d.content = Content::default();
            (d.decided_at, d.sending_since, d.sent_at) = (None, None, None);
            (d.copy, d.attempts) = (DraftCopy::default(), 0);
            for text in [&mut d.decision_note, &mut d.copy_error, &mut d.last_error] {
                text.clear();
            }
            d.attachments.clear();
            d.updated_at = at(9);
            let stale = Draft::restore(d.clone());
            let saved = s.save_draft(&ada, &stale).await.unwrap();
            d.version += 1;
            assert_eq!(saved.data(), &d);
            assert_eq!(s.get_draft(&ada, d.id).await.unwrap().data(), &d);

            for (actor, d) in [(&ada, &stale), (&bob, &saved)] {
                let e = s.save_draft(actor, d).await;
                assert_eq!(refused(e), Some(Kind::Conflict));
                let e = s.delete_draft(actor, d).await;
                assert_eq!(refused(e), Some(Kind::Conflict));
            }
            let e = s.get_draft(&bob, d.id).await;
            assert_eq!(refused(e), Some(Kind::NotFound));
            s.delete_draft(&ada, &saved).await.unwrap();
            let e = s.get_draft(&ada, d.id).await;
            assert_eq!(refused(e), Some(Kind::NotFound));
        })
        .await;
    }

    /// The list of files, as the version of this service in Go writes it.
    #[test]
    fn the_list_of_files() {
        let id = Uuid::from_u128(1);
        let list = [
            AttachmentInfo {
                id,
                ..file("a", "00ff", true)
            },
            AttachmentInfo {
                id,
                ..file("b", "", false)
            },
        ];
        let json = concat!(
            r#"[{"id":"00000000-0000-0000-0000-000000000001","name":"a","type":"text/plain","#,
            r#""size":5,"sha256":"00ff","link":true},"#,
            r#"{"id":"00000000-0000-0000-0000-000000000001","name":"b","type":"text/plain","#,
            r#""size":5}]"#
        );
        assert_eq!(listed(&list).unwrap(), json);
        assert_eq!(files(json).unwrap(), list);
        assert_eq!(listed(&[]).unwrap(), "[]");
    }

    #[tokio::test]
    async fn files_go_with_the_draft() {
        testdb::with(async |db| {
            let (ada, bob) = (account(&db).await, account(&db).await);
            let d = draft(&db, ada.id, mailbox(&db, ada.id).await).await;
            let s = DraftRows::new(db.clone());
            let add = ["a", "b"].map(|name| AttachmentFile {
                info: file(name, "", false),
                data: name.as_bytes().to_vec(),
            });
            let new = s.save_draft_files(&ada, &d, &add, &[]).await.unwrap();
            // A change that comes too late leaves no file behind.
            let late = [AttachmentFile {
                info: file("c", "", false),
                data: vec![1],
            }];
            let e = s.save_draft_files(&ada, &d, &late, &[add[0].info.id]).await;
            assert_eq!(refused(e), Some(Kind::Conflict));

            let id = d.data().id;
            let mut files = s.draft_files(&ada, id).await.unwrap();
            files.sort();
            assert_eq!(files, add.each_ref().map(|f| (f.info.id, f.data.clone())));
            assert!(s.draft_files(&bob, id).await.unwrap().is_empty());

            let remove = [add[0].info.id];
            let new = s.save_draft_files(&ada, &new, &[], &remove).await.unwrap();
            let files = s.draft_files(&ada, id).await.unwrap();
            assert_eq!(files, [(add[1].info.id, b"b".to_vec())]);
            s.delete_draft(&ada, &new).await.unwrap();
            assert_eq!(count(&db, "SELECT count(*) FROM draft_files").await, 0);
        })
        .await;
    }

    #[tokio::test]
    async fn lists_and_counts() {
        testdb::with(async |db| {
            let (ada, bob) = (account(&db).await, account(&db).await);
            let (one, two) = (mailbox(&db, ada.id).await, mailbox(&db, ada.id).await);
            let s = DraftRows::new(db.clone());
            let mut ids = Vec::new();
            for (mailbox, state) in [
                (one, DraftState::Draft),
                (one, DraftState::Waiting),
                (two, DraftState::Waiting),
                (two, DraftState::Sent),
            ] {
                let d = DraftData {
                    state,
                    ..full(ada.id, mailbox)
                };
                ids.push(d.id);
                s.insert_draft(&Draft::restore(d)).await.unwrap();
            }
            let all = DraftFilter {
                limit: 9,
                ..DraftFilter::default()
            };
            let waiting = vec![DraftState::Waiting, DraftState::Rejected];
            for (f, want) in [
                (all.clone(), &[3, 2, 1, 0][..]),
                (
                    DraftFilter {
                        limit: 2,
                        ..all.clone()
                    },
                    &[3, 2],
                ),
                (
                    DraftFilter {
                        mailbox: Some(one),
                        ..all.clone()
                    },
                    &[1, 0],
                ),
                (
                    DraftFilter {
                        states: waiting,
                        ..all.clone()
                    },
                    &[2, 1],
                ),
                (
                    DraftFilter {
                        before: Some(ids[2]),
                        ..all.clone()
                    },
                    &[1, 0],
                ),
            ] {
                let list = s.list_drafts(&ada, &f).await.unwrap();
                let list: Vec<Uuid> = list.iter().map(|d| d.data().id).collect();
                let want: Vec<Uuid> = want.iter().map(|i: &usize| ids[*i]).collect();
                assert_eq!(list, want, "{f:?}");
            }
            assert!(s.list_drafts(&bob, &all).await.unwrap().is_empty());

            // `full` went out at 3 without approval.
            let sent = async |mailbox, since| {
                let n = s.sent_without_approval(&ada, mailbox, at(since)).await;
                n.unwrap()
            };
            assert_eq!((sent(two, 3).await, sent(two, 4).await), (1, 0));
            assert_eq!(sent(one, 0).await, 0);
            run(&db, "UPDATE drafts SET decision_note = ''").await;
            assert_eq!(sent(two, 0).await, 0, "approved by the owner");
        })
        .await;
    }
}
