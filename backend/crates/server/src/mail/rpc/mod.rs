//! Serves MailboxService and DraftService. It translates between protobuf and
//! the core and decides nothing.

pub mod drafts;
pub mod mailboxes;

use buffa::{EnumValue, Enumeration};

/// Finds the value the contract's word stands for; none for one that is not
/// set or unknown.
fn back<T: Copy, E: Enumeration>(
    all: &[T],
    word: fn(T) -> EnumValue<E>,
    given: EnumValue<E>,
) -> Option<T> {
    all.iter().copied().find(|value| word(*value) == given)
}
