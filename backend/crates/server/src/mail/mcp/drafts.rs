//! The tools that write drafts and ask for them to be sent.

use mailgate_core::kernel::{Actor, Result, Uuid};
use mailgate_core::mail::{Content, Draft, DraftFilter, DraftState, ReplyTo, Service};
use rmcp::schemars::{self, JsonSchema};
use serde::{Deserialize, Serialize};

use super::{id, inbox_or, mailbox, moment};
use crate::mcpx::{Tool, adds, reads, tool};

pub(super) fn tools(mails: &Service) -> Vec<Tool> {
    vec![
        tool(
            mails,
            "create_draft",
            "Write a draft in a mailbox (send level drafts or higher). It is also filed in the mailbox's Drafts folder, so the owner can finish it in any mail program. For a reply give reply_to with the folder and uid of the message: subject and recipient default to the original's, and the reply is threaded. Plain text only. Nothing is sent.",
            create,
        )
        .hints(adds()),
        tool(
            mails,
            "update_draft",
            "Replace the content of a draft (all fields, as in create_draft), with the version from the last answer. A draft waiting for approval goes back to being a draft: the owner approves exactly what is sent.",
            update,
        )
        .hints(adds()),
        tool(
            mails,
            "get_draft",
            "Read a draft with its state: draft, waiting (for the owner's approval), approved, sending, sent, rejected (decision_note says why) or failed (last_error says why).",
            get,
        )
        .hints(reads()),
        tool(
            mails,
            "list_drafts",
            "List drafts, newest first; optionally of one mailbox and in one state.",
            list,
        )
        .hints(reads()),
        tool(
            mails,
            "delete_draft",
            "Delete a draft and its copy in the Drafts folder.",
            delete,
        ),
        tool(
            mails,
            "send_draft",
            "Ask for a draft to be sent, with the version from the last answer. On send level approve the owner gets it for approval and the answer is state waiting: tell the user, and check later with get_draft. On allowlist it goes out at once if every recipient is on the list; on direct it goes out at once. Past the mailbox's daily limit it waits for approval instead. On read or drafts it is refused.",
            send,
        ),
    ]
}

#[derive(Serialize, JsonSchema)]
pub(super) struct DraftOut {
    id: String,
    version: i64,
    mailbox_id: String,
    state: String,
    to: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    cc: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    bcc: Vec<String>,
    subject: String,
    text: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    html: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    in_reply_to: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    decision_note: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    last_error: String,
    /// why the copy in the Drafts folder failed; the draft itself is saved
    #[serde(skip_serializing_if = "String::is_empty")]
    drafts_folder_error: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    attachments: Vec<FileOut>,
    #[serde(skip_serializing_if = "String::is_empty")]
    sent_at: String,
    /// what happens next, in words
    #[serde(skip_serializing_if = "str::is_empty")]
    next: &'static str,
}

#[derive(Serialize, JsonSchema)]
struct FileOut {
    id: String,
    name: String,
    r#type: String,
    size: i64,
    // Not there for files attached before mailgate kept it.
    #[serde(skip_serializing_if = "String::is_empty")]
    sha256: String,
    /// too large for a mail: mailgate adds a download link with name, size and date to the end of the mail; do not write one yourself
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    link: bool,
}

pub(super) fn to_draft(d: &Draft) -> Result<DraftOut> {
    let d = d.data();
    let c = d.content.clone();
    let files = d.attachments.iter().map(|a| FileOut {
        id: a.id.to_string(),
        name: a.name.clone(),
        r#type: a.content_type.clone(),
        size: a.size,
        sha256: a.sha256.clone(),
        link: a.link,
    });
    Ok(DraftOut {
        id: d.id.to_string(),
        version: d.version,
        mailbox_id: d.mailbox_id.to_string(),
        state: d.state.to_string(),
        to: c.to,
        cc: c.cc,
        bcc: c.bcc,
        subject: c.subject,
        text: c.text,
        html: c.html,
        in_reply_to: d.in_reply_to.clone(),
        decision_note: d.decision_note.clone(),
        last_error: d.last_error.clone(),
        drafts_folder_error: d.copy_error.clone(),
        attachments: files.collect(),
        sent_at: d.sent_at.map(moment).transpose()?.unwrap_or_default(),
        next: match d.state {
            DraftState::Waiting => {
                "The owner must approve it in mailgate; nothing has been sent yet."
            }
            DraftState::Sent => "Sent.",
            DraftState::Rejected => {
                "The owner rejected it. Change it with update_draft before asking again."
            }
            DraftState::Failed => "Sending failed; only the owner can try again.",
            _ => "",
        },
    })
}

