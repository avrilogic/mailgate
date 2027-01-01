//! The adapters of the authorization server.

pub mod pg;
pub mod rpc;
pub mod web;

use mailgate_core::oauth::Secrets;

use crate::password::{Passwords, hash_token, random_text};

impl Secrets for Passwords {
    fn new_token(&self) -> String {
        random_text()
    }

    fn hash_token(&self, token: &str) -> Vec<u8> {
        hash_token(token)
    }
}
