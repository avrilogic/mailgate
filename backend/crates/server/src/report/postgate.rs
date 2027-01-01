//! Hands reports to a postgate server and reads what becomes of them
//! (postgate.v1.ReportService, Connect with JSON). Only the calls mailgate
//! needs, so it builds without the contract of postgate.

use mailgate_core::kernel::{self, Result, Time, async_trait, refusal};
use mailgate_core::report::{Inbox, Meta, Reply, Report, Status, Ticket, Update};
use serde::Deserialize;
use serde_json::json;

use super::wire::{Calls, answer, kind_name, moment, status, ticket};

/// The operator's postgate.
pub struct Postgate {
    calls: Calls,
    key: String,
}

impl Postgate {
    /// `key` is the API key of the tool there (pgk_…).
    pub fn new(url: &str, key: &str) -> Result<Postgate> {
        Ok(Postgate {
            calls: Calls::new(url, "ReportService")?,
            key: key.to_owned(),
        })
    }
}

#[async_trait]
impl Inbox for Postgate {
    async fn submit(&self, r: &Report, m: &Meta) -> Result<Ticket> {
        let (source, client) = match m.agent {
            true => ("SOURCE_AGENT", "mailgate/mcp"),
            false => ("SOURCE_PERSON", "mailgate/web"),
        };
        let about = match r.tool.as_str() {
            "" => json!([]),
            tool => json!([{"name": "tool", "value": tool}]),
        };
        let call = self.calls.call(
            "SubmitReport",
            json!({
                "requestId": m.request_id,
                "kind": kind_name(r.kind),
                "source": source,
                "title": r.title,
                "text": r.text,
                "reporter": {"ref": m.reporter.unwrap_or_default(), "name": r.contact},
                "client": client,
                "appVersion": m.app_version,
                "page": r.page,
                "browser": m.browser,
                "context": about,
            }),
        );
        let away = |_| {
            refusal(
                kernel::Kind::Precondition,
                "the report inbox cannot be reached; try again later",
            )
        };
        let res = call.bearer_auth(&self.key).send().await.map_err(away)?;
        ticket(res, |code, _| {
            (code == "resource_exhausted").then(|| {
                refusal(
                    kernel::Kind::Exhausted,
                    "the report inbox takes no more reports today",
                )
            })
        })
        .await
    }

