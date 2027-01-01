//! Serves ReportService.

use buffa::EnumValue;
use connectrpc::{RequestContext, Response, ServiceRequest, ServiceResult};
use mailgate_api::v1 as pb;
use mailgate_core::report::{Kind, Report, Sent, Service, Target};

use crate::rpcx::{actor, time, to_connect};

#[derive(Clone)]
pub struct Handler {
    pub service: Service,
}

fn to_target(t: Target) -> EnumValue<pb::ReportTarget> {
    match t {
        Target::Operator => pb::ReportTarget::REPORT_TARGET_OPERATOR,
        Target::Author => pb::ReportTarget::REPORT_TARGET_AUTHOR,
    }
    .into()
}

fn to_report(s: Sent) -> pb::SentReport {
    let reply = |r: mailgate_core::report::Reply| pb::ReportReply {
        text: r.text,
        author: r.author,
        at: r.at.map(time).into(),
        ..Default::default()
    };
    pb::SentReport {
        id: s.id.to_string(),
        target: to_target(s.target),
        number: s.number,
        title: s.title,
        status: s.status.name().into(),
        issue_url: s.issue_url,
        replies: s.replies.into_iter().map(reply).collect(),
        created_at: time(s.created_at).into(),
        updated_at: time(s.updated_at).into(),
        ..Default::default()
    }
}

impl pb::ReportService for Handler {
    async fn get_report_options(
        &self,
        ctx: RequestContext,
        _: ServiceRequest<'_, pb::GetReportOptionsRequest>,
    ) -> ServiceResult<pb::GetReportOptionsResponse> {
        let targets = self.service.targets(&actor(&ctx)?);
        let author_info = match targets.contains(&Target::Author) {
            true => self.service.upstream_settings.told(),
            false => Default::default(),
        };
        Response::ok(pb::GetReportOptionsResponse {
            enabled: !targets.is_empty(),
            targets: targets.into_iter().map(to_target).collect(),
            author_info: author_info.into_keys().map(Into::into).collect(),
            ..Default::default()
        })
    }

    async fn submit_report(
        &self,
        ctx: RequestContext,
        r: ServiceRequest<'_, pb::SubmitReportRequest>,
    ) -> ServiceResult<pb::SubmitReportResponse> {
        let browser = ctx.header("user-agent").map(|v| v.as_bytes());
        let browser = String::from_utf8_lossy(browser.unwrap_or_default());
        let to = match r.target.as_known() {
            Some(pb::ReportTarget::REPORT_TARGET_AUTHOR) => Target::Author,
            _ => Target::Operator,
        };
        let report = Report {
            kind: match r.kind.as_known() {
                Some(pb::ReportKind::REPORT_KIND_BUG) => Some(Kind::Bug),
                Some(pb::ReportKind::REPORT_KIND_IDEA) => Some(Kind::Idea),
                Some(pb::ReportKind::REPORT_KIND_QUESTION) => Some(Kind::Question),
                _ => None,
            },
            title: r.title.to_owned(),
            text: r.text.to_owned(),
            page: r.page.to_owned(),
            contact: r.contact.to_owned(),
            tool: String::new(),
        };
        let actor = actor(&ctx)?;
        let sent = self.service.submit(&actor, to, report, &browser).await;
        Response::ok(pb::SubmitReportResponse {
            number: sent.map_err(to_connect)?,
            ..Default::default()
        })
    }

    async fn list_my_reports(
        &self,
        ctx: RequestContext,
        _: ServiceRequest<'_, pb::ListMyReportsRequest>,
    ) -> ServiceResult<pb::ListMyReportsResponse> {
        let list = self.service.mine(&actor(&ctx)?).await.map_err(to_connect)?;
        Response::ok(pb::ListMyReportsResponse {
            reports: list.into_iter().map(to_report).collect(),
            ..Default::default()
        })
    }
}
