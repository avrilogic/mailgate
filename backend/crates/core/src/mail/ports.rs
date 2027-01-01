//! What mail needs from outside: a database, mail servers, a disk.

use crate::kernel::{Actor, Result, Time, Uuid, async_trait};

use super::{
    AttachmentFile, AttachmentInfo, Draft, DraftCopy, DraftData, DraftState, Folders, Limits,
    Mailbox, Server, SharedFile, Upload,
};

/// Keeps mailboxes. Every method is one transaction and sees only the actor's
/// own mailboxes; anything else is `Kind::NotFound`.
#[async_trait]
pub trait Store: Send + Sync {
    async fn insert_mailbox(&self, m: &Mailbox) -> Result<()>;
    async fn get_mailbox(&self, actor: &Actor, id: Uuid) -> Result<Mailbox>;
    /// Writes `m` if the stored version is still the one `m` was read with;
    /// otherwise `Kind::Conflict`.
    async fn save_mailbox(&self, actor: &Actor, m: &Mailbox) -> Result<Mailbox>;
    async fn delete_mailbox(&self, actor: &Actor, m: &Mailbox) -> Result<()>;
    async fn list_mailboxes(&self, actor: &Actor) -> Result<Vec<Mailbox>>;
}

/// Keeps drafts, with the same rules as [`Store`].
#[async_trait]
pub trait Drafts: Send + Sync {
    async fn insert_draft(&self, d: &Draft) -> Result<()>;
    async fn get_draft(&self, actor: &Actor, id: Uuid) -> Result<Draft>;
    async fn save_draft(&self, actor: &Actor, d: &Draft) -> Result<Draft>;
    async fn delete_draft(&self, actor: &Actor, d: &Draft) -> Result<()>;
    /// Saves the draft with its attachments added and removed, in one
    /// transaction (version check as `save_draft`).
    async fn save_draft_files(
        &self,
        actor: &Actor,
        d: &Draft,
        add: &[AttachmentFile],
        remove: &[Uuid],
    ) -> Result<Draft>;
    /// The bytes of the draft's attachments by id.
    async fn draft_files(&self, actor: &Actor, draft: Uuid) -> Result<Vec<(Uuid, Vec<u8>)>>;
    /// Counts the mailbox's drafts sent since then that needed no approval
    /// (allowlist or direct).
    async fn sent_without_approval(&self, actor: &Actor, mailbox: Uuid, since: Time)
    -> Result<i64>;
    /// A read model: newest first.
    async fn list_drafts(&self, actor: &Actor, f: &DraftFilter) -> Result<Vec<Draft>>;
}

/// Keeps files on their way to a draft.
#[async_trait]
pub trait Uploads: Send + Sync {
    /// Adds an upload unless the account has `max` of them that are neither
    /// used nor expired; then it is `Kind::Exhausted`. Two at the same time
    /// cannot both take the last place.
    async fn insert_upload(&self, u: &Upload, max: i64, now: Time) -> Result<()>;
    /// Finds an upload of an active account by its token's hash. The token is
    /// the right to it, so there is no actor.
    async fn upload_by_token(&self, token_hash: &[u8]) -> Result<Upload>;
    async fn get_upload(&self, actor: &Actor, id: Uuid) -> Result<Upload>;
    /// Writes `u` if the stored version is still the one `u` was read with
    /// (otherwise `Kind::Conflict`) and moves `u` to the new version. Pieces
    /// that no longer belong to it go in the same transaction.
    async fn save_upload(&self, u: &mut Upload) -> Result<()>;
    /// `save_upload` for one that takes room for its file. If all files
    /// together would then take more than `space`, it is [`super::no_space`].
    /// Two at the same time cannot both take the last room.
    async fn reserve_upload(&self, u: &mut Upload, space: i64, now: Time) -> Result<()>;
    /// Keeps piece `n` of the running transfer; `Kind::Conflict` if another one
    /// took its place.
    async fn add_chunk(&self, u: &Upload, n: i32, data: &[u8]) -> Result<()>;
    /// Saves the draft with the upload's bytes as its file `f` and the used
    /// upload, in one transaction; version checks as `save_draft` and
    /// `save_upload`.
    async fn save_draft_upload(
        &self,
        actor: &Actor,
        d: &Draft,
        f: &AttachmentInfo,
        u: &mut Upload,
    ) -> Result<Draft>;
    /// Deletes what expired by now, except transfers that started after
    /// `stalled`.
    async fn delete_expired_uploads(&self, now: Time, stalled: Time) -> Result<u64>;
}

