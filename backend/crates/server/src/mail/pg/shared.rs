use mailgate_core::kernel::{Actor, Kind, Result, Time, Uuid, async_trait, refusal};
use mailgate_core::mail::{AttachmentInfo, Draft, SharedData, SharedFile, SharedFiles, Upload};
use sqlx::postgres::PgRow;
use sqlx::{PgExecutor, PgPool, Row};

use super::{drafts, uploads};

pub struct SharedRows(PgPool);

impl SharedRows {
    pub fn new(db: PgPool) -> SharedRows {
        SharedRows(db)
    }
}

macro_rules! columns {
    () => {
        "id, draft_id, account_id, version, token, file, name, content_type, size, sha256, \
         keep_days, keep_after_days, expires_at, served, downloads, downloaded_at, ended_at"
    };
}

macro_rules! select {
    ($rest:literal) => {
        concat!("SELECT ", columns!(), " FROM shared_files ", $rest)
    };
}

fn restore(row: &PgRow) -> Result<SharedFile> {
    Ok(SharedFile::restore(SharedData {
        info: AttachmentInfo {
            id: row.try_get("id")?,
            name: row.try_get("name")?,
            content_type: row.try_get("content_type")?,
            size: row.try_get("size")?,
            sha256: row.try_get("sha256")?,
            link: true,
        },
        draft_id: row.try_get("draft_id")?,
        account_id: row.try_get("account_id")?,
        version: row.try_get("version")?,
        token: row.try_get("token")?,
        file: row.try_get("file")?,
        keep_days: row.try_get("keep_days")?,
        keep_after_days: row.try_get("keep_after_days")?,
        expires_at: row.try_get("expires_at")?,
        served: row.try_get("served")?,
        downloads: row.try_get("downloads")?,
        downloaded_at: row.try_get("downloaded_at")?,
        ended_at: row.try_get("ended_at")?,
    }))
}

/// What all files take, those on their way included, but not the upload
/// `except`.
pub(super) async fn used_space(db: impl PgExecutor<'_>, except: Uuid, now: Time) -> Result<i64> {
    let sql = "SELECT ((SELECT coalesce(sum(u.reserved), 0) FROM uploads u \
               WHERE u.file IS NOT NULL AND u.id <> $1) \
               + (SELECT coalesce(sum(f.size), 0) FROM shared_files f \
               WHERE f.ended_at IS NULL AND f.expires_at > $2))::bigint";
    let used = sqlx::query_scalar(sql).bind(except).bind(now);
    Ok(used.fetch_one(db).await?)
}

#[async_trait]
impl SharedFiles for SharedRows {
    async fn save_draft_shared(
        &self,
        actor: &Actor,
        d: &Draft,
        f: &SharedFile,
        u: &mut Upload,
    ) -> Result<Draft> {
        let mut tx = self.0.begin().await?;
        let saved = drafts::save(&mut *tx, actor, d).await?;
        uploads::write(&mut tx, u).await?;
        let sql = concat!(
            "INSERT INTO shared_files (",
            columns!(),
            ") VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17)"
        );
        let f = f.data();
        let insert = sqlx::query(sql)
            .bind(f.info.id)
            .bind(f.draft_id)
            .bind(f.account_id)
            .bind(f.version)
            .bind(&f.token)
            .bind(f.file)
            .bind(&f.info.name)
            .bind(&f.info.content_type)
            .bind(f.info.size)
            .bind(&f.info.sha256)
            .bind(f.keep_days)
            .bind(f.keep_after_days)
            .bind(f.expires_at)
            .bind(f.served)
            .bind(f.downloads)
            .bind(f.downloaded_at)
            .bind(f.ended_at);
        insert.execute(&mut *tx).await?;
        tx.commit().await?;
        u.saved();
        Ok(saved)
    }

    // The links of a disabled account lead nowhere.
    async fn shared_by_token(&self, token: &str) -> Result<SharedFile> {
        let sql = select!(
            "WHERE token = $1 AND EXISTS (SELECT FROM accounts a \
             WHERE a.id = shared_files.account_id AND a.disabled_at IS NULL)"
        );
        let row = sqlx::query(sql).bind(token).fetch_optional(&self.0).await?;
        let missing = || refusal(Kind::NotFound, "there is no such file");
        restore(&row.ok_or_else(missing)?)
    }

    async fn shared_of(&self, actor: &Actor, drafts: &[Uuid]) -> Result<Vec<SharedFile>> {
        let sql = select!("WHERE account_id = $1 AND draft_id = ANY($2)");
        let files = sqlx::query(sql).bind(actor.id).bind(drafts);
        files
            .fetch_all(&self.0)
            .await?
            .iter()
            .map(restore)
            .collect()
    }

    async fn save_shared(&self, f: &SharedFile) -> Result<()> {
        let sql = "UPDATE shared_files SET version = version + 1, expires_at = $4, served = $5, \
                   downloads = $6, downloaded_at = $7, ended_at = $8 \
                   WHERE id = $1 AND account_id = $2 AND version = $3";
        let f = f.data();
        let save = sqlx::query(sql)
            .bind(f.info.id)
            .bind(f.account_id)
            .bind(f.version)
            .bind(f.expires_at)
            .bind(f.served)
            .bind(f.downloads)
            .bind(f.downloaded_at)
            .bind(f.ended_at);
        match save.execute(&self.0).await?.rows_affected() {
            0 => Err(refusal(
                Kind::Conflict,
                "the file was changed in the meantime; try again",
            )),
            _ => Ok(()),
        }
    }

