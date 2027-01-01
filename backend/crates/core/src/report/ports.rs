//! What reports need from outside.

use crate::kernel::{Actor, Result, Time, Uuid, async_trait};

use super::{Meta, Report, Sent, Target, Ticket, Told, Update};

/// The operator's postgate.
#[async_trait]
pub trait Inbox: Send + Sync {
    async fn submit(&self, r: &Report, m: &Meta) -> Result<Ticket>;
    /// What happened to the tool's tickets after a cursor, and the next cursor.
    async fn updates(&self, after: i64) -> Result<(Vec<Update>, i64)>;
}

/// The outpost of mailgate's author.
#[async_trait]
pub trait Upstream: Send + Sync {
    async fn submit(&self, r: &Report, m: &Meta, told: &Told) -> Result<Ticket>;
    /// The state of tickets this installation sent, each with all its replies.
    async fn states(&self, tickets: &[String]) -> Result<Vec<Update>>;
}

/// Keeps sent reports.
#[async_trait]
pub trait Store: Send + Sync {
    async fn insert(&self, s: &Sent) -> Result<()>;
    /// The actor's own reports with their replies, newest first.
    async fn list(&self, actor: &Actor) -> Result<Vec<Sent>>;
    /// The tickets of a target that may still change.
    async fn open(&self, target: Target) -> Result<Vec<String>>;
    /// Changes a report by its ticket. Returns the report's account if a reply
    /// was new. Unknown tickets are no error.
    async fn apply(&self, target: Target, u: &Update, now: Time) -> Result<Option<Uuid>>;
    /// Where the operator's feed was read up to.
    async fn cursor(&self) -> Result<i64>;
    async fn save_cursor(&self, cursor: i64) -> Result<()>;
}