pub(super) fn draft_id(s: &str) -> Result<Uuid> {
    id(s, || {
        format!("there is no draft {s:?}; list_drafts shows the ids")
    })
}

#[derive(Deserialize, JsonSchema)]
struct ReplyIn {
    /// default INBOX
    #[serde(default)]
    folder: String,
    uid: u32,
}

#[derive(Deserialize, JsonSchema)]
struct CreateIn {
    /// id from list_mailboxes
    mailbox_id: String,
    #[serde(default)]
    to: Vec<String>,
    #[serde(default)]
    cc: Vec<String>,
    #[serde(default)]
    bcc: Vec<String>,
    #[serde(default)]
    subject: String,
    /// plain text; with html, the version for mail programs without HTML
    text: String,
    /// optional HTML body (inline styles, no scripts); text is required with it
    #[serde(default)]
    html: String,
    /// the message this answers
    #[serde(default)]
    reply_to: Option<ReplyIn>,
}

async fn create(mails: Service, actor: Actor, input: CreateIn) -> Result<DraftOut> {
    let id = mailbox(&input.mailbox_id)?;
    let reply = input.reply_to.map(|r| ReplyTo {
        folder: inbox_or(&r.folder),
        uid: r.uid,
    });
    let content = Content {
        to: input.to,
        cc: input.cc,
        bcc: input.bcc,
        subject: input.subject,
        text: input.text,
        html: input.html,
    };
    to_draft(&mails.create_draft(&actor, id, content, reply).await?)
}

#[derive(Deserialize, JsonSchema)]
struct UpdateIn {
    draft_id: String,
    /// version from the last answer about this draft
    version: i64,
    #[serde(default)]
    to: Vec<String>,
    #[serde(default)]
    cc: Vec<String>,
    #[serde(default)]
    bcc: Vec<String>,
    #[serde(default)]
    subject: String,
    text: String,
    /// optional HTML body; text is required with it
    #[serde(default)]
    html: String,
}

async fn update(mails: Service, actor: Actor, input: UpdateIn) -> Result<DraftOut> {
    let id = draft_id(&input.draft_id)?;
    let content = Content {
        to: input.to,
        cc: input.cc,
        bcc: input.bcc,
        subject: input.subject,
        text: input.text,
        html: input.html,
    };
    let update = mails.update_draft(&actor, id, input.version, content);
    to_draft(&update.await?)
}

#[derive(Deserialize, JsonSchema)]
struct DraftIn {
    draft_id: String,
}

async fn get(mails: Service, actor: Actor, input: DraftIn) -> Result<DraftOut> {
    let id = draft_id(&input.draft_id)?;
    to_draft(&mails.get_draft(&actor, id).await?)
}

#[derive(Deserialize, JsonSchema)]
struct ListIn {
    #[serde(default)]
    mailbox_id: String,
    /// draft, waiting, approved, sending, sent, rejected or failed
    #[serde(default)]
    state: String,
    /// 1 to 100, default 20
    #[serde(default)]
    limit: i64,
}

#[derive(Serialize, JsonSchema)]
struct Drafts {
    drafts: Vec<DraftOut>,
}

async fn list(mails: Service, actor: Actor, input: ListIn) -> Result<Drafts> {
    let mut filter = DraftFilter {
        limit: input.limit,
        ..Default::default()
    };
    if !input.mailbox_id.is_empty() {
        filter.mailbox = Some(mailbox(&input.mailbox_id)?);
    }
    if !input.state.is_empty() {
        // No draft is in a state that does not exist.
        let Some(state) = DraftState::parse(&input.state.to_lowercase()) else {
            return Ok(Drafts { drafts: vec![] });
        };
        filter.states = vec![state];
    }
    let (list, _) = mails.list_drafts(&actor, filter).await?;
    let drafts = list.iter().map(to_draft).collect::<Result<_>>()?;
    Ok(Drafts { drafts })
}

#[derive(Deserialize, JsonSchema)]
struct VersionIn {
    draft_id: String,
    /// version from the last answer about this draft
    version: i64,
}

#[derive(Serialize, JsonSchema)]
struct Deleted {
    deleted: bool,
}

async fn delete(mails: Service, actor: Actor, input: VersionIn) -> Result<Deleted> {
    let id = draft_id(&input.draft_id)?;
    mails.delete_draft(&actor, id, input.version).await?;
    Ok(Deleted { deleted: true })
}

async fn send(mails: Service, actor: Actor, input: VersionIn) -> Result<DraftOut> {
    let id = draft_id(&input.draft_id)?;
    to_draft(&mails.send_draft(&actor, id, input.version).await?)
}
