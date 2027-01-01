use mailgate_core::kernel::{Actor, Error, Kind, Result, Time, Uuid, async_trait, fault, refusal};
use mailgate_core::mail::{
    AttachmentInfo, Draft, Upload, UploadData, UploadState, Uploads, no_space,
};
use sqlx::postgres::{PgArguments, PgRow};
use sqlx::query::Query;
use sqlx::{PgConnection, PgPool, Postgres, Row};

use super::{drafts, shared, word};

pub struct UploadRows(PgPool);

impl UploadRows {
    pub fn new(db: PgPool) -> UploadRows {
        UploadRows(db)
    }
}

macro_rules! columns {
    () => {
        "id, account_id, version, name, content_type, size, sha256, state, attempt, file, \
         reserved, receiving_since, expires_at, connection_id, token_hash, want_size, \
         want_sha256, created_at"
    };
}

macro_rules! select {
    ($rest:literal) => {
        concat!("SELECT ", columns!(), " FROM uploads ", $rest)
    };
}

fn restore(row: Option<PgRow>) -> Result<Upload> {
    let missing = || {
        refusal(
            Kind::NotFound,
            "there is no such upload, or it has expired; make a new one with create_upload",
        )
    };
    let row = row.ok_or_else(missing)?;
    Ok(Upload::restore(UploadData {
        id: row.try_get("id")?,
        account_id: row.try_get("account_id")?,
        connection: row.try_get("connection_id")?,
        version: row.try_get("version")?,
        token_hash: row.try_get("token_hash")?,
        name: row.try_get("name")?,
        content_type: row.try_get("content_type")?,
        want_size: row.try_get("want_size")?,
        want_sha256: row.try_get("want_sha256")?,
        size: row.try_get("size")?,
        sha256: row.try_get("sha256")?,
        state: word(&row, "state", UploadState::parse)?,
        attempt: row.try_get("attempt")?,
        file: row.try_get("file")?,
        reserved: row.try_get("reserved")?,
        receiving_since: row.try_get("receiving_since")?,
        created_at: row.try_get("created_at")?,
        expires_at: row.try_get("expires_at")?,
    }))
}

/// Which upload as $1 to $3, and everything that may change as $4 to $13.
fn bound<'q>(sql: &'static str, d: &'q UploadData) -> Query<'q, Postgres, PgArguments> {
    sqlx::query(sql)
        .bind(d.id)
        .bind(d.account_id)
        .bind(d.version)
        .bind(&d.name)
        .bind(&d.content_type)
        .bind(d.size)
        .bind(&d.sha256)
        .bind(d.state.as_str())
        .bind(d.attempt)
        .bind(d.file)
        .bind(d.reserved)
        .bind(d.receiving_since)
        .bind(d.expires_at)
}

fn changed() -> Error {
    refusal(
        Kind::Conflict,
        "the upload was used or filled by somebody else in the meantime",
    )
}

/// Writes the upload if nobody changed it since it was read, and deletes the
/// pieces that no longer belong to it. Whoever commits says `Upload::saved`.
pub(super) async fn write(tx: &mut PgConnection, u: &Upload) -> Result<()> {
    let d = u.data();
    let save = bound(
        "UPDATE uploads SET version = version + 1, name = $4, content_type = $5, size = $6, \
         sha256 = $7, state = $8, attempt = $9, file = $10, reserved = $11, \
         receiving_since = $12, expires_at = $13 \
         WHERE id = $1 AND account_id = $2 AND version = $3",
        d,
    );
    if save.execute(&mut *tx).await?.rows_affected() == 0 {
        return Err(changed());
    }
    let keep = match d.state {
        UploadState::Receiving | UploadState::Stored => d.attempt,
        UploadState::Open | UploadState::Used => 0, // which no piece has
    };
    let sql = "DELETE FROM upload_chunks WHERE upload_id = $1 AND attempt <> $2";
    let delete = sqlx::query(sql).bind(d.id).bind(keep);
    delete.execute(tx).await?;
    Ok(())
}

