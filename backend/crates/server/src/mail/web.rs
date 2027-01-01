//! Moves files over plain HTTP, past MCP. An agent sends one with curl, a
//! person picks one on a small page; a one-time token from the tool
//! create_upload is the right to do so. Whoever got a mail with a link
//! downloads its file (`links`). There is no session and no cookie.

mod links;
mod ranges;

use std::mem;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::{Body, HttpBody};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{any, get};
use http_body_util::BodyExt;
use mailgate_core::kernel::{Kind, async_trait, refusal};
use mailgate_core::mail::{
    self, BrokenOff, Incoming, NotReceived, Service, Why, escape, hex, size,
};
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::linger::linger;

/// Carries the token. It never stands in an address that a server or proxy
/// would log.
const TOKEN: &str = "x-upload-token";
/// The percent-encoded name of a file a person picked.
const NAME: &str = "x-upload-name";
const UPLOAD: &str = include_str!("web/upload.html");
const STYLE: &str = include_str!("web/page.css");
/// How long a sender may send nothing. A large file takes as long as it takes.
const SILENCE: Duration = Duration::from_secs(120);

/// `/upload` and `/f/<token>`, which need nobody signed in.
pub fn router(mails: Service) -> Router {
    Router::new()
        .route("/upload", any(upload))
        .route("/f/{token}", get(links::show))
        .route("/f/{token}/download", get(links::download))
        .with_state(mails)
}

async fn upload(State(mails): State<Service>, request: Request) -> Response {
    let mut answer = match *request.method() {
        Method::PUT => put(&mails, request).await,
        Method::GET | Method::HEAD => pick(&mails).await,
        _ => {
            let words = json!({"error": "use PUT to send a file"});
            let allow = [(header::ALLOW, "GET, HEAD, PUT")];
            (allow, answer(StatusCode::METHOD_NOT_ALLOWED, &words)).into_response()
        }
    };
    let cache = HeaderValue::from_static("no-store");
    answer.headers_mut().insert(header::CACHE_CONTROL, cache);
    answer
}

/// The page where a person picks the file.
async fn pick(mails: &Service) -> Response {
    match mails.operator.limits().await {
        Ok(limits) => {
            let most = limits.largest();
            let values = [("max", most.to_string()), ("maxText", size(most))];
            page(StatusCode::OK, UPLOAD, &values)
        }
        Err(e) => {
            tracing::error!(error = %e, "reading the limits failed");
            let words = "internal error; try again later";
            (StatusCode::INTERNAL_SERVER_ERROR, words).into_response()
        }
    }
}

async fn put(mails: &Service, request: Request) -> Response {
    let (head, body) = request.into_parts();
    let size = body.size_hint().exact().map(u64::cast_signed);
    let coming = Arc::new(Mutex::new(Coming { body, begun: false }));
    let done = match incoming(&head.headers, size) {
        Some(incoming) => {
            let token = words(&head.headers, TOKEN);
            let body = Box::new(Sender(coming.clone()));
            mails.receive_upload(&token, incoming, body).await
        }
        None => Err(refusal(Kind::Invalid, "X-Upload-Name must be percent-encoded").into()),
    };
    let answer = match done {
        Ok(u) => {
            let id = u.id.to_string();
            let file = json!({"upload_id": id, "name": u.name, "size": u.size, "sha256": u.sha256});
            answer(StatusCode::CREATED, &file)
        }
        Err(e) => refused(e),
    };
    let rest = mem::take(&mut *coming.lock().await);
    // Who asks first whether to send has sent nothing yet.
    match !rest.begun && head.headers.contains_key(header::EXPECT) {
        true => answer,
        false => linger(answer, rest.body),
    }
}

/// What the headers say about a file; none if its name cannot be read.
fn incoming(headers: &HeaderMap, size: Option<i64>) -> Option<Incoming> {
    let mut incoming = Incoming {
        size,
        ..Default::default()
    };
    if let Some(name) = headers.get(NAME).filter(|name| !name.is_empty()) {
        incoming.name = decoded(name.as_bytes())?;
        incoming.content_type = words(headers, header::CONTENT_TYPE.as_str());
    }
    Some(incoming)
}

fn words(headers: &HeaderMap, name: &str) -> String {
    let value = headers.get(name).and_then(|v| v.to_str().ok());
    value.unwrap_or_default().to_owned()
}

/// Undoes percent-encoding; none if a % stands for nothing.
fn decoded(mut rest: &[u8]) -> Option<String> {
    let mut out = Vec::new();
    while let Some((&byte, after)) = rest.split_first() {
        rest = after;
        if byte != b'%' {
            out.push(byte);
            continue;
        }
        let digit = |i| char::from(*after.get(i)?).to_digit(16);
        out.push((digit(0)? * 16 + digit(1)?) as u8);
        rest = &after[2..];
    }
    Some(String::from_utf8_lossy(&out).into_owned())
}

/// The body of a request. Whoever is refused may still be sending.
#[derive(Default)]
struct Coming {
    body: Body,
    begun: bool,
}

struct Sender(Arc<Mutex<Coming>>);

