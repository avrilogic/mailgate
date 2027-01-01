//! Lets agents report trouble with mailgate to its operator.

use mailgate_core::kernel::{Actor, Result};
use mailgate_core::report::{Kind, Report, Service};
use rmcp::schemars::{self, JsonSchema};
use serde::{Deserialize, Serialize};

use crate::mcpx::{Tool, adds, tool};

/// Is said to agents when the tool is there.
pub const INSTRUCTION: &str = "If a tool fails, answers something you did not expect, or something is missing that would help, tell the operator with report_issue.";

#[derive(Deserialize, JsonSchema)]
struct ReportIn {
    #[schemars(
        description = "bug: a tool failed or answered wrong; idea: something missing that would help; note: anything else, e.g. an unclear description"
    )]
    kind: String,
    #[schemars(description = "one line, at most 200 characters")]
    title: String,
    #[schemars(
        description = "what happened and what you expected, at most 20000 characters; no mail content"
    )]
    text: String,
    #[serde(default)]
    #[schemars(description = "the tool it is about, e.g. search_messages")]
    tool: String,
    #[serde(default)]
    #[schemars(
        description = "an id of your choice, at most 64 characters; the same id again sends nothing twice"
    )]
    request_id: String,
}

#[derive(Serialize, JsonSchema)]
struct ReportOut {
    number: i32,
    message: String,
}

/// The tool, if the operator takes reports.
pub fn tools(service: &Service) -> Option<Tool> {
    service.from_agents().then(|| {
        tool(
            service,
            "report_issue",
            "Tell the people who run this mailgate that a tool failed or answered something odd, or what would help. \
             It becomes a ticket; the answer names its number, and the user sees it under My reports. \
             Describe what you called, what happened and what you expected. \
             Never include content of messages, names, addresses, passwords or tokens.",
            report,
        )
        .hints(adds().idempotent(true).open_world(true))
    })
}

async fn report(service: Service, actor: Actor, r: ReportIn) -> Result<ReportOut> {
    let report = Report {
        kind: Kind::named(&r.kind.trim().to_lowercase()),
        title: r.title,
        text: r.text,
        tool: r.tool,
        ..Report::default()
    };
    let sent = service.submit_from_agent(&actor, report, &r.request_id);
    let number = sent.await?;
    Ok(ReportOut {
        number,
        message: format!(
            "Reported as #{number}. The user finds it, and any answer, under My reports in mailgate."
        ),
    })
}
