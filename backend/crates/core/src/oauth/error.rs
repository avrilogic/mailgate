//! What goes wrong between mailgate and a client.

use crate::kernel;

/// An error as OAuth words it for the client, with its code (RFC 6749 §5.2,
/// §4.1.2.1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub code: &'static str,
    pub description: String,
}

pub(super) fn error(code: &'static str, description: impl Into<String>) -> Error {
    Error {
        code,
        description: description.into(),
    }
}

/// Why a client did not get what it asked for.
#[derive(Debug)]
pub enum Failure {
    OAuth(Error),
    Other(kernel::Error),
}

pub type Answer<T> = std::result::Result<T, Failure>;

impl From<Error> for Failure {
    fn from(e: Error) -> Self {
        Failure::OAuth(e)
    }
}

impl From<kernel::Error> for Failure {
    fn from(e: kernel::Error) -> Self {
        Failure::Other(e)
    }
}
