use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use mailgate_core::kernel::{Actor, Error, Record, Result, Time, Uuid, async_trait};
use mailgate_core::mail::*;
use rmcp::model::ContentBlock;
use serde_json::{Value, json};
use tower::ServiceExt;

use super::attachments::{content, from_base64};
use super::{date, day, tools};
use crate::mcpx::{Caller, Toolbox};

/// Stands for everything outside; nothing here gets that far.
struct Nobody;

macro_rules! nobody {
    ($($port:ident { $($name:ident($($arg:ty),*) $(-> $out:ty)?;)* })*) => {
        $(#[async_trait]
        impl $port for Nobody {
            $(async fn $name(&self, $(_: $arg),*) $(-> $out)? { unimplemented!() })*
        })*
    };
}

nobody! {
    Store {
        insert_mailbox(&Mailbox) -> Result<()>;
        get_mailbox(&Actor, Uuid) -> Result<Mailbox>;
        save_mailbox(&Actor, &Mailbox) -> Result<Mailbox>;
        delete_mailbox(&Actor, &Mailbox) -> Result<()>;
        list_mailboxes(&Actor) -> Result<Vec<Mailbox>>;
    }
    Drafts {
        insert_draft(&Draft) -> Result<()>;
        get_draft(&Actor, Uuid) -> Result<Draft>;
        save_draft(&Actor, &Draft) -> Result<Draft>;
        delete_draft(&Actor, &Draft) -> Result<()>;
        save_draft_files(&Actor, &Draft, &[AttachmentFile], &[Uuid]) -> Result<Draft>;
        draft_files(&Actor, Uuid) -> Result<Vec<(Uuid, Vec<u8>)>>;
        sent_without_approval(&Actor, Uuid, Time) -> Result<i64>;
        list_drafts(&Actor, &DraftFilter) -> Result<Vec<Draft>>;
    }
    Uploads {
        insert_upload(&Upload, i64, Time) -> Result<()>;
        upload_by_token(&[u8]) -> Result<Upload>;
        get_upload(&Actor, Uuid) -> Result<Upload>;
        save_upload(&mut Upload) -> Result<()>;
        reserve_upload(&mut Upload, i64, Time) -> Result<()>;
        add_chunk(&Upload, i32, &[u8]) -> Result<()>;
        save_draft_upload(&Actor, &Draft, &AttachmentInfo, &mut Upload) -> Result<Draft>;
        delete_expired_uploads(Time, Time) -> Result<u64>;
    }
    SharedFiles {
        save_draft_shared(&Actor, &Draft, &SharedFile, &mut Upload) -> Result<Draft>;
        shared_by_token(&str) -> Result<SharedFile>;
        shared_of(&Actor, &[Uuid]) -> Result<Vec<SharedFile>>;
        save_shared(&SharedFile) -> Result<()>;
        used_space(Time) -> Result<i64>;
        needed_files(&[Uuid], Time) -> Result<Vec<Uuid>>;
    }
    Imap {
        check(&Login) -> Result<Folders>;
        folders(&Login) -> Result<Vec<Folder>>;
        search(&Login, &Query) -> Result<Vec<Summary>>;
        message(&Login, &str, u32, usize) -> Result<Message>;
        attachment(&Login, &str, u32, &str, i64) -> Result<AttachmentFile>;
        move_to(&Login, &str, u32, &str) -> Result<()>;
        mark(&Login, &str, u32, &[String], &[String]) -> Result<()>;
        append(&Login, &str, &[u8], bool) -> Result<DraftCopy>;
        remove(&Login, &str, DraftCopy) -> Result<()>;
    }
    Smtp {
        check(&Login) -> Result<()>;
        max_message(&Login) -> Result<i64>;
        send(&Login, &str, &[String], &[u8]) -> Result<()>;
    }
    Discovery { suggest(&str) -> Result<Suggestion>; }
    Operator { limits() -> Result<Limits>; }
    Record { record(&Actor, &str, Option<Uuid>, &str, Option<&Error>); }
}

impl Tokens for Nobody {
    fn new_token(&self) -> String {
        unimplemented!()
    }
    fn hash_token(&self, _: &str) -> Vec<u8> {
        unimplemented!()
    }
}

