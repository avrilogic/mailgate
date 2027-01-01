//! The use cases with drafts and their files.

use crate::kernel::{Actor, Duration, Error, Kind, Result, Uuid, refusal, to_end};

use super::service::{DEFAULT_LIMIT, MAX_LIMIT, Note, folder_or_inbox, place, recorded};
use super::{
    AttachmentFile, AttachmentInfo, Content, Decision, Draft, DraftCopy, DraftFilter, DraftState,
    Limits, Login, MAX_INLINE, Mailbox, Reply, SentCopy, Service, fits_server,
};

/// Names the message a draft answers.
#[derive(Clone, Debug)]
pub struct ReplyTo {
    pub folder: String,
    pub uid: u32,
}

/// A draft that got a file but is not saved yet, and what saving needs.
pub(super) struct Attached {
    pub draft: Draft,
    pub mailbox: Mailbox,
    pub login: Login,
    pub limits: Limits,
    /// The copy in the Drafts folder without the file.
    pub old: DraftCopy,
}

fn owner_only(actor: &Actor, what: &str) -> Result<()> {
    match actor.agent() {
        true => Err(refusal(
            Kind::Forbidden,
            format!("only the owner can {what}"),
        )),
        false => Ok(()),
    }
}

impl Service {
    /// Writes a draft and files a copy in the Drafts folder. A reply takes its
    /// threading headers from the message, and its subject and recipient when
    /// none are given.
    pub async fn create_draft(
        &self,
        actor: &Actor,
        mailbox: Uuid,
        mut c: Content,
        reply: Option<ReplyTo>,
    ) -> Result<Draft> {
        let note = Note::mailbox(mailbox, "");
        recorded!(self, actor, "create_draft", note, |s, a, n| {
            let (m, l) = s.open(&a, mailbox).await?;
            m.may_draft()?;
            let mut r = Reply::default();
            if let Some(reply) = reply {
                let found = s.imap.message(&l, &reply.folder, reply.uid, 1).await?;
                r.message_id = found.message_id;
                r.references = found.references;
                if c.subject.trim().is_empty() {
                    c.subject = match found.subject.to_lowercase().starts_with("re:") {
                        true => found.subject,
                        false => format!("Re: {}", found.subject),
                    };
                }
                if c.to.is_empty() {
                    c.to = match found.reply_to.is_empty() {
                        true => found.from,
                        false => found.reply_to,
                    };
                }
            }
            let d = Draft::new((s.new_id)(), &m, &a, c, &r, (s.now)())?;
            s.drafts.insert_draft(&d).await?;
            n.object = d.0.id.to_string();
            n.draft(&d);
            s.copy_to_drafts(&a, &m, &l, d, DraftCopy::default()).await
        })
    }

    /// Files the draft's current content in the Drafts folder and removes the
    /// previous copy. A failure is noted on the draft, not returned: the draft
    /// itself is safe in mailgate.
    pub(super) async fn copy_to_drafts(
        &self,
        actor: &Actor,
        m: &Mailbox,
        l: &Login,
        mut d: Draft,
        old: DraftCopy,
    ) -> Result<Draft> {
        let folder = &m.data().settings.drafts_folder;
        let copy = match self.compose(actor, m, &d).await {
            Ok(message) => self.imap.append(l, folder, &message, true).await,
            Err(e) => Err(e),
        };
        d.copied(&copy);
        self.remove_copy(m, l, &d, old).await;
        self.drafts.save_draft(actor, &d).await
    }

    /// Takes a copy of the draft out of the Drafts folder, if there is one.
    async fn remove_copy(&self, m: &Mailbox, l: &Login, d: &Draft, copy: DraftCopy) {
        let folder = &m.data().settings.drafts_folder;
        if copy.uid != 0
            && let Err(e) = self.imap.remove(l, folder, copy).await
        {
            (self.warn)(&format!("old copy of draft {} not removed: {e}", d.0.id));
        }
    }

    /// Builds the message with the bytes of its attachments. Files behind links
    /// are there from now on for as long as the message says.
    async fn compose(&self, actor: &Actor, m: &Mailbox, d: &Draft) -> Result<Vec<u8>> {
        let links = self.renew_links(actor, d).await?;
        let files = match d.0.attachments.is_empty() {
            true => Vec::new(),
            false => self.drafts.draft_files(actor, d.0.id).await?,
        };
        d.compose(m, (self.now)(), &files, &links, &self.tokens.new_token())
    }

