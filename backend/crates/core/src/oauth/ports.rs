//! What the authorization server needs from outside.

use crate::kernel::{Actor, Result, Time, Uuid, async_trait};

use super::{Client, Code, Connection, ConnectionData, Request, Token};

/// Keeps clients, requests, connections, codes and tokens. Every method is one
/// transaction. What is not there is `Kind::NotFound`; connections are there
/// only for their owner.
#[async_trait]
pub trait Store: Send + Sync {
    async fn insert_client(&self, c: &Client) -> Result<()>;
    async fn client(&self, id: &str) -> Result<Client>;

    /// Also forgets the requests that expired.
    async fn insert_request(&self, r: &Request) -> Result<()>;
    async fn request(&self, id: Uuid) -> Result<Request>;
    /// Ends a request that the person refused.
    async fn delete_request(&self, id: Uuid) -> Result<()>;

    /// Ends the request and stores the connection (new, or saved with its
    /// version) and the code, all or nothing. `Kind::NotFound` if the request
    /// is gone, `Kind::Conflict` if the connection changed.
    async fn grant(
        &self,
        actor: &Actor,
        request: Uuid,
        c: &Connection,
        is_new: bool,
        code: &Code,
    ) -> Result<()>;

    /// The actor's active connection to a client.
    async fn active_connection(&self, actor: &Actor, client: &str) -> Result<Connection>;
    async fn connection(&self, actor: &Actor, id: Uuid) -> Result<Connection>;
    /// Writes a connection if its version is unchanged; a revoked one loses its
    /// tokens in the same transaction.
    async fn save_connection(&self, actor: &Actor, c: &Connection) -> Result<Connection>;
    /// Does that for several, all or none.
    async fn save_connections(&self, actor: &Actor, list: &[Connection]) -> Result<()>;
    /// Newest first.
    async fn list_connections(&self, actor: &Actor) -> Result<Vec<ConnectionRow>>;

    /// Removes and returns a code.
    async fn take_code(&self, hash: &[u8]) -> Result<Code>;
    /// A token with its connection.
    async fn token(&self, hash: &[u8]) -> Result<(Token, Connection)>;
    /// Stores new tokens and notes that their connection is used. `old` is
    /// marked as used in the same transaction, unless somebody was faster:
    /// then it is `Kind::Conflict` and nothing is stored.
    async fn issue_tokens(
        &self,
        old: Option<&[u8]>,
        tokens: &[Token],
        connection: Uuid,
        now: Time,
    ) -> Result<()>;
    /// Deletes every token of a family.
    async fn revoke_family(&self, family: Uuid) -> Result<()>;
    /// Deletes one token and, for a refresh token, its family. An unknown one
    /// is no error.
    async fn revoke_token(&self, hash: &[u8]) -> Result<()>;
}

/// A connection in the list, with its client's name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectionRow {
    pub data: ConnectionData,
    pub client_name: String,
}

/// Makes tokens and secrets, and hashes them for the store.
pub trait Secrets: Send + Sync {
    fn new_token(&self) -> String;
    fn hash_token(&self, token: &str) -> Vec<u8>;
}

/// Knows whether an account is active; another module keeps them.
#[async_trait]
pub trait Accounts: Send + Sync {
    async fn active(&self, id: Uuid) -> Result<bool>;
}

/// Checks that mailboxes belong to the actor; another module keeps them.
#[async_trait]
pub trait Mailboxes: Send + Sync {
    /// `Kind::NotFound` if one of them is not the actor's.
    async fn owned(&self, actor: &Actor, ids: &[Uuid]) -> Result<()>;
}