impl Vault for Nobody {
    fn seal(&self, _: Uuid, _: &str) -> Result<Vec<u8>> {
        unimplemented!()
    }
    fn open(&self, _: Uuid, _: &[u8]) -> Result<String> {
        unimplemented!()
    }
}

fn service() -> Service {
    Service {
        store: Arc::new(Nobody),
        drafts: Arc::new(Nobody),
        uploads: Arc::new(Nobody),
        shared: Arc::new(Nobody),
        tokens: Arc::new(Nobody),
        vault: Arc::new(Nobody),
        imap: Arc::new(Nobody),
        smtp: Arc::new(Nobody),
        discovery: Arc::new(Nobody),
        audit: Arc::new(Nobody),
        operator: Arc::new(Nobody),
        files: None,
        files_url: String::new(),
        notifier: None,
        changes: None,
        now: Time::now_utc,
        new_id: Uuid::now_v7,
        spawn: |_| unimplemented!(),
        warn: |_| unimplemented!(),
    }
}

fn served(limits: Limits, instructions: &str) -> Router {
    let mails = service();
    let build = move |limits: &Limits| tools(&mails, "https://mail.example.test/upload", limits);
    let read = move || std::future::ready(Ok(limits));
    let toolbox = Toolbox::new(read, "dev", instructions, build);
    Router::new().route("/mcp", toolbox.route())
}

async fn ask(app: &Router, method: &str, params: Value) -> Value {
    let message = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
    let caller = Caller {
        actor: Actor::default(),
        still: Arc::new(|| Box::pin(std::future::ready(Ok(())))),
    };
    let request = Request::post("/mcp")
        .header("host", "mail.example.org")
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream")
        .extension(caller)
        .body(Body::from(message.to_string()))
        .unwrap();
    let answer = app.clone().oneshot(request).await.unwrap();
    let body = answer.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice::<Value>(&body).unwrap()["result"].take()
}

/// The order of these lists says nothing.
fn sorted(mut value: Value) -> Value {
    match &mut value {
        Value::Object(map) => {
            for (name, value) in map {
                *value = sorted(value.take());
                if let (Value::Array(list), "required" | "type") = (value, name.as_str()) {
                    list.sort_by_key(Value::to_string);
                }
            }
        }
        Value::Array(list) => list.iter_mut().for_each(|v| *v = sorted(v.take())),
        _ => {}
    }
    value
}

/// A connected agent keeps what it was told, so a change here has to be meant.
/// The snapshot is the one of webui/tests/api/tools.test.ts, which asks the
/// whole program.
#[tokio::test]
async fn agents_are_told_what_the_snapshot_says() {
    let file = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../webui/tests/api/tools.snap.json"
    );
    let mut snapshot: Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
    let mut limits = Limits {
        file: 15 << 20,
        ..Default::default()
    };
    let app = served(
        limits,
        snapshot["initialize"]["instructions"].as_str().unwrap(),
    );
    let hello = json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "1"}});
    let mut told = ask(&app, "initialize", hello).await;
    let server = told.as_object_mut().unwrap().remove("serverInfo");
    assert_eq!(server, Some(json!({"name": "mailgate", "version": "dev"})));
    assert_eq!(told, snapshot["initialize"]);

    // report_issue is the tool of another module.
    let mut want = snapshot["tools"].take();
    want.as_array_mut()
        .unwrap()
        .retain(|t| t["name"] != "report_issue");
    let told = sorted(ask(&app, "tools/list", json!({})).await);
    same(&told["tools"], &want);

    limits.link = 2 << 30;
    let told = sorted(ask(&served(limits, ""), "tools/list", json!({})).await);
    let mut told = told["tools"].as_array().unwrap().clone();
    let want = &snapshot["toolsWithLinks"];
    told.retain(|t| {
        want.as_array()
            .unwrap()
            .iter()
            .any(|w| w["name"] == t["name"])
    });
    same(&Value::from(told), want);
}

