//! Answers that come before their request is through, such as "too large".

use std::time::Duration;

use axum::body::{Body, HttpBody};
use axum::http::header;
use axum::response::Response;
use futures_util::{StreamExt, stream};
use http_body_util::BodyExt;

/// How long the rest of a request is still read.
const LONGEST: Duration = Duration::from_secs(1);

/// Answers at once, although `rest` of the request is still on its way. A
/// connection that closes with something unread is reset, and the client may
/// then lose the answer with it. So for a moment what comes is read and dropped.
pub fn linger(answer: Response, mut rest: Body) -> Response {
    if rest.is_end_stream() {
        return answer;
    }
    let (mut head, body) = answer.into_parts();
    // The answer would be over after its last byte.
    head.headers.remove(header::CONTENT_LENGTH);
    let read = async move {
        let all = async { while let Some(Ok(_)) = rest.frame().await {} };
        let _ = tokio::time::timeout(LONGEST, all).await;
    };
    let read = stream::once(read).filter_map(async |()| None);
    Response::from_parts(head, Body::from_stream(body.into_data_stream().chain(read)))
}