    async fn used_space(&self, now: Time) -> Result<i64> {
        used_space(&self.0, Uuid::nil(), now).await
    }

    async fn needed_files(&self, files: &[Uuid], at: Time) -> Result<Vec<Uuid>> {
        let sql = "SELECT u.file FROM uploads u WHERE u.file = ANY($1) \
                   UNION ALL \
                   SELECT f.file FROM shared_files f \
                   WHERE f.file = ANY($1) AND f.ended_at IS NULL AND f.expires_at > $2";
        let needed = sqlx::query_scalar(sql).bind(files).bind(at);
        Ok(needed.fetch_all(&self.0).await?)
    }
}

#[cfg(test)]
mod tests {
    use mailgate_core::mail::{Drafts as _, Uploads as _};

    use super::super::drafts::tests::draft;
    use super::super::mailboxes::tests::mailbox;
    use super::super::tests::{account, at, count, run};
    use super::super::uploads::tests::{LIMITS, stored, ticket};
    use super::super::{DraftRows, UploadRows};
    use super::*;
    use crate::db::testdb;

    fn refused<T>(done: Result<T>) -> Option<Kind> {
        done.err().and_then(|e| e.kind())
    }

    #[tokio::test]
    async fn a_file_and_its_life() {
        testdb::with(async |db| {
            let (ada, bob) = (account(&db).await, account(&db).await);
            let d = draft(&db, ada.id, mailbox(&db, ada.id).await).await;
            let s = SharedRows::new(db.clone());
            let mut u = stored(&UploadRows::new(db.clone()), ada.id, &[], 1000).await;
            let (info, file) = u.take(Uuid::now_v7(), "", at(2)).unwrap();
            let file = file.unwrap();
            // Every field filled.
            let mut f = SharedData {
                info,
                draft_id: d.data().id,
                account_id: ada.id,
                version: 3,
                token: "TOKEN".into(),
                file,
                keep_days: 30,
                keep_after_days: 7,
                expires_at: at(100),
                served: 11,
                downloads: 2,
                downloaded_at: Some(at(3)),
                ended_at: Some(at(4)),
            };
            let stale = d.clone();
            let shared = SharedFile::restore(f.clone());
            let save = s.save_draft_shared(&ada, &d, &shared, &mut u);
            let d = save.await.unwrap();
            assert_eq!((d.data().version, u.data().version), (2, 4));
            let read = s.shared_by_token("TOKEN").await.unwrap();
            assert_eq!(read.data(), &f);
            let drafts = [Uuid::nil(), f.draft_id];
            let list = s.shared_of(&ada, &drafts).await.unwrap();
            assert_eq!(list.iter().map(SharedFile::data).collect::<Vec<_>>(), [&f]);
            assert!(s.shared_of(&bob, &drafts).await.unwrap().is_empty());
            assert!(s.shared_of(&ada, &[]).await.unwrap().is_empty());

            (f.expires_at, f.served, f.downloads) = (at(200), 0, 0);
            (f.downloaded_at, f.ended_at) = (None, None);
            let changed = SharedFile::restore(f.clone());
            s.save_shared(&changed).await.unwrap();
            f.version += 1;
            let read = s.shared_by_token("TOKEN").await.unwrap();
            assert_eq!(read.data(), &f);
            let e = s.save_shared(&changed).await;
            assert_eq!(refused(e), Some(Kind::Conflict));

            // It and one on its way take room, until their time is over.
            let uploads = UploadRows::new(db.clone());
            let mut way = ticket(ada.id, 500);
            uploads.insert_upload(&way, 20, at(0)).await.unwrap();
            let on_its_way = Uuid::now_v7();
            way.receive(None, on_its_way, &LIMITS, at(0)).unwrap();
            uploads.save_upload(&mut way).await.unwrap();
            let files = [Uuid::now_v7(), on_its_way, file];
            for (now, space, needed) in [(199, 1500, &files[1..]), (200, 500, &files[1..2])] {
                assert_eq!(s.used_space(at(now)).await.unwrap(), space);
                let mut found = s.needed_files(&files, at(now)).await.unwrap();
                found.sort();
                let mut needed = needed.to_vec();
                needed.sort();
                assert_eq!(found, needed);
            }

            // A draft that changed meanwhile takes nothing with it.
            let mut other = stored(&uploads, ada.id, &[], 1000).await;
            let before = other.data().clone();
            let e = s.save_draft_shared(&ada, &stale, &read, &mut other).await;
            assert_eq!(refused(e), Some(Kind::Conflict));
            let now = uploads.get_upload(&ada, before.id).await.unwrap();
            assert_eq!(now.data(), &before);

            run(&db, "UPDATE accounts SET disabled_at = now()").await;
            let e = s.shared_by_token("TOKEN").await;
            assert_eq!(refused(e), Some(Kind::NotFound));

            // Taken off the draft, it is gone.
            let rows = DraftRows::new(db.clone());
            let remove = [f.info.id];
            rows.save_draft_files(&ada, &d, &[], &remove).await.unwrap();
            assert_eq!(count(&db, "SELECT count(*) FROM shared_files").await, 0);
        })
        .await;
    }
}