#[async_trait]
impl Uploads for UploadRows {
    async fn insert_upload(&self, u: &Upload, max: i64, now: Time) -> Result<()> {
        let d = u.data();
        let mut tx = self.0.begin().await?;
        // One at a time counts an account's uploads and adds one.
        let lock = sqlx::query("SELECT id FROM accounts WHERE id = $1 FOR NO KEY UPDATE");
        lock.bind(d.account_id).execute(&mut *tx).await?;
        let sql = "SELECT count(*) FROM uploads \
                   WHERE account_id = $1 AND state <> 'used' AND expires_at > $2";
        let count = sqlx::query_scalar(sql).bind(d.account_id).bind(now);
        let n: i64 = count.fetch_one(&mut *tx).await?;
        if n >= max {
            let words = format!(
                "there are {n} uploads waiting already; use them, or wait until they expire"
            );
            return Err(refusal(Kind::Exhausted, words));
        }
        let insert = bound(
            concat!(
                "INSERT INTO uploads (",
                columns!(),
                ") VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, \
                 $17, $18)"
            ),
            d,
        );
        let insert = insert
            .bind(d.connection)
            .bind(&d.token_hash)
            .bind(d.want_size)
            .bind(&d.want_sha256)
            .bind(d.created_at);
        insert.execute(&mut *tx).await?;
        Ok(tx.commit().await?)
    }

    // The token of a disabled account opens nothing.
    async fn upload_by_token(&self, token_hash: &[u8]) -> Result<Upload> {
        let sql = select!(
            "WHERE token_hash = $1 AND EXISTS (SELECT FROM accounts a \
             WHERE a.id = uploads.account_id AND a.disabled_at IS NULL)"
        );
        let find = sqlx::query(sql).bind(token_hash);
        restore(find.fetch_optional(&self.0).await?)
    }

    async fn get_upload(&self, actor: &Actor, id: Uuid) -> Result<Upload> {
        let get = sqlx::query(select!("WHERE id = $1 AND account_id = $2"));
        restore(get.bind(id).bind(actor.id).fetch_optional(&self.0).await?)
    }

    async fn save_upload(&self, u: &mut Upload) -> Result<()> {
        let mut tx = self.0.begin().await?;
        write(&mut tx, u).await?;
        tx.commit().await?;
        u.saved();
        Ok(())
    }

    async fn reserve_upload(&self, u: &mut Upload, space: i64, now: Time) -> Result<()> {
        let mut tx = self.0.begin().await?;
        // One at a time takes room for a file, until its transaction ends.
        let lock = "SELECT pg_advisory_xact_lock(hashtextextended('mailgate.files', 0))";
        sqlx::query(lock).execute(&mut *tx).await?;
        let used = shared::used_space(&mut *tx, u.data().id, now).await?;
        if used + u.data().reserved > space {
            return Err(no_space(space));
        }
        write(&mut tx, u).await?;
        tx.commit().await?;
        u.saved();
        Ok(())
    }

    // Nothing is written once another transfer took over.
    async fn add_chunk(&self, u: &Upload, n: i32, data: &[u8]) -> Result<()> {
        let sql = "INSERT INTO upload_chunks (upload_id, attempt, n, data) \
                   SELECT u.id, u.attempt, $3, $4 FROM uploads u \
                   WHERE u.id = $1 AND u.attempt = $2 AND u.state = 'receiving'";
        let d = u.data();
        let insert = sqlx::query(sql).bind(d.id).bind(d.attempt);
        let insert = insert.bind(n).bind(data);
        match insert.execute(&self.0).await?.rows_affected() {
            0 => Err(changed()),
            _ => Ok(()),
        }
    }

    // The bytes stay inside the database.
    async fn save_draft_upload(
        &self,
        actor: &Actor,
        d: &Draft,
        f: &AttachmentInfo,
        u: &mut Upload,
    ) -> Result<Draft> {
        let mut tx = self.0.begin().await?;
        let saved = drafts::save(&mut *tx, actor, d).await?;
        let sql = "INSERT INTO draft_files (id, draft_id, account_id, data) \
                   SELECT $1, $2, $3, string_agg(c.data, ''::bytea ORDER BY c.n) \
                   FROM upload_chunks c WHERE c.upload_id = $4 AND c.attempt = $5 \
                   HAVING count(*) > 0";
        let insert = sqlx::query(sql).bind(f.id).bind(d.data().id).bind(actor.id);
        let insert = insert.bind(u.data().id).bind(u.data().attempt);
        let moved = insert.execute(&mut *tx).await?.rows_affected();
        write(&mut tx, u).await?;
        if moved == 0 {
            let id = u.data().id;
            return Err(fault(format!("upload {id} is stored but has no bytes")));
        }
        tx.commit().await?;
        u.saved();
        Ok(saved)
    }

