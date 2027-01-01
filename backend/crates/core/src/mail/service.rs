//! The use cases with mailboxes and messages.

use std::sync::Arc;

use crate::kernel::{Actor, Clock, Ids, Kind, Record, Result, Spawn, Uuid, Warn, refusal, to_end};

use super::*;

pub(super) const DEFAULT_LIMIT: i64 = 20;
pub(super) const MAX_LIMIT: i64 = 100;
const DEFAULT_MAX_CHARS: i64 = 20_000;
const MAX_CHARS: i64 = 200_000;
const MAX_PASSWORD: usize = 500;

/// Holds the use cases. It loads, lets the aggregate decide, saves, and talks
/// to mail servers only outside a transaction. What changes something goes to
/// its end even if the caller leaves.
#[derive(Clone)]
pub struct Service {
    pub store: Arc<dyn Store>,
    pub drafts: Arc<dyn Drafts>,
    pub uploads: Arc<dyn Uploads>,
    pub shared: Arc<dyn SharedFiles>,
    pub tokens: Arc<dyn Tokens>,
    pub vault: Arc<dyn Vault>,
    pub imap: Arc<dyn Imap>,
    pub smtp: Arc<dyn Smtp>,
    pub discovery: Arc<dyn Discovery>,
    pub audit: Arc<dyn Record>,
    pub operator: Arc<dyn Operator>,
    /// None if the server has no folder for them; `Limits::link` is 0 then.
    pub files: Option<Arc<dyn Files>>,
    /// The start of every link to a file; its token follows.
    pub files_url: String,
    pub notifier: Option<Arc<dyn Notifier>>,
    pub changes: Option<Arc<dyn Changes>>,
    pub now: Clock,
    pub new_id: Ids,
    pub spawn: Spawn,
    pub warn: Warn,
}

/// What the log of actions says about a call. The call fills in what it
/// learns.
#[derive(Default)]
pub(super) struct Note {
    pub mailbox: Option<Uuid>,
    pub object: String,
    /// The draft that open web apps read again.
    pub draft: Option<Uuid>,
}

impl Note {
    /// About one mailbox.
    pub fn mailbox(id: Uuid, object: impl Into<String>) -> Note {
        Note {
            mailbox: Some(id),
            object: object.into(),
            draft: None,
        }
    }

    /// About something whose mailbox is not known yet.
    pub fn object(id: Uuid) -> Note {
        Note {
            object: id.to_string(),
            ..Note::default()
        }
    }

    pub fn draft(&mut self, d: &Draft) {
        (self.mailbox, self.draft) = (Some(d.0.mailbox_id), Some(d.0.id));
    }
}

/// Does `$work` to its end and records it as `$action`. The work gets a clone
/// of the service, the actor, and the note if it has more to say.
macro_rules! recorded {
    ($service:expr, $actor:expr, $action:literal, $note:expr, |$s:ident, $a:ident| $work:block) => {
        recorded!(@ $service, $actor, $action, $note, $s, $a, (note), note, $work)
    };
    ($service:expr, $actor:expr, $action:literal, $note:expr,
     |$s:ident, $a:ident, $n:ident| $work:block) => {
        recorded!(@ $service, $actor, $action, $note, $s, $a, (mut $n), $n, $work)
    };
    (@ $service:expr, $actor:expr, $action:literal, $note:expr,
     $s:ident, $a:ident, ($($bound:tt)+), $n:ident, $work:block) => {{
        let ($s, $a): (Service, Actor) = ($service.clone(), $actor.clone());
        let $($bound)+: Note = $note;
        to_end($service.spawn, async move {
            let done: Result<_> = async { $work }.await;
            $s.record(&$a, $action, &$n, done.as_ref().err()).await;
            done
        })
        .await
    }};
}
pub(super) use recorded;

fn check_password(p: &str) -> Result<()> {
    if p.is_empty() || p.len() > MAX_PASSWORD {
        return Err(refusal(
            Kind::Invalid,
            format!("the password must have 1 to {MAX_PASSWORD} characters"),
        ));
    }
    Ok(())
}

fn login(s: &Settings, password: String) -> Login {
    Login {
        address: s.address.clone(),
        username: s.username.clone(),
        password,
        imap: s.imap.clone(),
        smtp: s.smtp.clone(),
    }
}

