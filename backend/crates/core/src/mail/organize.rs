//! Moving, marking and deleting messages.

use crate::kernel::{Actor, Kind, Result, Uuid, refusal, to_end};

use super::service::{Note, folder_or_inbox, place, recorded};
use super::{Login, Service};

const FLAGS: [&str; 3] = ["seen", "flagged", "answered"];
/// What a Trash folder is called if the server does not say which one it is.
const TRASH: [&str; 5] = [
    "trash",
    "papierkorb",
    "deleted items",
    "inbox.trash",
    "[gmail]/trash",
];

impl Service {
    async fn organize(&self, actor: &Actor, mailbox: Uuid) -> Result<Login> {
        let (m, l) = self.open(actor, mailbox).await?;
        m.may_organize()?;
        Ok(l)
    }

    /// Moves a message to another folder of the same mailbox.
    pub async fn move_message(
        &self,
        actor: &Actor,
        mailbox: Uuid,
        folder: &str,
        uid: u32,
        to: &str,
    ) -> Result<()> {
        let (folder, to) = (folder_or_inbox(folder), to.trim().to_owned());
        let note = Note::mailbox(mailbox, format!("{} → {to}", place(&folder, uid)));
        recorded!(self, actor, "move_message", note, |s, a| {
            if uid == 0 || to.is_empty() {
                return Err(refusal(Kind::Invalid, "uid and to_folder are required"));
            }
            if to == folder {
                return Err(refusal(
                    Kind::Invalid,
                    format!("the message is in {to:?} already"),
                ));
            }
            let l = s.organize(&a, mailbox).await?;
            s.imap.move_to(&l, &folder, uid, &to).await
        })
    }

    /// Sets and clears flags of a message.
    pub async fn mark_message(
        &self,
        actor: &Actor,
        mailbox: Uuid,
        folder: &str,
        uid: u32,
        set: Vec<String>,
        clear: Vec<String>,
    ) -> Result<()> {
        let folder = folder_or_inbox(folder);
        let note = Note::mailbox(mailbox, place(&folder, uid));
        recorded!(self, actor, "mark_message", note, |s, a| {
            if let Some(f) = (set.iter().chain(&clear)).find(|f| !FLAGS.contains(&f.as_str())) {
                return Err(refusal(
                    Kind::Invalid,
                    format!("unknown flag {f:?}; use seen, flagged or answered"),
                ));
            }
            if uid == 0 || set.is_empty() && clear.is_empty() {
                return Err(refusal(
                    Kind::Invalid,
                    "uid and at least one flag are required",
                ));
            }
            let l = s.organize(&a, mailbox).await?;
            s.imap.mark(&l, &folder, uid, &set, &clear).await
        })
    }

    /// Moves a message to the Trash folder; mailgate never deletes for good.
    pub async fn trash_message(
        &self,
        actor: &Actor,
        mailbox: Uuid,
        folder: &str,
        uid: u32,
    ) -> Result<()> {
        let folder = folder_or_inbox(folder);
        let note = Note::mailbox(mailbox, place(&folder, uid));
        recorded!(self, actor, "delete_message", note, |s, a| {
            if uid == 0 {
                return Err(refusal(Kind::Invalid, "uid is required"));
            }
            let l = s.organize(&a, mailbox).await?;
            let list = s.imap.folders(&l).await?;
            let named = |f: &&super::Folder| TRASH.contains(&f.name.to_lowercase().as_str());
            let trash = (list.iter().rfind(|f| f.special == "trash"))
                .or_else(|| list.iter().find(named))
                .map(|f| f.name.clone());
            let refused = |msg: &str| {
                let words = format!("{msg}; mailgate does not delete for good");
                Err(refusal(Kind::Precondition, words))
            };
            let Some(trash) = trash else {
                return refused("the mailbox has no Trash folder");
            };
            if folder.to_lowercase() == trash.to_lowercase() {
                return refused("the message is in the Trash already");
            }
            s.imap.move_to(&l, &folder, uid, &trash).await
        })
    }
}
