//! What mailgate says to a postgate server and reads from it: Connect with JSON,
//! the same for the operator's server and the author's outpost.

use std::time::Duration;

use mailgate_core::kernel::{self, Error, Result, Time, fault, refusal};
use mailgate_core::report::{Kind, Status, Ticket};
use reqwest::{RequestBuilder, Response, StatusCode};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};
use serde_json::Value;
use time::format_description::well_known::Rfc3339;

use crate::httpx::{failed, read};

const PATIENCE: Duration = Duration::from_secs(20);

/// Makes calls to one service of a postgate server.
pub(super) struct Calls {
    service: String,
    http: reqwest::Client,
}

impl Calls {
    pub fn new(url: &str, service: &str) -> Result<Calls> {
        Ok(Calls {
            service: format!("{}/postgate.v1.{service}", url.trim_end_matches('/')),
            http: reqwest::Client::builder().timeout(PATIENCE).build()?,
        })
    }

    pub fn call(&self, method: &str, mut body: Value) -> RequestBuilder {
        drop_empty(&mut body);
        self.http
            .post(format!("{}/{method}", self.service))
            .json(&body)
    }
}

/// Leaves out the fields without a value, as the JSON of Protobuf does.
fn drop_empty(v: &mut Value) {
    if let Value::Object(fields) = v {
        fields.values_mut().for_each(drop_empty);
        fields.retain(|_, v| match v {
            Value::String(s) => !s.is_empty(),
            Value::Array(a) => !a.is_empty(),
            Value::Object(o) => !o.is_empty(),
            _ => true,
        });
    }
}

/// Reads the number of a submitted report. `refused` has the words for a code
/// of Connect, if there are any.
pub(super) async fn ticket(
    res: Response,
    refused: impl FnOnce(&str, String) -> Option<Error>,
) -> Result<Ticket> {
    #[derive(Default, Deserialize)]
    #[serde(default, rename_all = "camelCase")]
    struct Answer {
        ticket_id: String,
        number: i32,
        code: String,
        message: String,
    }
    let status = res.status();
    let raw = read(res, 64 << 10).await?;
    if status == StatusCode::OK {
        let a: Answer = serde_json::from_slice(&raw)?;
        return Ok(Ticket {
            id: a.ticket_id,
            number: a.number,
        });
    }
    let a: Answer = serde_json::from_slice(&raw).unwrap_or_default();
    let code = a.code;
    Err(match code.as_str() {
        "invalid_argument" => refusal(kernel::Kind::Invalid, a.message),
        _ => refused(&code, a.message)
            .unwrap_or_else(|| fault(format!("postgate answered {} {code}", status.as_u16()))),
    })
}

/// Reads any other answer.
pub(super) async fn answer<T: DeserializeOwned>(call: RequestBuilder) -> Result<T> {
    let res = call.send().await.map_err(failed)?;
    let status = res.status();
    if status != StatusCode::OK {
        return Err(fault(format!("postgate answered {}", status.as_u16())));
    }
    Ok(serde_json::from_slice(&read(res, 8 << 20).await?)?)
}

pub(super) fn kind_name(kind: Option<Kind>) -> &'static str {
    match kind {
        None => "KIND_UNSPECIFIED",
        Some(Kind::Bug) => "KIND_BUG",
        Some(Kind::Idea) => "KIND_IDEA",
        Some(Kind::Question) => "KIND_QUESTION",
        Some(Kind::Note) => "KIND_NOTE",
    }
}

/// None for one mailgate does not know, and for none.
pub(super) fn status<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<Status>, D::Error> {
    let name = String::deserialize(d)?;
    Ok(match name.as_str() {
        "STATUS_NEW" => Some(Status::New),
        "STATUS_OPEN" => Some(Status::Open),
        "STATUS_DONE" => Some(Status::Done),
        "STATUS_DECLINED" => Some(Status::Declined),
        _ => None,
    })
}

pub(super) fn moment<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<Time>, D::Error> {
    Ok(Time::parse(&String::deserialize(d)?, &Rfc3339).ok())
}
