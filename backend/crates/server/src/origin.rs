//! A page of another site cannot use the session cookie: the browser says
//! where a call comes from, and what is not from here is refused.

use axum::extract::Request;
use axum::http::{HeaderMap, Method, StatusCode, Uri, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

/// Lets calls of this site through. `open` says which paths anybody may call:
/// those that use no cookie.
pub async fn guard(open: fn(&Method, &str) -> bool, req: Request, next: Next) -> Response {
    let host = match req.headers().get(header::HOST) {
        Some(host) => host.to_str().unwrap_or_default(),
        // HTTP/2 puts it into the address.
        None => req.uri().authority().map_or("", |a| a.as_str()),
    };
    match refused(req.method(), req.headers(), host) {
        Some(why) if !open(req.method(), req.uri().path()) => {
            (StatusCode::FORBIDDEN, format!("{why}\n")).into_response()
        }
        _ => next.run(req).await,
    }
}

/// Why a call is not from here.
fn refused(method: &Method, headers: &HeaderMap, host: &str) -> Option<&'static str> {
    if [Method::GET, Method::HEAD, Method::OPTIONS].contains(method) {
        return None;
    }
    let value = |name: &str| headers.get(name).map(|v| v.to_str().unwrap_or("?"));
    match value("sec-fetch-site").unwrap_or_default() {
        "" => {}
        "same-origin" | "none" => return None,
        _ => return Some("cross-origin request detected from Sec-Fetch-Site header"),
    }
    // Neither header: not a browser, or nothing that it would hide from us.
    let origin = value("origin").filter(|origin| !origin.is_empty())?;
    let from_here = origin.parse::<Uri>().is_ok_and(|uri| {
        uri.scheme().is_some() && uri.authority().is_some_and(|a| a.as_str() == host)
    });
    (!from_here).then_some(
        "cross-origin request detected, and/or browser is out of date: \
         Sec-Fetch-Site is missing, and Origin does not match Host",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_gets_through() {
        for (method, site, origin, good) in [
            (Method::GET, "cross-site", "https://other.test", true),
            (Method::POST, "same-origin", "https://other.test", true),
            (Method::POST, "none", "", true),
            (Method::POST, "same-site", "", false),
            (Method::POST, "cross-site", "https://here.test", false),
            (Method::POST, "", "", true),
            (Method::POST, "", "https://here.test", true),
            (Method::POST, "", "https://here.test:8443", false),
            (Method::POST, "", "https://other.test", false),
            (Method::DELETE, "", "null", false),
        ] {
            let mut headers = HeaderMap::new();
            for (name, value) in [("sec-fetch-site", site), ("origin", origin)] {
                if !value.is_empty() {
                    headers.insert(name, value.parse().unwrap());
                }
            }
            let got = refused(&method, &headers, "here.test").is_none();
            assert_eq!(got, good, "{method} {site:?} {origin:?}");
        }
    }
}