    /// Loads a draft the actor may touch, at the version read; 0 for any.
    pub(super) async fn load_draft(&self, actor: &Actor, id: Uuid, version: i64) -> Result<Draft> {
        let d = self.drafts.get_draft(actor, id).await?;
        if !actor.may_use(d.0.mailbox_id) {
            return Err(refusal(Kind::NotFound, "there is no such draft"));
        }
        if version != 0 && d.0.version != version {
            return Err(refusal(
                Kind::Conflict,
                "the draft was changed in the meantime; read it again with get_draft",
            ));
        }
        Ok(d)
    }

    /// One draft.
    pub async fn get_draft(&self, actor: &Actor, id: Uuid) -> Result<Draft> {
        self.load_draft(actor, id, 0).await
    }

    /// Tells the edge whether a send never finished.
    pub fn stalled(&self, d: &Draft) -> bool {
        d.stalled((self.now)())
    }

    /// The drafts the actor may see, newest first, and where the next page
    /// starts.
    pub async fn list_drafts(
        &self,
        actor: &Actor,
        mut f: DraftFilter,
    ) -> Result<(Vec<Draft>, Option<Uuid>)> {
        if !(0..=MAX_LIMIT).contains(&f.limit) {
            return Err(refusal(
                Kind::Invalid,
                format!("page size must be 1 to {MAX_LIMIT}"),
            ));
        }
        if f.mailbox.is_some_and(|m| !actor.may_use(m)) {
            return Err(refusal(Kind::NotFound, "there is no such mailbox"));
        }
        let size = if f.limit == 0 { DEFAULT_LIMIT } else { f.limit };
        f.limit = size + 1;
        let mut list = self.drafts.list_drafts(actor, &f).await?;
        let more = list.len() > size as usize;
        list.truncate(size as usize);
        let next = list.last().filter(|_| more).map(|d| d.0.id);
        list.retain(|d| actor.may_use(d.0.mailbox_id));
        Ok((list, next))
    }

    /// Replaces the content of a draft and its copy.
    pub async fn update_draft(
        &self,
        actor: &Actor,
        id: Uuid,
        version: i64,
        c: Content,
    ) -> Result<Draft> {
        recorded!(self, actor, "update_draft", Note::object(id), |s, a, n| {
            let mut d = s.load_draft(&a, id, version).await?;
            n.draft(&d);
            let (m, l) = s.open(&a, d.0.mailbox_id).await?;
            let old = d.0.copy;
            d.edit(&m, c, (s.now)())?;
            let d = s.drafts.save_draft(&a, &d).await?;
            s.copy_to_drafts(&a, &m, &l, d, old).await
        })
    }

    /// Removes a draft and its copy.
    pub async fn delete_draft(&self, actor: &Actor, id: Uuid, version: i64) -> Result<()> {
        recorded!(self, actor, "delete_draft", Note::object(id), |s, a, n| {
            let d = s.load_draft(&a, id, version).await?;
            n.draft(&d);
            let shared = s.shared_of(&a, &[&d]).await?;
            d.check_delete(&shared, (s.now)())?;
            let (m, l) = s.open(&a, d.0.mailbox_id).await?;
            s.drafts.delete_draft(&a, &d).await?;
            if d.0.state != DraftState::Sent {
                s.remove_copy(&m, &l, &d, d.0.copy).await;
            }
            Ok(())
        })
    }

    /// Asks for a draft to be sent. Depending on the mailbox it waits for the
    /// owner or goes out at once.
    pub async fn send_draft(&self, actor: &Actor, id: Uuid, version: i64) -> Result<Draft> {
        recorded!(self, actor, "send_draft", Note::object(id), |s, a, n| {
            let mut d = s.load_draft(&a, id, version).await?;
            n.draft(&d);
            let (m, l) = s.open(&a, d.0.mailbox_id).await?;
            let since = (s.now)() - Duration::DAY;
            let sent_today = (s.drafts.sent_without_approval(&a, m.data().id, since)).await?;
            let decision = d.request_send(&m, sent_today, (s.now)())?;
            // A file behind a link may be gone by now. Better said here than to
            // the owner, or after the attempt.
            s.renew_links(&a, &d).await?;
            if decision == Decision::NeedsApproval {
                // Nobody should approve what the mail server then refuses.
                // Without approval it is asked while sending.
                s.fits_server(&a, &m, &l, &d).await?;
            }
            let d = s.drafts.save_draft(&a, &d).await?;
            if decision == Decision::SendNow {
                return s.deliver(&a, &m, &l, d, false).await;
            }
            if let Some(notifier) = &s.notifier {
                let name = &m.data().settings.name;
                notifier.waiting(a.id, d.data(), name).await;
            }
            Ok(d)
        })
    }

