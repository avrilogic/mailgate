//! Sends "something is wrong / I have an idea" from people in the web app, and
//! from agents, to the operator's postgate. It is optional: without postgate
//! the web app shows no report button.

mod agent;
mod ports;
mod service;
mod upstream;

pub use ports::*;
pub use service::{Recent, Replied, Service};
pub use upstream::*;

use crate::kernel::{self, Result, Time, Uuid, refusal};

const MAX_TITLE: usize = 200;
const MAX_TEXT: usize = 20_000;
/// In bytes, as with the browser: both come from the web app and are cut.
const MAX_PAGE: usize = 1000;
const MAX_BROWSER: usize = 500;
const MAX_CONTACT: usize = 200;

/// An enum whose values have names, in the database or for agents.
macro_rules! named {
    ($(#[$doc:meta])* $type:ident { $($(#[$of:meta])* $value:ident = $name:literal,)+ }) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum $type {
            $($(#[$of])* $value,)+
        }

        impl $type {
            pub fn name(self) -> &'static str {
                match self {
                    $($type::$value => $name,)+
                }
            }

            pub fn named(name: &str) -> Option<$type> {
                match name {
                    $($name => Some($type::$value),)+
                    _ => None,
                }
            }
        }
    };
}
use named;

named! {
    /// What a report is, as postgate knows them.
    Kind {
        Bug = "bug",
        Idea = "idea",
        Question = "question",
        /// An agent's: anything else, e.g. an unclear description.
        Note = "note",
    }
}

named! {
    /// Where a ticket in postgate stands.
    Status {
        New = "new",
        Open = "open",
        Done = "done",
        Declined = "declined",
        Deleted = "deleted",
    }
}

/// What a person or an agent writes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// None if the caller named no kind there is; the report is refused then.
    pub kind: Option<Kind>,
    pub title: String,
    pub text: String,
    pub page: String,
    pub contact: String,
    /// The MCP tool an agent's report is about.
    pub tool: String,
}

fn invalid(msg: impl Into<String>) -> kernel::Error {
    refusal(kernel::Kind::Invalid, msg)
}

impl Report {
    /// Tidies it and checks what every report has to keep to.
    fn clean(mut self) -> Result<Report> {
        if self.kind.is_none() {
            return Err(invalid("choose bug, idea or question"));
        }
        let words: Vec<&str> = self.title.split_whitespace().collect();
        self.title = words.join(" ");
        self.text = self.text.trim().to_owned();
        self.contact = self.contact.trim().to_owned();
        for (what, text, most) in [
            ("title", &self.title, MAX_TITLE),
            ("text", &self.text, MAX_TEXT),
        ] {
            if text.is_empty() || text.chars().count() > most {
                let msg = format!("the {what} must have 1 to {most} characters");
                return Err(invalid(msg));
            }
        }
        if self.contact.chars().count() > MAX_CONTACT {
            return Err(invalid(format!(
                "the contact may have at most {MAX_CONTACT} characters"
            )));
        }
        self.page.truncate(self.page.floor_char_boundary(MAX_PAGE));
        Ok(self)
    }
}

/// What mailgate adds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Meta {
    /// The same id again sends nothing twice.
    pub request_id: String,
    /// None: the author does not learn who it is.
    pub reporter: Option<Uuid>,
    pub app_version: String,
    pub browser: String,
    /// An agent wrote it, not the person.
    pub agent: bool,
}

/// What postgate answered.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ticket {
    pub id: String,
    pub number: i32,
}

/// An answer from the people behind postgate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    pub text: String,
    pub author: String,
    /// None if postgate did not say when.
    pub at: Option<Time>,
}

/// News of a ticket.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Update {
    pub ticket_id: String,
    /// None: unchanged.
    pub status: Option<Status>,
    /// Empty: unchanged.
    pub issue_url: String,
    /// Those known already may be among them.
    pub replies: Vec<Reply>,
}

/// A report a person sent, as they see it under My reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sent {
    pub id: Uuid,
    pub account_id: Uuid,
    pub target: Target,
    pub ticket_id: String,
    pub number: i32,
    pub title: String,
    pub status: Status,
    pub issue_url: String,
    pub replies: Vec<Reply>,
    pub created_at: Time,
    pub updated_at: Time,
}