    async fn updates(&self, after: i64) -> Result<(Vec<Update>, i64)> {
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct Feed {
            updates: Vec<Entry>,
            cursor: String,
        }
        #[derive(Default, Deserialize)]
        #[serde(default, rename_all = "camelCase")]
        struct Entry {
            kind: String,
            ticket_id: String,
            text: String,
            #[serde(deserialize_with = "status")]
            status: Option<Status>,
            issue_url: String,
            author: String,
            #[serde(deserialize_with = "moment")]
            created_at: Option<Time>,
        }
        // Connect writes numbers of 64 bits as text.
        let body = json!({"after": after.to_string(), "limit": 200});
        let call = self.calls.call("PullUpdates", body);
        let feed: Feed = answer(call.bearer_auth(&self.key)).await?;
        let next = match feed.cursor.as_str() {
            "" => after,
            cursor => cursor.parse()?,
        };
        let update = |e: Entry| {
            let reply = (e.kind == "UPDATE_KIND_REPLY").then_some(Reply {
                text: e.text,
                author: e.author,
                at: e.created_at,
            });
            Update {
                ticket_id: e.ticket_id,
                status: match e.kind.as_str() {
                    "UPDATE_KIND_DELETED" => Some(Status::Deleted),
                    _ => e.status,
                },
                issue_url: e.issue_url,
                replies: reply.into_iter().collect(),
            }
        };
        Ok((feed.updates.into_iter().map(update).collect(), next))
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::sync::{Arc, Mutex};

    use axum::Router;
    use axum::body::Bytes;
    use axum::http::{HeaderMap, StatusCode, Uri};
    use mailgate_core::kernel::Uuid;
    use mailgate_core::report::Kind;
    use serde_json::Value;
    use time::macros::datetime;

    use super::*;

    /// What a server got last: the path, the key, and the body.
    pub type Got = Arc<Mutex<(String, String, Value)>>;

    /// A postgate that answers as it is told for a body.
    pub async fn server(answer: fn(&Value) -> (u16, Value)) -> (String, Got) {
        let got = Got::default();
        let hears = got.clone();
        let app = Router::new().fallback(async move |at: Uri, head: HeaderMap, body: Bytes| {
            let body: Value = serde_json::from_slice(&body).unwrap();
            let key = head.get("authorization").map(|v| v.to_str().unwrap());
            let (status, said) = answer(&body);
            let key = key.unwrap_or_default().to_owned();
            *hears.lock().unwrap() = (at.path().to_owned(), key, body);
            (StatusCode::from_u16(status).unwrap(), said.to_string())
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        tokio::spawn(async { axum::serve(listener, app).await });
        (url, got)
    }

    pub fn report(kind: Kind, title: &str) -> Report {
        Report {
            kind: Some(kind),
            title: title.into(),
            text: "please".into(),
            ..Report::default()
        }
    }

    #[tokio::test]
    async fn submits() {
        let (url, got) = server(|body| match body["title"].as_str().unwrap() {
            "limit" => (
                429,
                json!({"code": "resource_exhausted", "message": "daily limit"}),
            ),
            "wrong" => (
                400,
                json!({"code": "invalid_argument", "message": "no such page"}),
            ),
            "broken" => (502, json!("bad gateway")),
            _ => (200, json!({"ticketId": "t1", "number": 42})),
        })
        .await;
        let c = Postgate::new(&url, "pgk_test").unwrap();
        let who = Uuid::now_v7();
        let meta = Meta {
            request_id: "r1".into(),
            reporter: Some(who),
            app_version: "1.0".into(),
            ..Meta::default()
        };
        let idea = Report {
            contact: "Anna".into(),
            ..report(Kind::Idea, "Dark mode")
        };
        let t = c.submit(&idea, &meta).await.unwrap();
        assert_eq!((t.id.as_str(), t.number), ("t1", 42));
        let (path, key, body) = got.lock().unwrap().clone();
        assert_eq!(path, "/postgate.v1.ReportService/SubmitReport");
        assert_eq!(key, "Bearer pgk_test");
        let want = json!({
            "requestId": "r1", "kind": "KIND_IDEA", "source": "SOURCE_PERSON", "title": "Dark mode",
            "text": "please", "reporter": {"ref": who, "name": "Anna"}, "client": "mailgate/web",
            "appVersion": "1.0",
        });
        assert_eq!(body, want);

        let note = Report {
            tool: "get_draft".into(),
            ..report(Kind::Note, "Docs")
        };
        let agent = Meta {
            agent: true,
            ..meta.clone()
        };
        c.submit(&note, &agent).await.unwrap();
        let body = got.lock().unwrap().2.clone();
        assert_eq!(
            (&body["kind"], &body["source"]),
            (&json!("KIND_NOTE"), &json!("SOURCE_AGENT"))
        );
        assert_eq!(body["client"], "mailgate/mcp");
        assert_eq!(
            body["context"],
            json!([{"name": "tool", "value": "get_draft"}])
        );

        for (title, kind, words) in [
            (
                "limit",
                Some(kernel::Kind::Exhausted),
                "the report inbox takes no more reports today",
            ),
            ("wrong", Some(kernel::Kind::Invalid), "no such page"),
            ("broken", None, "postgate answered 502 "),
        ] {
            let e = c
                .submit(&report(Kind::Bug, title), &meta)
                .await
                .unwrap_err();
            assert_eq!((e.kind(), &*e.to_string()), (kind, words));
        }
        let nobody = Postgate::new("http://127.0.0.1:1", "x").unwrap();
        let e = nobody.submit(&idea, &meta).await.unwrap_err();
        assert!(e.is(kernel::Kind::Precondition));
    }

    #[tokio::test]
    async fn reads_what_became_of_them() {
        let (url, got) = server(|body| match body["after"].as_str().unwrap() {
            "0" => (
                200,
                json!({"cursor": "12", "updates": [
                    {"seq": "10", "kind": "UPDATE_KIND_REPLY", "ticketId": "t1", "text": "Fixed",
                     "author": "Support", "createdAt": "2026-12-15T12:00:00.123456789Z"},
                    {"seq": "11", "kind": "UPDATE_KIND_STATUS", "ticketId": "t1",
                     "status": "STATUS_DONE", "issueUrl": "https://git.example.org/1"},
                    {"seq": "12", "kind": "UPDATE_KIND_DELETED", "ticketId": "t2"},
                ]}),
            ),
            "12" => (200, json!({})),
            _ => (500, json!({})),
        })
        .await;
        let c = Postgate::new(&url, "pgk_test").unwrap();
        let news = |ticket: &str, status| Update {
            ticket_id: ticket.into(),
            status,
            ..Update::default()
        };
        let reply = Reply {
            text: "Fixed".into(),
            author: "Support".into(),
            at: Some(datetime!(2026-12-15 12:00:00.123456789 UTC)),
        };
        let want = [
            Update {
                replies: vec![reply],
                ..news("t1", None)
            },
            Update {
                issue_url: "https://git.example.org/1".into(),
                ..news("t1", Some(Status::Done))
            },
            news("t2", Some(Status::Deleted)),
        ];
        assert_eq!(c.updates(0).await.unwrap(), (want.into(), 12));
        assert_eq!(c.updates(12).await.unwrap(), (Vec::new(), 12));
        let asked = got.lock().unwrap().clone();
        assert_eq!(asked.0, "/postgate.v1.ReportService/PullUpdates");
        assert_eq!(asked.2, json!({"after": "12", "limit": 200}));
        assert!(c.updates(13).await.is_err());
    }
}
