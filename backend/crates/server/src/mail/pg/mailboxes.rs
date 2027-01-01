use mailgate_core::kernel::{Actor, Error, Kind, Result, Uuid, async_trait, refusal};
use mailgate_core::mail::{
    Level, Mailbox, MailboxData, Security, SentCopy, Server, Settings, Store,
};
use sqlx::postgres::{PgArguments, PgRow};
use sqlx::query::Query;
use sqlx::{PgPool, Postgres, Row};

use super::word;

pub struct Mailboxes(PgPool);

impl Mailboxes {
    pub fn new(db: PgPool) -> Mailboxes {
        Mailboxes(db)
    }
}

macro_rules! columns {
    () => {
        "id, account_id, version, name, address, username, imap_host, imap_port, imap_security, \
         smtp_host, smtp_port, smtp_security, secret, send_level, allowlist, sent_copy, \
         drafts_folder, sent_folder, checked_at, check_error, updated_at, daily_limit, created_at"
    };
}

fn restore(row: &PgRow) -> Result<Mailbox> {
    let text = |column: &str| row.try_get::<String, _>(column);
    Ok(Mailbox::restore(MailboxData {
        id: row.try_get("id")?,
        account_id: row.try_get("account_id")?,
        version: row.try_get("version")?,
        settings: Settings {
            name: text("name")?,
            address: text("address")?,
            username: text("username")?,
            imap: Server {
                host: text("imap_host")?,
                port: row.try_get("imap_port")?,
                security: word(row, "imap_security", Security::parse)?,
            },
            smtp: Server {
                host: text("smtp_host")?,
                port: row.try_get("smtp_port")?,
                security: word(row, "smtp_security", Security::parse)?,
            },
            level: word(row, "send_level", Level::parse)?,
            allowlist: row.try_get("allowlist")?,
            sent_copy: word(row, "sent_copy", SentCopy::parse)?,
            daily_limit: row.try_get("daily_limit")?,
            drafts_folder: text("drafts_folder")?,
            sent_folder: text("sent_folder")?,
        },
        secret: row.try_get("secret")?,
        checked_at: row.try_get("checked_at")?,
        check_error: text("check_error")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    }))
}

/// Which mailbox as $1 to $3, and everything that may change as $4 to $22.
fn bound<'q>(
    sql: &'static str,
    account: Uuid,
    d: &'q MailboxData,
) -> Query<'q, Postgres, PgArguments> {
    let s = &d.settings;
    sqlx::query(sql)
        .bind(d.id)
        .bind(account)
        .bind(d.version)
        .bind(&s.name)
        .bind(&s.address)
        .bind(&s.username)
        .bind(&s.imap.host)
        .bind(s.imap.port)
        .bind(s.imap.security.as_str())
        .bind(&s.smtp.host)
        .bind(s.smtp.port)
        .bind(s.smtp.security.as_str())
        .bind(&d.secret)
        .bind(s.level.as_str())
        .bind(&s.allowlist)
        .bind(s.sent_copy.as_str())
        .bind(&s.drafts_folder)
        .bind(&s.sent_folder)
        .bind(d.checked_at)
        .bind(&d.check_error)
        .bind(d.updated_at)
        .bind(s.daily_limit)
}

fn changed() -> Error {
    refusal(
        Kind::Conflict,
        "the mailbox was changed in the meantime; reload it",
    )
}

#[async_trait]
impl Store for Mailboxes {
    async fn insert_mailbox(&self, m: &Mailbox) -> Result<()> {
        let d = m.data();
        let insert = bound(
            concat!(
                "INSERT INTO mailboxes (",
                columns!(),
                ") VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, \
                 $17, $18, $19, $20, $21, $22, $23)"
            ),
            d.account_id,
            d,
        );
        insert.bind(d.created_at).execute(&self.0).await?;
        Ok(())
    }

    async fn get_mailbox(&self, actor: &Actor, id: Uuid) -> Result<Mailbox> {
        let sql = concat!(
            "SELECT ",
            columns!(),
            " FROM mailboxes WHERE id = $1 AND account_id = $2"
        );
        let get = sqlx::query(sql).bind(id).bind(actor.id);
        let row = get.fetch_optional(&self.0).await?;
        let missing = || refusal(Kind::NotFound, "there is no such mailbox");
        restore(&row.ok_or_else(missing)?)
    }

    async fn save_mailbox(&self, actor: &Actor, m: &Mailbox) -> Result<Mailbox> {
        let save = bound(
            concat!(
                "UPDATE mailboxes SET version = version + 1, name = $4, address = $5, \
                 username = $6, imap_host = $7, imap_port = $8, imap_security = $9, \
                 smtp_host = $10, smtp_port = $11, smtp_security = $12, secret = $13, \
                 send_level = $14, allowlist = $15, sent_copy = $16, drafts_folder = $17, \
                 sent_folder = $18, checked_at = $19, check_error = $20, updated_at = $21, \
                 daily_limit = $22 \
                 WHERE id = $1 AND account_id = $2 AND version = $3 RETURNING ",
                columns!()
            ),
            actor.id,
            m.data(),
        );
        restore(&save.fetch_optional(&self.0).await?.ok_or_else(changed)?)
    }

