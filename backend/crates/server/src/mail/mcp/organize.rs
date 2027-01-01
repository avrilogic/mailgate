//! The tools that keep a mailbox in order.

use mailgate_core::kernel::{Actor, Result};
use mailgate_core::mail::Service;
use rmcp::schemars::{self, JsonSchema};
use serde::{Deserialize, Serialize};

use super::mailbox;
use crate::mcpx::{Tool, adds, tool};

pub(super) fn tools(mails: &Service) -> Vec<Tool> {
    vec![
        tool(
            mails,
            "move_message",
            "Move a message to another folder of the same mailbox (names from list_folders). Not on send level read.",
            move_to,
        )
        .hints(adds()),
        tool(
            mails,
            "mark_message",
            "Set or clear flags of a message: seen (read), flagged (starred), answered. Not on send level read.",
            mark,
        )
        .hints(adds()),
        tool(
            mails,
            "delete_message",
            "Move a message to the Trash folder. mailgate never deletes for good; the owner empties the Trash. Not on send level read.",
            trash,
        ),
    ]
}

#[derive(Serialize, JsonSchema)]
struct Done {
    done: bool,
}

#[derive(Deserialize, JsonSchema)]
struct MoveIn {
    mailbox_id: String,
    /// default INBOX
    #[serde(default)]
    folder: String,
    uid: u32,
    to_folder: String,
}

async fn move_to(mails: Service, actor: Actor, input: MoveIn) -> Result<Done> {
    let id = mailbox(&input.mailbox_id)?;
    let (folder, to) = (&input.folder, &input.to_folder);
    let moved = mails.move_message(&actor, id, folder, input.uid, to);
    moved.await?;
    Ok(Done { done: true })
}

#[derive(Deserialize, JsonSchema)]
struct MarkIn {
    mailbox_id: String,
    /// default INBOX
    #[serde(default)]
    folder: String,
    uid: u32,
    /// flags to set: seen, flagged, answered
    #[serde(default)]
    set: Vec<String>,
    /// flags to clear
    #[serde(default)]
    clear: Vec<String>,
}

async fn mark(mails: Service, actor: Actor, input: MarkIn) -> Result<Done> {
    let id = mailbox(&input.mailbox_id)?;
    let (folder, uid) = (&input.folder, input.uid);
    let marked = mails.mark_message(&actor, id, folder, uid, input.set, input.clear);
    marked.await?;
    Ok(Done { done: true })
}

#[derive(Deserialize, JsonSchema)]
struct MessageIn {
    mailbox_id: String,
    /// default INBOX
    #[serde(default)]
    folder: String,
    uid: u32,
}

async fn trash(mails: Service, actor: Actor, input: MessageIn) -> Result<Done> {
    let id = mailbox(&input.mailbox_id)?;
    let moved = mails.trash_message(&actor, id, &input.folder, input.uid);
    moved.await?;
    Ok(Done { done: true })
}