#[async_trait]
impl mail::Body for Sender {
    async fn next(&mut self) -> Result<Option<Vec<u8>>, BrokenOff> {
        let mut coming = self.0.lock().await;
        coming.begun = true;
        loop {
            let frame = tokio::time::timeout(SILENCE, coming.body.frame()).await;
            match frame.map_err(|_| BrokenOff)? {
                Some(frame) => {
                    if let Ok(data) = frame.map_err(|_| BrokenOff)?.into_data() {
                        return Ok(Some(data.into()));
                    }
                }
                None => return Ok(None),
            }
        }
    }
}

fn refused(NotReceived { why, error }: NotReceived) -> Response {
    let status = match (why, error.kind()) {
        (Why::TooLarge, _) => StatusCode::PAYLOAD_TOO_LARGE,
        (Why::Cut, _) => StatusCode::BAD_REQUEST,
        (_, Some(Kind::NotFound)) => StatusCode::NOT_FOUND,
        (_, Some(Kind::Precondition | Kind::Conflict)) => StatusCode::CONFLICT,
        (_, Some(Kind::Invalid)) => StatusCode::UNPROCESSABLE_ENTITY,
        (_, Some(Kind::Exhausted)) => StatusCode::INSUFFICIENT_STORAGE,
        _ => {
            tracing::error!(%error, "receiving an upload failed");
            let words = json!({"error": "internal error; try again later"});
            return answer(StatusCode::INTERNAL_SERVER_ERROR, &words);
        }
    };
    answer(status, &json!({"error": error.to_string()}))
}

fn answer(status: StatusCode, v: &Value) -> Response {
    let json = [(header::CONTENT_TYPE, "application/json")];
    (status, json, format!("{v}\n")).into_response()
}

/// Answers with a page, its {{values}} filled in. Script and style are inline
/// and run by a nonce, so nothing is loaded from anywhere.
fn page(status: StatusCode, page: &str, values: &[(&str, String)]) -> Response {
    let nonce = random();
    let policy = format!(
        "default-src 'none'; script-src 'nonce-{nonce}'; style-src 'nonce-{nonce}'; connect-src 'self'; img-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
    );
    let head = [
        (header::REFERRER_POLICY, "no-referrer".into()),
        (header::CONTENT_SECURITY_POLICY, policy),
    ];
    let filled = fill(page, |name| match name {
        "nonce" => nonce.clone(),
        "style" => STYLE.into(),
        name => {
            let value = values.iter().find(|(n, _)| *n == name);
            value.map(|(_, v)| escape(v)).unwrap_or_default()
        }
    });
    (status, head, Html(filled)).into_response()
}

/// Puts a value at each {{name}}. A value is never filled in itself.
fn fill(page: &str, value: impl Fn(&str) -> String) -> String {
    let mut parts = page.split("{{");
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let (name, rest) = part.split_once("}}").unwrap_or((part, ""));
        out += &value(name);
        out += rest;
    }
    out
}

fn random() -> String {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).expect("the system has random numbers");
    hex(&bytes)
}

#[cfg(test)]
mod tests {
    use futures_util::{StreamExt, stream};
    use mailgate_core::mail::Body as _;

    use super::*;

    #[test]
    fn names_are_decoded() {
        for (name, want) in [
            ("a.pdf", Some("a.pdf")),
            ("Foto%20%C3%9Cbersicht.jpg", Some("Foto Übersicht.jpg")),
            ("a+b", Some("a+b")),
            ("100%", None),
            ("%4", None),
            ("%+1", None),
            ("%zz", None),
        ] {
            assert_eq!(decoded(name.as_bytes()).as_deref(), want, "{name}");
        }
        // The type counts only with a name: curl sends one of its own.
        let mut headers = HeaderMap::new();
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("image/png"));
        assert_eq!(incoming(&headers, None).unwrap().content_type, "");
        headers.insert(NAME, HeaderValue::from_static("a"));
        assert_eq!(incoming(&headers, None).unwrap().content_type, "image/png");
    }

    #[tokio::test]
    async fn values_cannot_change_the_page() {
        let name = r#"<b>"{{href}}"</b> & 'x'"#;
        let values = [("name", name.to_owned()), ("href", "/f/x".to_owned())];
        let answer = page(
            StatusCode::OK,
            r#"<h1>{{name}}</h1><a href="{{href}}">"#,
            &values,
        );
        let html = answer.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(
            html,
            "<h1>&lt;b&gt;&#34;{{href}}&#34;&lt;/b&gt; &amp; &#39;x&#39;</h1><a href=\"/f/x\">"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_sender_that_falls_silent_is_cut() {
        let pieces = stream::iter([1, 2]).then(async |n| {
            tokio::time::sleep(SILENCE * 2 / 3).await;
            Ok::<_, std::io::Error>(vec![n])
        });
        let body = Body::from_stream(pieces.chain(stream::pending()));
        let mut sender = Sender(Arc::new(Mutex::new(Coming { body, begun: false })));
        // Slow is not silent.
        assert_eq!(sender.next().await.unwrap(), Some(vec![1]));
        assert_eq!(sender.next().await.unwrap(), Some(vec![2]));
        assert!(sender.next().await.is_err());
    }
}
