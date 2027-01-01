//! Serves AuditService.

use buffa::EnumValue;
use connectrpc::{RequestContext, Response, ServiceRequest, ServiceResult};
use mailgate_api::v1 as pb;
use mailgate_core::audit::{Entry, Filter, Outcome, Service};
use mailgate_core::kernel::{Kind, Result, Uuid, refusal};

use crate::rpcx::{actor, optional_id, text, time, to_connect};

#[derive(Clone)]
pub struct Handler(pub Service);

fn filter(r: &pb::ListAuditRequest) -> Result<Filter> {
    let bad_token = |_| {
        refusal(
            Kind::Invalid,
            "the page token is not valid; start with the first page",
        )
    };
    Ok(Filter {
        connection: optional_id(&r.connection_id)?,
        mailbox: optional_id(&r.mailbox_id)?,
        before: match r.page_token.as_str() {
            "" => None,
            token => Some(Uuid::parse_str(token).map_err(bad_token)?),
        },
        limit: r.page_size,
    })
}

fn to_outcome(o: Outcome) -> EnumValue<pb::AuditOutcome> {
    match o {
        Outcome::Ok => pb::AuditOutcome::AUDIT_OUTCOME_OK,
        Outcome::Refused => pb::AuditOutcome::AUDIT_OUTCOME_REFUSED,
        Outcome::Failed => pb::AuditOutcome::AUDIT_OUTCOME_ERROR,
    }
    .into()
}

fn to_proto(e: Entry) -> pb::AuditEntry {
    pb::AuditEntry {
        id: e.id.to_string(),
        at: time(e.at).into(),
        connection_id: text(e.connection),
        action: e.action,
        mailbox_id: text(e.mailbox),
        object: e.object,
        outcome: to_outcome(e.outcome),
        detail: e.detail,
        ..Default::default()
    }
}

impl pb::AuditService for Handler {
    async fn list_audit(
        &self,
        ctx: RequestContext,
        r: ServiceRequest<'_, pb::ListAuditRequest>,
    ) -> ServiceResult<pb::ListAuditResponse> {
        let f = filter(&r.to_owned_message()).map_err(to_connect)?;
        let page = self.0.list(&actor(&ctx)?, f).await;
        let (rows, next) = page.map_err(to_connect)?;
        Response::ok(pb::ListAuditResponse {
            entries: rows.into_iter().map(to_proto).collect(),
            next_page_token: text(next),
            ..Default::default()
        })
    }
}