    async fn delete_expired_uploads(&self, now: Time, stalled: Time) -> Result<u64> {
        let sql = "DELETE FROM uploads \
                   WHERE expires_at <= $1 AND (state <> 'receiving' OR receiving_since <= $2)";
        let delete = sqlx::query(sql).bind(now).bind(stalled);
        Ok(delete.execute(&self.0).await?.rows_affected())
    }
}

#[cfg(test)]
pub(super) mod tests {
    use futures_util::future::join_all;
    use mailgate_core::mail::{Drafts as _, Incoming, Limits};

    use super::super::DraftRows;
    use super::super::drafts::tests::draft;
    use super::super::mailboxes::tests::mailbox;
    use super::super::tests::{account, at, count, run};
    use super::*;
    use crate::db::testdb;

    pub const LIMITS: Limits = Limits {
        file: 100,
        link: 1000,
        space: 3000,
        keep_days: 30,
        keep_after_days: 7,
    };

    /// An upload with every field filled.
    fn full(account: Uuid) -> UploadData {
        let id = Uuid::now_v7();
        UploadData {
            id,
            account_id: account,
            connection: Some(Uuid::now_v7()),
            version: 3,
            token_hash: id.as_bytes().to_vec(),
            name: "a.pdf".into(),
            content_type: "application/pdf".into(),
            want_size: 5,
            want_sha256: "00".into(),
            size: 6,
            sha256: "ff".into(),
            state: UploadState::Receiving,
            attempt: 2,
            file: Some(Uuid::now_v7()),
            reserved: 7,
            receiving_since: Some(at(1)),
            created_at: at(0),
            expires_at: at(60),
        }
    }

    /// A new ticket; a file for a link if it announces more than 100 bytes.
    pub fn ticket(account: Uuid, size: i64) -> Upload {
        let (id, actor) = (
            Uuid::now_v7(),
            Actor {
                id: account,
                ..Actor::default()
            },
        );
        let hash = id.as_bytes().to_vec();
        Upload::new(id, &actor, hash, "a.pdf", "", size, "", &LIMITS, at(0)).unwrap()
    }

    /// An upload of these pieces that waits for its draft. For a link only its
    /// size counts.
    pub async fn stored(s: &UploadRows, account: Uuid, pieces: &[&[u8]], size: i64) -> Upload {
        let mut u = ticket(account, size);
        s.insert_upload(&u, 20, at(0)).await.unwrap();
        u.receive(None, Uuid::now_v7(), &LIMITS, at(0)).unwrap();
        s.save_upload(&mut u).await.unwrap();
        for (n, piece) in (0..).zip(pieces) {
            s.add_chunk(&u, n, piece).await.unwrap();
        }
        let incoming = Incoming::default();
        u.received(&incoming, size, "ff".into(), &LIMITS, at(1))
            .unwrap();
        s.save_upload(&mut u).await.unwrap();
        u
    }

    fn refused<T>(done: Result<T>) -> Option<Kind> {
        done.err().and_then(|e| e.kind())
    }