fn only_the_owner(actor: &Actor, what: &str) -> Result<()> {
    match actor.agent() {
        true => Err(refusal(
            Kind::Forbidden,
            format!("only the owner can {what}"),
        )),
        false => Ok(()),
    }
}

/// The folder somebody named, or the inbox.
pub(super) fn folder_or_inbox(folder: &str) -> String {
    match folder.trim() {
        "" => "INBOX".into(),
        folder => folder.into(),
    }
}

/// How the log of actions names a message.
pub(super) fn place(folder: &str, uid: u32) -> String {
    format!("{folder}/{uid}")
}

impl Service {
    pub(super) async fn record(
        &self,
        actor: &Actor,
        action: &str,
        note: &Note,
        failure: Option<&crate::kernel::Error>,
    ) {
        if let (Some(changes), Some(draft)) = (&self.changes, note.draft) {
            changes.draft_changed(actor.id, draft);
        }
        self.audit
            .record(actor, action, note.mailbox, &note.object, failure)
            .await;
    }

    fn mailbox_changed(&self, actor: &Actor, id: Uuid) {
        if let Some(changes) = &self.changes {
            changes.mailbox_changed(actor.id, id);
        }
    }

    /// Proposes server settings for an address.
    pub async fn suggest(&self, text: &str) -> Result<Suggestion> {
        self.discovery.suggest(&address(text)?).await
    }

    /// Logs in to both servers.
    async fn check(&self, l: &Login) -> Result<Folders> {
        let found = self.imap.check(l).await?;
        self.smtp.check(l).await?;
        Ok(found)
    }

    /// Tries settings and a password without saving anything.
    pub async fn test(&self, s: Settings, password: String) -> Result<Folders> {
        let s = s.clean()?;
        check_password(&password)?;
        self.check(&login(&s, password)).await
    }

    /// Checks the login and saves the mailbox. A mailbox that cannot log in is
    /// not saved.
    pub async fn create(&self, actor: &Actor, s: Settings, password: String) -> Result<Mailbox> {
        only_the_owner(actor, "add mailboxes")?;
        let s = s.clean()?;
        check_password(&password)?;
        let (me, actor) = (self.clone(), actor.clone());
        to_end(self.spawn, async move {
            let found = me.check(&login(&s, password.clone())).await?;
            let id = (me.new_id)();
            let sealed = me.vault.seal(id, &password)?;
            let m = Mailbox::new(id, actor.id, s, sealed, &found, (me.now)())?;
            me.store.insert_mailbox(&m).await?;
            let note = Note::mailbox(id, "");
            me.record(&actor, "mailbox.create", &note, None).await;
            me.mailbox_changed(&actor, id);
            Ok(m)
        })
        .await
    }

    /// Changes settings; an empty password keeps the old one. Changes of how to
    /// log in are tried first.
    pub async fn update(
        &self,
        actor: &Actor,
        id: Uuid,
        version: i64,
        s: Settings,
        password: String,
    ) -> Result<Mailbox> {
        only_the_owner(actor, "change mailboxes")?;
        let (me, actor) = (self.clone(), actor.clone());
        to_end(self.spawn, async move {
            let mut m = me.load(&actor, id, version).await?;
            let mut sealed = None;
            if !password.is_empty() {
                check_password(&password)?;
                sealed = Some(me.vault.seal(id, &password)?);
            }
            let check = m.needs_check(&s, sealed.is_some());
            m.change(s, sealed, (me.now)())?;
            if check {
                let password = match password.is_empty() {
                    true => me.vault.open(id, &m.data().secret)?,
                    false => password,
                };
                let found = me.check(&login(&m.data().settings, password)).await?;
                m.checked(&found, (me.now)());
            }
            let saved = me.store.save_mailbox(&actor, &m).await;
            let note = Note::mailbox(id, "");
            me.record(&actor, "mailbox.update", &note, saved.as_ref().err())
                .await;
            me.mailbox_changed(&actor, id);
            saved
        })
        .await
    }