    /// Refuses a draft with files that is larger than the mail server takes.
    async fn fits_server(&self, actor: &Actor, m: &Mailbox, l: &Login, d: &Draft) -> Result<()> {
        if d.0.attachments.is_empty() {
            return Ok(());
        }
        let most = match self.smtp.max_message(l).await {
            Ok(0) => return Ok(()),
            Ok(most) => most,
            Err(e) => {
                // Asking the owner need not wait for the mail server; it is
                // asked again when the draft is sent.
                let id = d.0.id;
                (self.warn)(&format!(
                    "draft {id}: size limit of the mail server not known: {e}"
                ));
                return Ok(());
            }
        };
        fits_server(self.compose(actor, m, d).await?.len(), most)
    }

    /// Lets a waiting draft go and sends it. Only the owner may.
    pub async fn approve(&self, actor: &Actor, id: Uuid, version: i64) -> Result<Draft> {
        recorded!(self, actor, "approve", Note::object(id), |s, a, n| {
            owner_only(&a, "approve a draft")?;
            let mut d = s.load_draft(&a, id, version).await?;
            n.draft(&d);
            let (m, l) = s.open(&a, d.0.mailbox_id).await?;
            d.approve((s.now)())?;
            let d = s.drafts.save_draft(&a, &d).await?;
            s.deliver(&a, &m, &l, d, true).await
        })
    }

    /// Stops a waiting draft. Only the owner may.
    pub async fn reject(
        &self,
        actor: &Actor,
        id: Uuid,
        version: i64,
        note: String,
    ) -> Result<Draft> {
        recorded!(self, actor, "reject", Note::object(id), |s, a, n| {
            owner_only(&a, "reject a draft")?;
            let mut d = s.load_draft(&a, id, version).await?;
            n.draft(&d);
            d.reject(&note, (s.now)())?;
            s.drafts.save_draft(&a, &d).await
        })
    }

    /// Sends a failed or stalled draft again. Only the owner may: whether the
    /// earlier try arrived is unknown.
    pub async fn retry(&self, actor: &Actor, id: Uuid, version: i64) -> Result<Draft> {
        recorded!(self, actor, "retry", Note::object(id), |s, a, n| {
            owner_only(&a, "send a draft again")?;
            let d = s.load_draft(&a, id, version).await?;
            n.draft(&d);
            let (m, l) = s.open(&a, d.0.mailbox_id).await?;
            s.deliver(&a, &m, &l, d, true).await
        })
    }

    /// Sends in three steps: claim, send, note the result. No transaction is
    /// open while the network is used; the saved claim keeps a second caller
    /// away. Then the copy goes to the Sent folder and leaves Drafts.
    async fn deliver(
        &self,
        actor: &Actor,
        m: &Mailbox,
        l: &Login,
        mut d: Draft,
        by_owner: bool,
    ) -> Result<Draft> {
        d.start_sending(by_owner, (self.now)())?;
        let mut d = self.drafts.save_draft(actor, &d).await?;
        let s = &m.data().settings;
        let sent: Result<Vec<u8>> = async {
            let message = self.compose(actor, m, &d).await?;
            let to = d.0.content.recipients();
            self.smtp.send(l, &s.address, &to, &message).await?;
            Ok(message)
        }
        .await;
        let now = (self.now)();
        match &sent {
            Ok(_) => d.mark_sent(now)?,
            Err(e) if e.is(Kind::Precondition) => d.mark_failed(&e.to_string(), now)?,
            Err(e) => {
                (self.warn)(&format!("draft {} not sent: {e}", d.0.id));
                let reason =
                    "the connection broke while sending; the message may or may not have left";
                d.mark_failed(reason, now)?;
            }
        }
        let d = self.drafts.save_draft(actor, &d).await?;
        let Ok(message) = sent else {
            return Ok(d);
        };
        if s.sent_copy == SentCopy::Append
            && let Err(e) = self.imap.append(l, &s.sent_folder, &message, false).await
        {
            (self.warn)(&format!("sent copy of draft {} not filed: {e}", d.0.id));
        }
        self.remove_copy(m, l, &d, d.0.copy).await;
        Ok(d)
    }

    /// One attachment of a received message, for an agent to look at.
    pub async fn read_attachment(
        &self,
        actor: &Actor,
        mailbox: Uuid,
        folder: &str,
        uid: u32,
        id: String,
    ) -> Result<AttachmentFile> {
        self.take_attachment(actor, mailbox, folder, uid, id, MAX_INLINE)
            .await
    }