/// Keeps what is known about files behind links; [`Files`] has their bytes.
#[async_trait]
pub trait SharedFiles: Send + Sync {
    /// Saves the draft, its new file `f` and the used upload, in one
    /// transaction; version checks as `save_draft` and `save_upload`.
    async fn save_draft_shared(
        &self,
        actor: &Actor,
        d: &Draft,
        f: &SharedFile,
        u: &mut Upload,
    ) -> Result<Draft>;
    /// Finds the file of an active account. The token is the right to it, so
    /// there is no actor.
    async fn shared_by_token(&self, token: &str) -> Result<SharedFile>;
    /// The files of these drafts.
    async fn shared_of(&self, actor: &Actor, drafts: &[Uuid]) -> Result<Vec<SharedFile>>;
    /// Writes `f` if the stored version is still the one `f` was read with;
    /// otherwise `Kind::Conflict`.
    async fn save_shared(&self, f: &SharedFile) -> Result<()>;
    /// What all files take, those on their way included.
    async fn used_space(&self, now: Time) -> Result<i64>;
    /// Those of `files` that an upload or a file still available at that time
    /// names.
    async fn needed_files(&self, files: &[Uuid], at: Time) -> Result<Vec<Uuid>>;
}

/// Keeps bytes that are too many for the database.
#[async_trait]
pub trait Files: Send + Sync {
    /// Starts a new file. It is safe on the disk once `close` returned no
    /// error.
    async fn create(&self, id: Uuid) -> Result<Box<dyn Sink>>;
    async fn open(&self, id: Uuid) -> Result<Box<dyn Source>>;
    /// Is content if there is no such file.
    async fn delete(&self, id: Uuid) -> Result<()>;
    async fn list(&self) -> Result<Vec<Uuid>>;
}

/// A file that is being written.
#[async_trait]
pub trait Sink: Send {
    async fn write(&mut self, data: &[u8]) -> Result<()>;
    async fn close(self: Box<Self>) -> Result<()>;
}

/// A file to read, from any place in it.
#[async_trait]
pub trait Source: Send {
    /// At most `most` bytes from `offset`; empty at the end.
    async fn read(&mut self, offset: u64, most: usize) -> Result<Vec<u8>>;
}

/// The bytes that somebody sends.
#[async_trait]
pub trait Body: Send {
    /// The next piece, or none at the end.
    async fn next(&mut self) -> std::result::Result<Option<Vec<u8>>, BrokenOff>;
}

/// The sender went away, or said nothing for too long.
#[derive(Debug)]
pub struct BrokenOff;

/// Tells what the operator set. It may change at any time.
#[async_trait]
pub trait Operator: Send + Sync {
    async fn limits(&self) -> Result<Limits>;
}

/// Makes random tokens. Only a token's hash is kept.
pub trait Tokens: Send + Sync {
    fn new_token(&self) -> String;
    fn hash_token(&self, token: &str) -> Vec<u8>;
}

/// Selects a page of drafts.
#[derive(Clone, Debug, Default)]
pub struct DraftFilter {
    /// None for all mailboxes.
    pub mailbox: Option<Uuid>,
    /// Empty for every state.
    pub states: Vec<DraftState>,
    pub before: Option<Uuid>,
    /// 0 for the usual number.
    pub limit: i64,
}

/// Tells open web apps that something changed (a hint to read again).
pub trait Changes: Send + Sync {
    fn draft_changed(&self, account: Uuid, id: Uuid);
    fn mailbox_changed(&self, account: Uuid, id: Uuid);
}

/// Tells the owner that a draft waits for approval. It never fails the action.
#[async_trait]
pub trait Notifier: Send + Sync {
    async fn waiting(&self, account: Uuid, d: &DraftData, mailbox: &str);
}

/// Seals the app passwords. The mailbox id is bound in, so a sealed password
/// works only for its own mailbox.
pub trait Vault: Send + Sync {
    fn seal(&self, mailbox: Uuid, password: &str) -> Result<Vec<u8>>;
    fn open(&self, mailbox: Uuid, sealed: &[u8]) -> Result<String>;
}

/// Everything needed to reach a mailbox.
#[derive(Clone)]
pub struct Login {
    pub address: String,
    pub username: String,
    pub password: String,
    pub imap: Server,
    pub smtp: Server,
}