    #[tokio::test]
    async fn round_trip_and_version() {
        testdb::with(async |db| {
            let (ada, bob) = (account(&db).await, account(&db).await);
            let s = UploadRows::new(db.clone());
            let mut d = full(ada.id);
            let u = Upload::restore(d.clone());
            s.insert_upload(&u, 1, at(0)).await.unwrap();
            assert_eq!(s.get_upload(&ada, d.id).await.unwrap().data(), &d);
            let found = s.upload_by_token(&d.token_hash).await.unwrap();
            assert_eq!(found.data(), &d);

            (d.name, d.content_type) = ("b.txt".into(), "text/plain".into());
            (d.size, d.sha256, d.state) = (0, String::new(), UploadState::Open);
            (d.attempt, d.file, d.reserved, d.receiving_since) = (3, None, 0, None);
            d.expires_at = at(61);
            let mut u = Upload::restore(d.clone());
            let mut stale = u.clone();
            s.save_upload(&mut u).await.unwrap();
            d.version += 1;
            assert_eq!(u.data(), &d);
            assert_eq!(s.get_upload(&ada, d.id).await.unwrap().data(), &d);
            // It can go on with the same one, and a stale one stays as it was.
            s.save_upload(&mut u).await.unwrap();
            let e = s.save_upload(&mut stale).await;
            assert_eq!(refused(e), Some(Kind::Conflict));
            assert_eq!(stale.data().version, 3);

            let e = s.get_upload(&bob, d.id).await;
            assert_eq!(refused(e), Some(Kind::NotFound));
            let e = s.upload_by_token(b"wrong").await;
            assert_eq!(refused(e), Some(Kind::NotFound));
            run(&db, "UPDATE accounts SET disabled_at = now()").await;
            let e = s.upload_by_token(&d.token_hash).await;
            assert_eq!(refused(e), Some(Kind::NotFound));
        })
        .await;
    }

    /// Many want the last place, and the last room.
    #[tokio::test]
    async fn only_as_many_as_there_is_room() {
        testdb::with(async |db| {
            let ada = account(&db).await;
            let s = UploadRows::new(db.clone());
            let new: Vec<Upload> = (0..8).map(|_| ticket(ada.id, 1000)).collect();
            let all = new.iter().map(|u| s.insert_upload(u, 5, at(0)));
            let done = join_all(all).await;
            let inserted: Vec<&Upload> = new
                .iter()
                .zip(&done)
                .filter_map(|(u, done)| done.is_ok().then_some(u))
                .collect();
            assert_eq!(inserted.len(), 5);
            for e in done.into_iter().filter_map(Result::err) {
                assert!(e.is(Kind::Exhausted), "{e}");
                assert!(e.to_string().starts_with("there are 5 uploads"), "{e}");
            }

            let all = inserted.iter().map(async |u| {
                let mut u = Upload::clone(u);
                u.receive(None, Uuid::now_v7(), &LIMITS, at(0)).unwrap();
                s.reserve_upload(&mut u, LIMITS.space, at(0)).await?;
                // What it has already does not count against it.
                s.reserve_upload(&mut u, LIMITS.space, at(0)).await
            });
            let done = join_all(all).await;
            assert_eq!(done.iter().filter(|done| done.is_ok()).count(), 3);
            for e in done.into_iter().filter_map(Result::err) {
                assert_eq!(e.to_string(), no_space(LIMITS.space).to_string());
            }
            let taken = count(&db, "SELECT sum(reserved)::bigint FROM uploads").await;
            assert_eq!(taken, LIMITS.space);

            // Used and expired ones leave their place to others.
            run(&db, "UPDATE uploads SET state = 'used' WHERE reserved > 0").await;
            let u = ticket(ada.id, 0);
            let e = s.insert_upload(&u, 2, at(0)).await;
            assert_eq!(refused(e), Some(Kind::Exhausted));
            s.insert_upload(&u, 1, at(3600)).await.unwrap();
        })
        .await;
    }

    #[tokio::test]
    async fn pieces_of_another_transfer() {
        testdb::with(async |db| {
            let ada = account(&db).await;
            let s = UploadRows::new(db.clone());
            let mut u = ticket(ada.id, 0);
            s.insert_upload(&u, 20, at(0)).await.unwrap();
            let e = s.add_chunk(&u, 0, b"x").await;
            assert_eq!(refused(e), Some(Kind::Conflict), "nobody sends");

            u.receive(None, Uuid::nil(), &LIMITS, at(0)).unwrap();
            s.save_upload(&mut u).await.unwrap();
            s.add_chunk(&u, 0, b"old").await.unwrap();
            let dead = u.clone();
            u.receive(None, Uuid::nil(), &LIMITS, at(900)).unwrap();
            s.save_upload(&mut u).await.unwrap();
            let pieces = "SELECT count(*) FROM upload_chunks";
            assert_eq!(count(&db, pieces).await, 0);
            let e = s.add_chunk(&dead, 1, b"old").await;
            assert_eq!(refused(e), Some(Kind::Conflict), "another one took over");

            s.add_chunk(&u, 0, b"new").await.unwrap();
            s.save_upload(&mut u).await.unwrap();
            assert_eq!(count(&db, pieces).await, 1, "a sign of life");
            u.failed();
            s.save_upload(&mut u).await.unwrap();
            assert_eq!(count(&db, pieces).await, 0, "failed");
        })
        .await;
    }