    async fn take_attachment(
        &self,
        actor: &Actor,
        mailbox: Uuid,
        folder: &str,
        uid: u32,
        id: String,
        max: i64,
    ) -> Result<AttachmentFile> {
        let folder = folder_or_inbox(folder);
        let note = Note::mailbox(mailbox, format!("{}/{id}", place(&folder, uid)));
        recorded!(self, actor, "get_attachment", note, |s, a| {
            if uid == 0 || id.trim().is_empty() {
                return Err(refusal(
                    Kind::Invalid,
                    "uid and attachment_id are required; take them from get_message",
                ));
            }
            let (_, l) = s.open(&a, mailbox).await?;
            s.imap.attachment(&l, &folder, uid, &id, max).await
        })
    }

    /// Puts a file on a draft and refreshes its copy in Drafts.
    pub async fn attach(
        &self,
        actor: &Actor,
        id: Uuid,
        version: i64,
        name: String,
        content_type: String,
        data: Vec<u8>,
    ) -> Result<Draft> {
        recorded!(
            self,
            actor,
            "add_attachment",
            Note::object(id),
            |s, a, n| {
                let max = s.operator.limits().await?.inline();
                let f = AttachmentFile::new((s.new_id)(), &name, &content_type, data, max)?;
                s.attach_file(&a, &mut n, id, version, f).await
            }
        )
    }

    /// Puts an attachment of a received message on a draft.
    #[allow(clippy::too_many_arguments)]
    pub async fn forward_attachment(
        &self,
        actor: &Actor,
        id: Uuid,
        version: i64,
        from: Uuid,
        folder: &str,
        uid: u32,
        attachment: String,
    ) -> Result<Draft> {
        let max = self.operator.limits().await?.file;
        let found = self.take_attachment(actor, from, folder, uid, attachment, max);
        let AttachmentFile { info, data } = found.await?;
        recorded!(
            self,
            actor,
            "forward_attachment",
            Note::object(id),
            |s, a, n| {
                let new = (s.new_id)();
                let f = AttachmentFile::new(new, &info.name, &info.content_type, data, max)?;
                s.attach_file(&a, &mut n, id, version, f).await
            }
        )
    }

    async fn attach_file(
        &self,
        actor: &Actor,
        note: &mut Note,
        id: Uuid,
        version: i64,
        f: AttachmentFile,
    ) -> Result<Draft> {
        let on = (self.put_on_draft(actor, note, id, version, f.info.clone())).await?;
        let (drafts, add) = (&self.drafts, [f]);
        let d = (drafts.save_draft_files(actor, &on.draft, &add, &[])).await?;
        self.copy_to_drafts(actor, &on.mailbox, &on.login, d, on.old)
            .await
    }

    /// Adds the file to the draft. The caller saves both and then refreshes the
    /// copy in Drafts.
    pub(super) async fn put_on_draft(
        &self,
        actor: &Actor,
        note: &mut Note,
        id: Uuid,
        version: i64,
        f: AttachmentInfo,
    ) -> Result<Attached> {
        let mut draft = self.load_draft(actor, id, version).await?;
        note.draft(&draft);
        let (mailbox, login) = self.open(actor, draft.0.mailbox_id).await?;
        let limits = self.operator.limits().await?;
        let old = draft.0.copy;
        draft.attach(&mailbox, f, &limits, (self.now)())?;
        Ok(Attached {
            draft,
            mailbox,
            login,
            limits,
            old,
        })
    }

    /// Takes a file off a draft.
    pub async fn detach(&self, actor: &Actor, id: Uuid, version: i64, file: Uuid) -> Result<Draft> {
        recorded!(
            self,
            actor,
            "remove_attachment",
            Note::object(id),
            |s, a, n| {
                let mut d = s.load_draft(&a, id, version).await?;
                n.draft(&d);
                let (m, l) = s.open(&a, d.0.mailbox_id).await?;
                let old = d.0.copy;
                d.detach(&m, file, (s.now)())?;
                let d = s.drafts.save_draft_files(&a, &d, &[], &[file]).await?;
                s.copy_to_drafts(&a, &m, &l, d, old).await
            }
        )
    }

    /// One file of a draft, for the owner to look at.
    pub async fn draft_file(&self, actor: &Actor, id: Uuid, file: Uuid) -> Result<AttachmentFile> {
        let d = self.load_draft(actor, id, 0).await?;
        let missing = || -> Error {
            let words = format!("the draft has no attachment {file}");
            refusal(Kind::NotFound, words)
        };
        let info = d.0.attachments.iter().find(|a| a.id == file);
        let info = info.ok_or_else(missing)?.clone();
        if info.link {
            return Err(refusal(
                Kind::Invalid,
                format!("{:?} is behind a link; download it there", info.name),
            ));
        }
        let files = self.drafts.draft_files(actor, id).await?;
        let data = files.into_iter().find(|(id, _)| *id == file);
        Ok(AttachmentFile {
            info,
            data: data.ok_or_else(missing)?.1,
        })
    }
}
