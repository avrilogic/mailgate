//! mailgate as the OAuth 2.1 authorization server of its own agents: clients
//! register themselves (RFC 7591), a person grants one of them access to some
//! of their mailboxes (a connection), and the client gets tokens bound to that
//! connection.

mod client;
mod connection;
mod error;
mod grant;
mod ports;
mod service;

pub use client::*;
pub use connection::*;
pub use error::*;
pub use grant::*;
pub use ports::*;
pub use service::{ClientAuth, Next, Pair, Pending, Service};
