//! Everything around the mail module: where it keeps mailboxes, drafts and files,
//! the mail servers, and the ways in for people and agents.

pub mod autoconfig;
pub mod files;
pub mod imap;
pub mod mcp;
pub mod pg;
pub mod rpc;
pub mod smtp;
pub mod web;
mod wire;

use mailgate_core::kernel::{Result, Uuid};
use mailgate_core::mail::{Tokens, Vault};

use crate::password::{Passwords, hash_token, random_text};
use crate::seal::Sealer;

impl Vault for Sealer {
    fn seal(&self, owner: Uuid, secret: &str) -> Result<Vec<u8>> {
        self.seal(owner, secret)
    }

    fn open(&self, owner: Uuid, sealed: &[u8]) -> Result<String> {
        self.open(owner, sealed)
    }
}

impl Tokens for Passwords {
    fn new_token(&self) -> String {
        random_text()
    }

    fn hash_token(&self, token: &str) -> Vec<u8> {
        hash_token(token)
    }
}