    /// Many drafts want the same file; one gets it, whole.
    #[tokio::test]
    async fn onto_one_draft() {
        testdb::with(async |db| {
            let ada = account(&db).await;
            let mailbox = mailbox(&db, ada.id).await;
            let s = UploadRows::new(db.clone());
            let u = stored(&s, ada.id, &[b"he", b"l", b"lo"], 5).await;
            let mut drafts = Vec::new();
            for _ in 0..8 {
                drafts.push(draft(&db, ada.id, mailbox).await);
            }
            let all = drafts.iter().map(async |d| {
                let mut u = u.clone();
                let (f, file) = u.take(Uuid::now_v7(), "", at(2)).unwrap();
                assert_eq!(file, None);
                let saved = s.save_draft_upload(&ada, d, &f, &mut u).await?;
                assert_eq!((saved.data().version, u.data().version), (2, 4));
                Ok((saved, f))
            });
            let mut done: Vec<(Draft, AttachmentInfo)> = Vec::new();
            for result in join_all(all).await {
                match result {
                    Ok(one) => done.push(one),
                    Err(e) => assert!(Error::is(&e, Kind::Conflict), "{e}"),
                }
            }
            let [(d, f)] = &done[..] else {
                panic!("{} drafts got the file", done.len())
            };
            let files = DraftRows::new(db.clone());
            let files = files.draft_files(&ada, d.data().id).await.unwrap();
            assert_eq!(files, [(f.id, b"hello".to_vec())]);
            let rest = "SELECT (SELECT count(*) FROM upload_chunks) \
                        + (SELECT count(*) FROM drafts WHERE version > 1) \
                        + (SELECT count(*) FROM draft_files)";
            assert_eq!(count(&db, rest).await, 2);

            // A draft that changed meanwhile leaves the upload as it is.
            let mut u = stored(&s, ada.id, &[b"x"], 1).await;
            let (f, _) = u.clone().take(Uuid::now_v7(), "", at(2)).unwrap();
            let stale = drafts.iter().find(|x| x.data().id == d.data().id);
            let e = s.save_draft_upload(&ada, stale.unwrap(), &f, &mut u).await;
            assert_eq!(refused(e), Some(Kind::Conflict));
            let now = s.get_upload(&ada, u.data().id).await.unwrap();
            assert_eq!(now.data(), u.data());
            // Bytes that are not there are a mistake of ours.
            run(&db, "DELETE FROM upload_chunks").await;
            let e = s.save_draft_upload(&ada, d, &f, &mut u).await.unwrap_err();
            assert!(e.to_string().ends_with("has no bytes"), "{e}");
        })
        .await;
    }

    #[tokio::test]
    async fn expired_ones_go() {
        testdb::with(async |db| {
            let ada = account(&db).await;
            let s = UploadRows::new(db.clone());
            for (state, since, expires) in [
                (UploadState::Open, None, 100),
                (UploadState::Open, None, 101),
                (UploadState::Receiving, Some(at(50)), 0),
                (UploadState::Receiving, Some(at(51)), 1),
            ] {
                let u = Upload::restore(UploadData {
                    state,
                    receiving_since: since,
                    expires_at: at(expires),
                    ..full(ada.id)
                });
                s.insert_upload(&u, 20, at(0)).await.unwrap();
            }
            let gone = s.delete_expired_uploads(at(100), at(50)).await;
            assert_eq!(gone.unwrap(), 2);
            // Later than now, and a transfer that still runs.
            let left = "SELECT count(*) FROM uploads WHERE state = 'receiving'";
            assert_eq!(count(&db, left).await, 1);
        })
        .await;
    }
}