    async fn delete_mailbox(&self, actor: &Actor, m: &Mailbox) -> Result<()> {
        let sql = "DELETE FROM mailboxes WHERE id = $1 AND account_id = $2 AND version = $3";
        let d = m.data();
        let delete = sqlx::query(sql).bind(d.id).bind(actor.id).bind(d.version);
        match delete.execute(&self.0).await?.rows_affected() {
            0 => Err(changed()),
            _ => Ok(()),
        }
    }

    async fn list_mailboxes(&self, actor: &Actor) -> Result<Vec<Mailbox>> {
        let sql = concat!(
            "SELECT ",
            columns!(),
            " FROM mailboxes WHERE account_id = $1 ORDER BY lower(name), id"
        );
        let rows = sqlx::query(sql).bind(actor.id).fetch_all(&self.0).await?;
        rows.iter().map(restore).collect()
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::tests::{account, at};
    use super::*;
    use crate::db::testdb;

    /// A mailbox with every field filled.
    fn full(account: Uuid) -> MailboxData {
        let server = |host: &str, port, security| Server {
            host: host.into(),
            port,
            security,
        };
        MailboxData {
            id: Uuid::now_v7(),
            account_id: account,
            version: 3,
            settings: Settings {
                name: "Work".into(),
                address: "ada@example.org".into(),
                username: "ada".into(),
                imap: server("imap.example.org", 993, Security::Tls),
                smtp: server("smtp.example.org", 587, Security::StartTls),
                level: Level::Direct,
                allowlist: vec!["@example.org".into(), "b@example.com".into()],
                sent_copy: SentCopy::Server,
                daily_limit: 25,
                drafts_folder: "Entwürfe".into(),
                sent_folder: "Gesendet".into(),
            },
            secret: vec![0, 1, 255],
            checked_at: Some(at(1)),
            check_error: "no answer".into(),
            created_at: at(0),
            updated_at: at(2),
        }
    }

    /// A stored one.
    pub async fn mailbox(db: &PgPool, account: Uuid) -> Uuid {
        let d = full(account);
        let id = d.id;
        let store = Mailboxes::new(db.clone());
        store.insert_mailbox(&Mailbox::restore(d)).await.unwrap();
        id
    }

    #[tokio::test]
    async fn round_trip_and_version() {
        testdb::with(async |db| {
            let (ada, bob) = (account(&db).await, account(&db).await);
            let s = Mailboxes::new(db.clone());
            let mut d = full(ada.id);
            s.insert_mailbox(&Mailbox::restore(d.clone()))
                .await
                .unwrap();
            let read = s.get_mailbox(&ada, d.id).await.unwrap();
            assert_eq!(read.data(), &d);

            // All that may change, and nothing where nothing is.
            d.settings = Settings {
                name: "art".into(),
                imap: Server {
                    port: 143,
                    security: Security::StartTls,
                    ..d.settings.smtp.clone()
                },
                smtp: Server {
                    port: 465,
                    ..d.settings.imap.clone()
                },
                ..Settings::default()
            };
            (d.secret, d.checked_at, d.check_error) = (vec![7], None, String::new());
            d.updated_at = at(9);
            let m = Mailbox::restore(d.clone());
            let saved = s.save_mailbox(&ada, &m).await.unwrap();
            d.version += 1;
            assert_eq!(saved.data(), &d);
            assert_eq!(s.get_mailbox(&ada, d.id).await.unwrap().data(), &d);

            let other = mailbox(&db, ada.id).await;
            let list = s.list_mailboxes(&ada).await.unwrap();
            let ids: Vec<Uuid> = list.iter().map(|m| m.data().id).collect();
            assert_eq!(ids, [d.id, other], "by name, whatever its case");

            // Somebody who read it before, and somebody else.
            let refused = |e: Option<Error>| e.and_then(|e| e.kind());
            for (actor, m) in [(&ada, &m), (&bob, &saved)] {
                let e = s.save_mailbox(actor, m).await.err();
                assert_eq!(refused(e), Some(Kind::Conflict));
                let e = s.delete_mailbox(actor, m).await.err();
                assert_eq!(refused(e), Some(Kind::Conflict));
            }
            let e = s.get_mailbox(&bob, d.id).await.err();
            assert_eq!(refused(e), Some(Kind::NotFound));
            assert!(s.list_mailboxes(&bob).await.unwrap().is_empty());

            s.delete_mailbox(&ada, &saved).await.unwrap();
            let e = s.get_mailbox(&ada, d.id).await.err();
            assert_eq!(refused(e), Some(Kind::NotFound));
        })
        .await;
    }
}
