//! Files on their way to a draft.

use sha2::{Digest, Sha256};

use crate::kernel::{Actor, Duration, Kind, Result, Uuid, fault, to_end};

use super::service::{Note, recorded};
use super::{
    Body, Draft, Files, Incoming, Limits, NotReceived, RECEIVE_LIMIT, Service, SharedFile, Upload,
    UploadData, hex, no_space,
};

/// How many uploads an account may have at a time.
const MAX_WAITING: i64 = 20;
/// How much of a file is in memory at a time.
const PIECE: usize = 1 << 20;
/// Leaves time to whoever renewed a file in its last moment.
const SWEEP_AFTER: Duration = Duration::minutes(1);

/// What a new upload is about.
#[derive(Clone, Debug, Default)]
pub struct Announced {
    pub name: String,
    pub content_type: String,
    /// 0 if nobody said it.
    pub size: i64,
    /// Empty if nobody said it.
    pub sha256: String,
}

impl Service {
    fn files(&self) -> Result<&dyn Files> {
        let files = self.files.as_deref();
        files.ok_or_else(|| fault("the server has no folder for files"))
    }

    /// Makes a ticket for one file and returns its token, which is told only
    /// here.
    pub async fn create_upload(
        &self,
        actor: &Actor,
        file: Announced,
    ) -> Result<(UploadData, String)> {
        let id = (self.new_id)();
        recorded!(self, actor, "create_upload", Note::object(id), |s, a| {
            let limits = s.operator.limits().await?;
            let token = s.tokens.new_token();
            let (hash, now) = (s.tokens.hash_token(&token), (s.now)());
            let Announced {
                name,
                content_type,
                size,
                sha256,
            } = &file;
            let u = Upload::new(
                id,
                &a,
                hash,
                name,
                content_type,
                *size,
                sha256,
                &limits,
                now,
            )?;
            // Better said now than after a long transfer. Room is taken only
            // when it starts.
            if limits.as_link(*size) && s.shared.used_space(now).await? + size > limits.space {
                return Err(no_space(limits.space));
            }
            s.uploads.insert_upload(&u, MAX_WAITING, now).await?;
            Ok((u.data().clone(), token))
        })
    }

    /// Takes the file for a token. Whatever goes wrong, the token stays good
    /// for another try until it expires.
    pub async fn receive_upload(
        &self,
        token: &str,
        incoming: Incoming,
        mut body: Box<dyn Body>,
    ) -> std::result::Result<UploadData, NotReceived> {
        let hash = self.tokens.hash_token(token);
        let me = self.clone();
        // A sender that goes away ends the body; what follows still has to be
        // written down.
        let done = to_end(self.spawn, async move {
            let u = me.uploads.upload_by_token(&hash).await?;
            // The token speaks for the connection that made the ticket.
            let actor = Actor {
                id: u.data().account_id,
                connection: u.data().connection,
                ..Default::default()
            };
            let note = Note::object(u.data().id);
            let done = me.take_body(u, incoming, body.as_mut()).await;
            let failure = done.as_ref().err().map(|e| &e.error);
            me.record(&actor, "upload", &note, failure).await;
            Ok(done)
        });
        done.await?
    }

    async fn take_body(
        &self,
        mut u: Upload,
        incoming: Incoming,
        body: &mut dyn Body,
    ) -> std::result::Result<UploadData, NotReceived> {
        let limits = self.operator.limits().await?;
        u.receive(incoming.size, (self.new_id)(), &limits, (self.now)())?;
        // The upload names its file before there is one. A file nothing names
        // may be deleted at any time.
        let file = u.data().file;
        match file {
            None => self.uploads.save_upload(&mut u).await?,
            Some(_) => {
                let (space, now) = (limits.space, (self.now)());
                self.uploads.reserve_upload(&mut u, space, now).await?;
            }
        }
        let taken = match self.keep_body(&mut u, body, &limits).await {
            Ok((size, sum)) => u.received(&incoming, size, sum, &limits, (self.now)()),
            Err(e) => Err(e),
        };
        if let Err(e) = taken {
            u.failed();
            if let Err(e) = self.uploads.save_upload(&mut u).await
                && !e.is(Kind::Conflict)
            {
                let id = u.data().id;
                (self.warn)(&format!("failed upload {id} not reopened: {e}"));
            }
            if let Some(file) = file {
                self.drop_file(file).await;
            }
            return Err(e);
        }
        self.uploads.save_upload(&mut u).await?;
        Ok(u.data().clone())
    }