fn same(told: &Value, want: &Value) {
    let names = |tools: &Value| -> Vec<Value> {
        tools
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].clone())
            .collect()
    };
    assert_eq!(names(told), names(want));
    for (told, want) in told
        .as_array()
        .unwrap()
        .iter()
        .zip(want.as_array().unwrap())
    {
        assert_eq!(told, want, "{}", told["name"]);
    }
}

#[tokio::test]
async fn what_is_wrong_is_said_before_anything_happens() {
    let app = served(Limits::default(), "");
    let some = Uuid::nil().to_string();
    for (name, arguments, words) in [
        (
            "list_folders",
            json!({"mailbox_id": "x"}),
            "there is no mailbox \"x\"; list_mailboxes shows the ids",
        ),
        (
            "get_draft",
            json!({"draft_id": "x"}),
            "there is no draft \"x\"; list_drafts shows the ids",
        ),
        (
            "search_messages",
            json!({"mailbox_id": some, "since": "1.2.2026"}),
            "since must be a date like 2026-12-15",
        ),
        (
            "add_attachment",
            json!({"draft_id": some, "version": 1}),
            "give either upload_id (from create_upload) or data; exactly one of the two",
        ),
        (
            "add_attachment",
            json!({"draft_id": some, "version": 1, "data": "QQ==", "upload_id": some}),
            "give either upload_id (from create_upload) or data; exactly one of the two",
        ),
        (
            "add_attachment",
            json!({"draft_id": some, "version": 1, "data": "?"}),
            "data must be base64",
        ),
        (
            "add_attachment",
            json!({"draft_id": some, "version": 1, "upload_id": "x"}),
            "there is no upload \"x\"; create_upload makes one",
        ),
    ] {
        let result = ask(
            &app,
            "tools/call",
            json!({"name": name, "arguments": arguments}),
        )
        .await;
        assert_eq!(
            result,
            json!({"isError": true, "content": [{"type": "text", "text": words}]})
        );
    }
    let result = ask(
        &app,
        "tools/call",
        json!({"name": "list_drafts", "arguments": {"state": "lost"}}),
    )
    .await;
    assert_eq!(result["structuredContent"], json!({"drafts": []}));
}

#[test]
fn days_and_moments() {
    let moment = time::macros::datetime!(2026-12-15 10:20:30.5 UTC);
    assert_eq!(date(Some(moment)).unwrap(), "2026-12-15T10:20:30Z");
    assert_eq!(date(None).unwrap(), "0001-01-01T00:00:00Z");
    let midnight = time::macros::datetime!(2026-12-15 0:00 UTC);
    assert_eq!(day(" 2026-12-15 ", "since").unwrap(), Some(midnight));
    assert_eq!(day(" ", "since").unwrap(), None);
    for wrong in [
        "2026-13-01",
        "20261215",
        "2026-W51-2",
        "2026-12-15T10:00:00Z",
        "26-12-15",
    ] {
        assert!(day(wrong, "since").is_err(), "{wrong}");
    }
}

#[test]
fn base64_as_agents_write_it() {
    for s in ["aGFsbG8=", "aGFsbG8", "aGFs\r\nbG8=", " aGFsbG8=\n"] {
        assert_eq!(from_base64(s.into()).unwrap(), b"hallo", "{s:?}");
    }
    assert!(from_base64("aGF*".into()).is_err());
}

#[test]
fn files_come_as_what_they_are() {
    let file = |kind, data: &[u8]| {
        serde_json::to_value(content(kind, data.to_vec(), "mailgate://x".into())).unwrap()
    };
    let image = json!({"type": "image", "data": "iVA=", "mimeType": "image/png"});
    assert_eq!(file("image/png", &[0x89, 0x50]), image);
    for kind in ["text/csv", "application/json", "image/svg+xml"] {
        assert_eq!(
            file(kind, b"a,b"),
            serde_json::to_value(ContentBlock::text("a,b")).unwrap()
        );
    }
    for (kind, data, blob) in [
        ("application/pdf", &b"%PDF"[..], "JVBERg=="),
        ("text/plain", &[0xff], "/w=="),
    ] {
        let resource = json!({"uri": "mailgate://x", "mimeType": kind, "blob": blob});
        assert_eq!(
            file(kind, data),
            json!({"type": "resource", "resource": resource})
        );
    }
}