    /// Removes a mailbox.
    pub async fn delete(&self, actor: &Actor, id: Uuid, version: i64) -> Result<()> {
        only_the_owner(actor, "remove mailboxes")?;
        let m = self.load(actor, id, version).await?;
        let (me, actor) = (self.clone(), actor.clone());
        to_end(self.spawn, async move {
            let done = me.store.delete_mailbox(&actor, &m).await;
            let note = Note::mailbox(id, "");
            me.record(&actor, "mailbox.delete", &note, done.as_ref().err())
                .await;
            me.mailbox_changed(&actor, id);
            done
        })
        .await
    }

    /// One mailbox the actor may use.
    pub async fn get(&self, actor: &Actor, id: Uuid) -> Result<Mailbox> {
        if !actor.may_use(id) {
            return Err(refusal(Kind::NotFound, "there is no such mailbox"));
        }
        self.store.get_mailbox(actor, id).await
    }

    /// The mailboxes the actor may use, by name.
    pub async fn list(&self, actor: &Actor) -> Result<Vec<Mailbox>> {
        let mut list = self.store.list_mailboxes(actor).await?;
        list.retain(|m| actor.may_use(m.data().id));
        if actor.agent() {
            self.record(actor, "list_mailboxes", &Note::default(), None)
                .await;
        }
        Ok(list)
    }

    async fn load(&self, actor: &Actor, id: Uuid, version: i64) -> Result<Mailbox> {
        let m = self.get(actor, id).await?;
        if m.data().version != version {
            return Err(refusal(
                Kind::Conflict,
                "the mailbox was changed in the meantime; reload it",
            ));
        }
        Ok(m)
    }

    /// Loads a mailbox for reading, and its login.
    pub(super) async fn open(&self, actor: &Actor, id: Uuid) -> Result<(Mailbox, Login)> {
        let m = self.get(actor, id).await?;
        let password = self.vault.open(id, &m.data().secret)?;
        let l = login(&m.data().settings, password);
        Ok((m, l))
    }

    /// Lists the folders of a mailbox.
    pub async fn folders(&self, actor: &Actor, id: Uuid) -> Result<Vec<Folder>> {
        let note = Note::mailbox(id, "");
        recorded!(self, actor, "list_folders", note, |s, a| {
            let (_, l) = s.open(&a, id).await?;
            s.imap.folders(&l).await
        })
    }

    /// Finds messages in one folder, newest first.
    pub async fn search(&self, actor: &Actor, id: Uuid, mut q: Query) -> Result<Vec<Summary>> {
        q.folder = folder_or_inbox(&q.folder);
        let note = Note::mailbox(id, q.folder.clone());
        recorded!(self, actor, "search_messages", note, |s, a| {
            if !(0..=MAX_LIMIT).contains(&q.limit) {
                return Err(refusal(
                    Kind::Invalid,
                    format!("limit must be 1 to {MAX_LIMIT}"),
                ));
            }
            if q.limit == 0 {
                q.limit = DEFAULT_LIMIT;
            }
            if matches!((q.since, q.before), (Some(since), Some(before)) if since >= before) {
                return Err(refusal(Kind::Invalid, "since must be before before"));
            }
            let (_, l) = s.open(&a, id).await?;
            s.imap.search(&l, &q).await
        })
    }

    /// One message with at most `limit` characters of text; 0 for the usual
    /// number.
    pub async fn read(
        &self,
        actor: &Actor,
        id: Uuid,
        folder: &str,
        uid: u32,
        limit: i64,
    ) -> Result<Message> {
        let folder = folder_or_inbox(folder);
        let note = Note::mailbox(id, place(&folder, uid));
        recorded!(self, actor, "get_message", note, |s, a| {
            if uid == 0 {
                return Err(refusal(
                    Kind::Invalid,
                    "uid is required; take it from search_messages",
                ));
            }
            if !(0..=MAX_CHARS).contains(&limit) {
                return Err(refusal(
                    Kind::Invalid,
                    format!("max_chars must be 1 to {MAX_CHARS}"),
                ));
            }
            let limit = if limit == 0 { DEFAULT_MAX_CHARS } else { limit };
            let (_, l) = s.open(&a, id).await?;
            s.imap.message(&l, &folder, uid, limit as usize).await
        })
    }
}