    /// Deletes bytes nothing needs any more. If that fails, `sweep` does it.
    pub(super) async fn drop_file(&self, file: Uuid) {
        if let Some(files) = &self.files
            && let Err(e) = files.delete(file).await
        {
            (self.warn)(&format!("file {file} not deleted yet: {e}"));
        }
    }

    /// Writes the body piece by piece to the database, or to the file the
    /// upload names. Returns its size and hash.
    async fn keep_body(
        &self,
        u: &mut Upload,
        body: &mut dyn Body,
        limits: &Limits,
    ) -> std::result::Result<(i64, String), NotReceived> {
        let mut sink = match u.data().file {
            Some(file) => Some(self.files()?.create(file).await?),
            None => None,
        };
        let (mut hash, mut size) = (Sha256::new(), 0);
        let mut piece = Vec::with_capacity(PIECE);
        for n in 0.. {
            let mut end = false;
            while piece.len() < PIECE && !end {
                match body.next().await.map_err(|_| NotReceived::cut())? {
                    Some(more) => piece.extend_from_slice(&more),
                    None => end = true,
                }
            }
            size += piece.len() as i64;
            u.fits(size, limits)?;
            if !piece.is_empty() {
                hash.update(&piece);
                match &mut sink {
                    Some(sink) => sink.write(&piece).await?,
                    None => self.uploads.add_chunk(u, n, &piece).await?,
                }
                piece.clear();
            }
            if end {
                break;
            }
            if u.alive((self.now)()) {
                self.uploads.save_upload(u).await?;
            }
        }
        if let Some(sink) = sink {
            sink.close().await?;
        }
        Ok((size, hex(&hash.finalize())))
    }

    /// Puts a received file on a draft. If the draft changed meanwhile, the
    /// upload can still be used.
    pub async fn attach_upload(
        &self,
        actor: &Actor,
        id: Uuid,
        version: i64,
        upload: Uuid,
        name: String,
    ) -> Result<Draft> {
        recorded!(
            self,
            actor,
            "add_attachment",
            Note::object(id),
            |s, a, n| {
                let mut u = s.uploads.get_upload(&a, upload).await?;
                let (f, file) = u.take((s.new_id)(), &name, (s.now)())?;
                let on = s.put_on_draft(&a, &mut n, id, version, f.clone()).await?;
                let d = match file {
                    None => {
                        s.uploads
                            .save_draft_upload(&a, &on.draft, &f, &mut u)
                            .await?
                    }
                    Some(file) => {
                        let token = s.tokens.new_token();
                        let f = SharedFile::new(f, &on.draft, file, token, &on.limits, (s.now)());
                        s.shared
                            .save_draft_shared(&a, &on.draft, &f, &mut u)
                            .await?
                    }
                };
                s.copy_to_drafts(&a, &on.mailbox, &on.login, d, on.old)
                    .await
            }
        )
    }

    /// Deletes uploads that have expired and files nothing needs any more, and
    /// says how many of both. It is the one place that has to be right for
    /// files to go: whatever deletes the row of a file (its draft, its account)
    /// need not think of the bytes.
    pub async fn sweep(&self) -> Result<(u64, u64)> {
        let now = (self.now)();
        let stalled = now - RECEIVE_LIMIT;
        let uploads = self.uploads.delete_expired_uploads(now, stalled).await?;
        let Some(files) = &self.files else {
            return Ok((uploads, 0));
        };
        // First the files, then who needs them: a file is named in the database
        // before it is there, so a new one cannot slip in between.
        let list = files.list().await?;
        if list.is_empty() {
            return Ok((uploads, 0));
        }
        let needed = self.shared.needed_files(&list, now - SWEEP_AFTER).await?;
        let mut gone = 0;
        for f in list.into_iter().filter(|f| !needed.contains(f)) {
            files.delete(f).await?;
            gone += 1;
        }
        Ok((uploads, gone))
    }
}
