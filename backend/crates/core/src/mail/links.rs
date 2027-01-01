//! Files behind links: their time, their downloads, their end.

use std::collections::HashMap;

use crate::kernel::{Actor, Error, Kind, Result, Uuid, fault, refusal, to_end};

use super::service::{Note, recorded};
use super::{Draft, Link, Service, SharedData, SharedFile, Source, size};

/// Refuses a file because all of them together have no more room.
pub fn no_space(space: i64) -> Error {
    refusal(
        Kind::Exhausted,
        format!(
            "there is no room for this file: all files behind links may take {} together. Try again when older ones have expired, or ask an admin",
            size(space)
        ),
    )
}

/// Repeats what lost against somebody else at the same moment, such as two
/// downloads that end together.
macro_rules! again {
    ($work:expr) => {{
        let mut tries = 1;
        loop {
            let done: Result<_> = $work.await;
            match done {
                Err(e) if tries < 5 && e.is(Kind::Conflict) => tries += 1,
                done => break done,
            }
        }
    }};
}

/// A file behind a link as its owner sees it.
#[derive(Clone, Debug)]
pub struct FileState {
    pub link: Link,
    pub available: bool,
}

impl Service {
    /// The drafts' files behind links, in no order.
    pub(super) async fn shared_of(
        &self,
        actor: &Actor,
        drafts: &[&Draft],
    ) -> Result<Vec<SharedFile>> {
        let linked = |d: &&&Draft| d.0.attachments.iter().any(|a| a.link);
        let ids: Vec<Uuid> = drafts.iter().filter(linked).map(|d| d.0.id).collect();
        match ids.is_empty() {
            true => Ok(Vec::new()),
            false => self.shared.shared_of(actor, &ids).await,
        }
    }

    fn link(&self, f: &SharedFile) -> Link {
        Link {
            url: format!("{}{}", self.files_url, f.data().token),
            file: f.data().clone(),
        }
    }

    /// Starts the time of the draft's files over and returns their links, in
    /// the order of the draft.
    pub(super) async fn renew_links(&self, actor: &Actor, d: &Draft) -> Result<Vec<Link>> {
        again!(async {
            let mut shared = self.shared_of(actor, &[d]).await?;
            let mut links = Vec::new();
            for a in d.0.attachments.iter().filter(|a| a.link) {
                if let Some(f) = shared.iter_mut().find(|f| f.data().info.id == a.id) {
                    f.renew((self.now)())?;
                    self.shared.save_shared(f).await?;
                    links.push(self.link(f));
                }
            }
            Ok(links)
        })
    }

    /// The files behind links of these drafts by their id.
    pub async fn links(
        &self,
        actor: &Actor,
        drafts: &[&Draft],
    ) -> Result<HashMap<Uuid, FileState>> {
        let shared = self.shared_of(actor, drafts).await?;
        let state = |f: &SharedFile| FileState {
            link: self.link(f),
            available: f.available((self.now)()),
        };
        Ok(shared
            .iter()
            .map(|f| (f.data().info.id, state(f)))
            .collect())
    }

    /// Ends the link to a file of a draft and deletes the file.
    pub async fn stop_sharing(&self, actor: &Actor, id: Uuid, file: Uuid) -> Result<Draft> {
        recorded!(self, actor, "stop_sharing", Note::object(id), |s, a, n| {
            let d = s.load_draft(&a, id, 0).await?;
            n.draft(&d);
            let bytes = again!(async {
                let mut shared = s.shared_of(&a, &[&d]).await?;
                let Some(f) = shared.iter_mut().find(|f| f.data().info.id == file) else {
                    return Err(refusal(
                        Kind::NotFound,
                        format!("the draft has no shared file {file}"),
                    ));
                };
                f.end(&a, (s.now)())?;
                s.shared.save_shared(f).await?;
                Ok(f.data().file)
            })?;
            s.drop_file(bytes).await;
            Ok(d)
        })
    }

    /// The file a link leads to. A link that never was, one that ended and one
    /// that expired are the same.
    pub async fn linked_file(&self, token: &str) -> Result<SharedData> {
        let f = self.shared.shared_by_token(token).await?;
        if !f.available((self.now)()) {
            return Err(refusal(Kind::NotFound, "there is no such file"));
        }
        Ok(f.data().clone())
    }

    /// The file with its bytes. The caller then says with `sent_linked_file`
    /// how much went out.
    pub async fn open_linked_file(&self, token: &str) -> Result<(SharedData, Box<dyn Source>)> {
        let d = self.linked_file(token).await?;
        let Some(files) = &self.files else {
            return Err(fault(format!(
                "shared file {}: the server has no folder for files any more",
                d.info.id
            )));
        };
        let bytes = files.open(d.file).await?;
        Ok((d, bytes))
    }

    /// Notes an answer with `n` bytes of the file; `to_end` says that its last
    /// byte was among them.
    pub async fn sent_linked_file(&self, token: &str, n: i64, to_end: bool) -> Result<()> {
        let noted = again!(async {
            let mut f = self.shared.shared_by_token(token).await?;
            let before = f.data().downloads;
            f.sent(n, to_end, (self.now)());
            self.shared.save_shared(&f).await?;
            Ok((before, f.data().clone()))
        });
        match noted {
            Ok((before, f)) => {
                if let Some(changes) = self.changes.as_ref().filter(|_| f.downloads != before) {
                    changes.draft_changed(f.account_id, f.draft_id);
                }
                Ok(())
            }
            Err(e) if e.is(Kind::NotFound) => Ok(()),
            Err(e) => Err(e),
        }
    }
}
