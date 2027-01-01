//! What accounts need from outside.

use crate::kernel::{Actor, Result, Time, Uuid, async_trait};

use super::{Account, Invitation, Session};

/// Keeps accounts and sessions. Every method is one transaction.
#[async_trait]
pub trait Store: Send + Sync {
    /// Adds an account; `Kind::Exists` if the e-mail address is taken.
    async fn insert(&self, a: &Account) -> Result<()>;
    /// This and the next two are `Kind::NotFound` if there is none. An expired
    /// session is none.
    async fn by_id(&self, id: Uuid) -> Result<Account>;
    async fn by_email(&self, email: &str) -> Result<Account>;
    async fn by_session(&self, token_hash: &[u8], now: Time) -> Result<Account>;
    /// Every account, by e-mail address.
    async fn list(&self) -> Result<Vec<Account>>;
    /// Stores a session and forgets expired ones. `version` is that of the
    /// account the sign-in was checked with; `Kind::Conflict` if it changed
    /// since.
    async fn start_session(&self, s: &Session, version: i64) -> Result<()>;
    async fn end_session(&self, token_hash: &[u8]) -> Result<()>;
    /// Stores `a` and ends every session except `keep`; `Kind::Conflict` if `a`
    /// changed since it was read.
    async fn save_password(&self, a: &Account, keep: &[u8]) -> Result<()>;
    /// Stores `a` and ends all access to it: sessions, and the codes and tokens
    /// of agents. `admins` is the number of active admins the decision was made
    /// with; `Kind::Conflict` if it or `a` changed since.
    async fn end_access(&self, a: &Account, admins: usize) -> Result<()>;

    async fn insert_invitation(&self, i: &Invitation) -> Result<()>;
    /// Every invitation, newest first.
    async fn list_invitations(&self) -> Result<Vec<Invitation>>;
    /// Removes an unused invitation; `Kind::NotFound` if there is none.
    async fn delete_invitation(&self, id: Uuid) -> Result<()>;
    async fn invitation_by_token(&self, token_hash: &[u8]) -> Result<Invitation>;
    /// Adds an account in one transaction: it spends the invitation (if any;
    /// `Kind::Conflict` if it was spent in the meantime), links the Google
    /// identity (if any) and starts the session.
    async fn join(
        &self,
        a: &Account,
        invitation: Option<Uuid>,
        google: Option<&Identity>,
        s: &Session,
    ) -> Result<()>;

    /// Finds the account linked to a Google subject.
    async fn by_google(&self, subject: &str) -> Result<Account>;
    /// Links an identity; `Kind::Exists` if it belongs to somebody.
    async fn link_google(&self, account: Uuid, id: &Identity, now: Time) -> Result<()>;
    async fn unlink_google(&self, account: Uuid) -> Result<()>;
    /// The linked Google address; `Kind::NotFound` if there is none.
    async fn google_of(&self, account: Uuid) -> Result<String>;
}

/// The agents a person let in; another module keeps them.
#[async_trait]
pub trait Connections: Send + Sync {
    /// Ends all of the actor's connections, or none.
    async fn revoke_connections(&self, actor: &Actor) -> Result<()>;
}

/// A verified Google account.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Identity {
    pub subject: String,
    pub email: String,
    pub name: String,
}

/// Makes and checks what must not be guessable. Hashing a password is slow on
/// purpose, so it is waited for.
#[async_trait]
pub trait Secrets: Send + Sync {
    async fn hash_password(&self, password: &str) -> Result<String>;
    async fn verify_password(&self, hash: &str, password: &str) -> Result<bool>;
    /// Returns a first password to hand over.
    fn new_password(&self) -> String;
    /// Returns a session token; `hash_token` is what the store keeps.
    fn new_token(&self) -> String;
    fn hash_token(&self, token: &str) -> Vec<u8>;
}