/// Reads and files messages. Its refusals have a text for the owner (wrong
/// password, server not reachable); they never show the password.
#[async_trait]
pub trait Imap: Send + Sync {
    /// Logs in and finds the special folders.
    async fn check(&self, l: &Login) -> Result<Folders>;
    async fn folders(&self, l: &Login) -> Result<Vec<Folder>>;
    async fn search(&self, l: &Login, q: &Query) -> Result<Vec<Summary>>;
    async fn message(&self, l: &Login, folder: &str, uid: u32, max_chars: usize)
    -> Result<Message>;
    /// One attachment of a message, by the id `message` lists; `Kind::Invalid`
    /// if it is larger than `max`. The attachment's `id` is the nil UUID: it is
    /// on no draft.
    async fn attachment(
        &self,
        l: &Login,
        folder: &str,
        uid: u32,
        id: &str,
        max: i64,
    ) -> Result<AttachmentFile>;
    /// Moves a message to another folder.
    async fn move_to(&self, l: &Login, folder: &str, uid: u32, to: &str) -> Result<()>;
    /// Sets and clears flags: "seen", "flagged", "answered".
    async fn mark(
        &self,
        l: &Login,
        folder: &str,
        uid: u32,
        set: &[String],
        clear: &[String],
    ) -> Result<()>;
    /// Files a message; `draft` marks it as a draft, otherwise as seen.
    async fn append(&self, l: &Login, folder: &str, msg: &[u8], draft: bool) -> Result<DraftCopy>;
    /// Deletes a message filed by `append`, if the folder still has it.
    async fn remove(&self, l: &Login, folder: &str, c: DraftCopy) -> Result<()>;
}

/// Sends messages; refusals as with [`Imap`].
#[async_trait]
pub trait Smtp: Send + Sync {
    /// Logs in without sending anything.
    async fn check(&self, l: &Login) -> Result<()>;
    /// The largest message the server says it takes, in bytes; 0 if it names no
    /// limit.
    async fn max_message(&self, l: &Login) -> Result<i64>;
    /// Hands a message to the server, unless it is larger than the server takes
    /// ([`super::fits_server`]). A `Kind::Precondition` is a refusal; any other
    /// error leaves open whether it left.
    async fn send(&self, l: &Login, from: &str, to: &[String], msg: &[u8]) -> Result<()>;
}

/// Suggests server settings for an address.
#[async_trait]
pub trait Discovery: Send + Sync {
    async fn suggest(&self, address: &str) -> Result<Suggestion>;
}

/// Server settings found for an address.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Suggestion {
    pub found: bool,
    /// "autoconfig", "ispdb" or "mx".
    pub source: String,
    pub provider: String,
    pub username: String,
    pub imap: Server,
    pub smtp: Server,
}

/// One folder of a mailbox.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Folder {
    pub name: String,
    /// "inbox", "drafts", "sent", "trash", "junk", "archive" or "".
    pub special: String,
    pub messages: u32,
    pub unseen: u32,
}

/// Selects messages of one folder.
#[derive(Clone, Debug, Default)]
pub struct Query {
    pub folder: String,
    pub from: String,
    pub to: String,
    pub subject: String,
    pub text: String,
    pub since: Option<Time>,
    pub before: Option<Time>,
    pub unread: bool,
    /// 0 for the usual number.
    pub limit: i64,
}

/// One message in a list.
#[derive(Clone, Debug, Default)]
pub struct Summary {
    pub uid: u32,
    pub date: Option<Time>,
    pub from: Vec<String>,
    pub to: Vec<String>,
    pub subject: String,
    pub snippet: String,
    pub flags: Vec<String>,
    pub has_attachments: bool,
}

/// Is listed with a message; `get_attachment` fetches it by its id.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Attachment {
    pub id: String,
    pub name: String,
    pub content_type: String,
    pub size: i64,
}

/// One message to read.
#[derive(Clone, Debug, Default)]
pub struct Message {
    pub uid: u32,
    pub folder: String,
    pub date: Option<Time>,
    pub from: Vec<String>,
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub reply_to: Vec<String>,
    pub subject: String,
    pub message_id: String,
    pub in_reply_to: String,
    pub references: Vec<String>,
    pub text: String,
    pub truncated: bool,
    pub attachments: Vec<Attachment>,
}
