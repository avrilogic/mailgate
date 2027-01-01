//! Hands reports to the author of mailgate: their postgate, called without an
//! account (postgate.v1.OutpostService).

use mailgate_core::kernel::{Kind, Result, Time, async_trait, refusal};
use mailgate_core::report::{Meta, Reply, Report, Status, Ticket, Told, Update, Upstream};
use serde::Deserialize;
use serde_json::json;

use super::wire::{Calls, answer, kind_name, moment, status, ticket};

/// mailgate's name there.
const APP: &str = "mailgate";

pub struct Outpost {
    calls: Calls,
    app_key: String,
    installation: String,
}

impl Outpost {
    pub fn new(url: &str, app_key: &str, installation: &str) -> Result<Outpost> {
        Ok(Outpost {
            calls: Calls::new(url, "OutpostService")?,
            app_key: app_key.to_owned(),
            installation: installation.to_owned(),
        })
    }
}

#[async_trait]
impl Upstream for Outpost {
    async fn submit(&self, r: &Report, m: &Meta, told: &Told) -> Result<Ticket> {
        let call = self.calls.call(
            "SubmitReport",
            json!({
                "app": APP,
                "appKey": self.app_key,
                "installationId": self.installation,
                "requestId": m.request_id,
                "kind": kind_name(r.kind),
                "title": r.title,
                "text": r.text,
                "appVersion": m.app_version,
                "page": r.page,
                "info": told,
            }),
        );
        let away = |_| {
            refusal(
                Kind::Precondition,
                "the author's report inbox cannot be reached; try again later",
            )
        };
        let res = call.send().await.map_err(away)?;
        ticket(res, |code, message| match code {
            "resource_exhausted" => Some(refusal(
                Kind::Exhausted,
                format!(
                    "the author takes no more reports from this installation for now: {message}"
                ),
            )),
            "failed_precondition" | "permission_denied" | "unauthenticated" => Some(refusal(
                Kind::Precondition,
                "the author takes no reports from this installation right now",
            )),
            _ => None,
        })
        .await
    }

    async fn states(&self, tickets: &[String]) -> Result<Vec<Update>> {
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct States {
            reports: Vec<State>,
        }
        #[derive(Default, Deserialize)]
        #[serde(default, rename_all = "camelCase")]
        struct State {
            ticket_id: String,
            #[serde(deserialize_with = "status")]
            status: Option<Status>,
            issue_url: String,
            replies: Vec<Said>,
        }
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct Said {
            text: String,
            #[serde(deserialize_with = "moment")]
            at: Option<Time>,
        }
        let call = self.calls.call(
            "GetReports",
            json!({
                "app": APP,
                "appKey": self.app_key,
                "installationId": self.installation,
                "ticketIds": tickets,
            }),
        );
        let states: States = answer(call).await?;
        let reply = |s: Said| Reply {
            text: s.text,
            author: "author".into(),
            at: s.at,
        };
        let update = |s: State| Update {
            ticket_id: s.ticket_id,
            status: s.status,
            issue_url: s.issue_url,
            replies: s.replies.into_iter().map(reply).collect(),
        };
        Ok(states.reports.into_iter().map(update).collect())
    }
}

#[cfg(test)]
mod tests {
    use mailgate_core::report;
    use time::macros::datetime;

    use super::*;
    use crate::report::postgate::tests::{report, server};

    #[tokio::test]
    async fn the_author_hears_of_it() {
        let (url, got) = server(|body| match body["title"].as_str() {
            Some("off") => (
                400,
                json!({"code": "failed_precondition", "message": "not now"}),
            ),
            Some("many") => (
                429,
                json!({"code": "resource_exhausted", "message": "20 a day"}),
            ),
            Some(_) => (200, json!({"ticketId": "t", "number": 7})),
            None => (
                200,
                json!({"reports": [{"ticketId": "t", "status": "STATUS_OPEN",
                "replies": [{"text": "Thanks", "at": "2026-12-15T12:00:00Z"}]}]}),
            ),
        })
        .await;
        let o = Outpost::new(&url, "pgo_test", "inst-1").unwrap();
        let meta = Meta {
            request_id: "r1".into(),
            app_version: "1.2".into(),
            ..Meta::default()
        };
        let submit = async |title: &str| {
            let told = Told::from([("version", "1.2".into())]);
            o.submit(&report(report::Kind::Bug, title), &meta, &told)
                .await
        };
        assert_eq!(submit("Export fails").await.unwrap().number, 7);
        let want = json!({
            "app": "mailgate", "appKey": "pgo_test", "installationId": "inst-1", "requestId": "r1",
            "kind": "KIND_BUG", "title": "Export fails", "text": "please", "appVersion": "1.2",
            "info": {"version": "1.2"},
        });
        let path = "/postgate.v1.OutpostService/SubmitReport".to_owned();
        assert_eq!(*got.lock().unwrap(), (path, String::new(), want));
        assert!(submit("off").await.unwrap_err().is(Kind::Precondition));
        let many = submit("many").await.unwrap_err();
        assert!(many.is(Kind::Exhausted) && many.to_string().ends_with("for now: 20 a day"));

        let states = o.states(&["t".into(), "u".into()]).await.unwrap();
        let reply = Reply {
            text: "Thanks".into(),
            author: "author".into(),
            at: Some(datetime!(2026-12-15 12:00 UTC)),
        };
        let want = Update {
            ticket_id: "t".into(),
            status: Some(Status::Open),
            issue_url: String::new(),
            replies: vec![reply],
        };
        assert_eq!(states, [want]);
        let (path, _, body) = got.lock().unwrap().clone();
        assert_eq!(path, "/postgate.v1.OutpostService/GetReports");
        assert_eq!(body["ticketIds"], json!(["t", "u"]));
    }
}
