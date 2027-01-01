//! Serves the authorization server over plain HTTP, as OAuth requires:
//! metadata, registration, authorization, token and revocation. It also checks
//! the access tokens of the MCP endpoint. The consent page itself is part of
//! the web app and talks to ConnectionService.

use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::{RawQuery, Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use mailgate_core::kernel::{Error, Kind};
use mailgate_core::oauth::{
    ACCESS_TTL, AUTH_METHODS, AuthorizeParams, ClientAuth, Failure, Next as Goes, Registration,
    SCOPE, Service,
};
use serde::Deserialize;
use serde_json::{Value, json};
use url::form_urlencoded;

use crate::mcpx::{Caller, Still};

const RESOURCE: &str = "/.well-known/oauth-protected-resource";
/// What a 401 of /mcp points to.
const RESOURCE_MCP: &str = "/.well-known/oauth-protected-resource/mcp";
const SERVER: &str = "/.well-known/oauth-authorization-server";
const REGISTER: &str = "/oauth/register";
const TOKEN: &str = "/oauth/token";
const REVOKE: &str = "/oauth/revoke";

/// Bytes of a registration or of a form at most.
const MAX_BODY: usize = 64 << 10;

/// The paths whose POST uses no session cookie, so the cross-origin check of
/// the web app does not apply to them.
pub fn unprotected() -> [&'static str; 3] {
    [REGISTER, TOKEN, REVOKE]
}

pub fn routes(service: Service) -> Router {
    Router::new()
        .route(RESOURCE, get(resource_meta).options(preflight))
        .route(RESOURCE_MCP, get(resource_meta).options(preflight))
        .route(SERVER, get(server_meta).options(preflight))
        .route(REGISTER, post(register).options(preflight))
        .route("/oauth/authorize", get(authorize))
        .route(TOKEN, post(token).options(preflight))
        .route(REVOKE, post(revoke).options(preflight))
        .with_state(service)
}

/// A page of any site may ask and read the answer.
const CORS: [(HeaderName, &str); 3] = [
    (header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"),
    (header::ACCESS_CONTROL_ALLOW_METHODS, "GET, POST, OPTIONS"),
    (
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        "Authorization, Content-Type, MCP-Protocol-Version",
    ),
];

async fn preflight() -> Response {
    (StatusCode::NO_CONTENT, CORS).into_response()
}

fn answer(status: StatusCode, value: &Value) -> Response {
    let headers = [
        (header::CONTENT_TYPE, "application/json"),
        (header::CACHE_CONTROL, "no-store"),
    ];
    (status, CORS, headers, value.to_string()).into_response()
}

async fn resource_meta(State(s): State<Service>) -> Response {
    let meta = json!({
        "resource": s.resource,
        "authorization_servers": [s.issuer],
        "scopes_supported": [SCOPE],
        "bearer_methods_supported": ["header"],
        "resource_name": "mailgate",
    });
    answer(StatusCode::OK, &meta)
}

async fn server_meta(State(s): State<Service>) -> Response {
    let at = |path| format!("{}{path}", s.issuer);
    let meta = json!({
        "issuer": s.issuer,
        "authorization_endpoint": at("/oauth/authorize"),
        "token_endpoint": at(TOKEN),
        "registration_endpoint": at(REGISTER),
        "revocation_endpoint": at(REVOKE),
        "scopes_supported": [SCOPE],
        "response_types_supported": ["code"],
        "response_modes_supported": ["query"],
        "grant_types_supported": ["authorization_code", "refresh_token"],
        "code_challenge_methods_supported": ["S256"],
        "token_endpoint_auth_methods_supported": AUTH_METHODS,
        "revocation_endpoint_auth_methods_supported": AUTH_METHODS,
        "authorization_response_iss_parameter_supported": true,
        "client_id_metadata_document_supported": false,
        "service_documentation": at("/"),
    });
    answer(StatusCode::OK, &meta)
}

fn refused(code: &str, description: &str) -> Response {
    let why = json!({"error": code, "error_description": description});
    answer(StatusCode::BAD_REQUEST, &why)
}

/// Answers an OAuth error; anything that is not one is a fault.
fn failed(e: Failure) -> Response {
    match e {
        Failure::OAuth(e) => {
            let mut res = refused(e.code, &e.description);
            if e.code == "invalid_client" {
                let basic = HeaderValue::from_static(r#"Basic realm="mailgate""#);
                *res.status_mut() = StatusCode::UNAUTHORIZED;
                res.headers_mut().insert(header::WWW_AUTHENTICATE, basic);
            }
            res
        }
        Failure::Other(e) if e.is(Kind::Invalid) => refused("invalid_request", &e.to_string()),
        Failure::Other(e) => {
            tracing::error!(error = %e, "oauth request failed");
            let why = json!({"error": "server_error"});
            answer(StatusCode::INTERNAL_SERVER_ERROR, &why)
        }
    }
}

/// What a client tells of itself (RFC 7591); null is as good as nothing.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Metadata {
    client_name: Option<String>,
    redirect_uris: Option<Vec<String>>,
    token_endpoint_auth_method: Option<String>,
    grant_types: Option<Vec<String>>,
    response_types: Option<Vec<String>>,
}

async fn register(State(s): State<Service>, body: Body) -> Response {
    let body = to_bytes(body, MAX_BODY).await.unwrap_or_default();
    let Ok(m) = serde_json::from_slice::<Metadata>(&body) else {
        let why = "the body must be JSON client metadata";
        return refused("invalid_client_metadata", why);
    };
    let registered = s.register(Registration {
        name: m.client_name.unwrap_or_default(),
        redirect_uris: m.redirect_uris.unwrap_or_default(),
        auth_method: m.token_endpoint_auth_method.unwrap_or_default(),
        grant_types: m.grant_types.unwrap_or_default(),
        response_types: m.response_types.unwrap_or_default(),
    });
    let (c, secret) = match registered.await {
        Ok(registered) => registered,
        Err(e) => return failed(e),
    };
    let mut out = json!({
        "client_id": c.id,
        "client_id_issued_at": c.created_at.unix_timestamp(),
        "client_name": c.name,
        "redirect_uris": c.redirect_uris,
        "token_endpoint_auth_method": c.auth_method,
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
    });
    if let Some(secret) = secret {
        out["client_secret"] = secret.into();
        out["client_secret_expires_at"] = 0.into();
    }
    answer(StatusCode::CREATED, &out)
}

/// The fields of a query or a form. What is not there is empty; of several the
/// first counts.
struct Fields(Vec<(String, String)>);

impl Fields {
    fn read(text: &[u8]) -> Fields {
        Fields(form_urlencoded::parse(text).into_owned().collect())
    }

    fn take(&mut self, name: &str) -> String {
        let field = self.0.iter_mut().find(|(n, _)| n == name);
        field.map(|(_, v)| std::mem::take(v)).unwrap_or_default()
    }

    /// The form of a request; none if it is too large. A body of another type
    /// is a form without fields.
    async fn form(headers: &HeaderMap, body: Body) -> Option<Fields> {
        let of_type = headers.get(header::CONTENT_TYPE);
        let of_type = of_type.and_then(|t| t.to_str().ok()?.split(';').next());
        let form = "application/x-www-form-urlencoded";
        if !of_type.is_some_and(|t| t.trim().eq_ignore_ascii_case(form)) {
            return Some(Fields(Vec::new()));
        }
        Some(Fields::read(&to_bytes(body, MAX_BODY).await.ok()?))
    }
}

const PROBLEM: [&str; 2] = [
    r#"<!doctype html><html lang="en"><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1"><title>mailgate</title>
<body style="font-family:system-ui,sans-serif;max-width:32rem;margin:4rem auto;padding:0 1rem;line-height:1.5">
<h1 style="font-size:1.25rem">The application cannot connect</h1><p>"#,
    r#"</p>
<p><a href="/">Open mailgate</a></p></body></html>"#,
];

async fn authorize(State(s): State<Service>, RawQuery(query): RawQuery) -> Response {
    let mut q = Fields::read(query.unwrap_or_default().as_bytes());
    let asked = AuthorizeParams {
        response_type: q.take("response_type"),
        client_id: q.take("client_id"),
        redirect_uri: q.take("redirect_uri"),
        code_challenge: q.take("code_challenge"),
        code_challenge_method: q.take("code_challenge_method"),
        state: q.take("state"),
        resource: q.take("resource"),
        scope: q.take("scope"),
    };
    let to = |address: String| (StatusCode::FOUND, [(header::LOCATION, address)]).into_response();
    let why = match s.authorize(&asked).await {
        Ok(Goes::Consent(request)) => return to(format!("/oauth/consent?request={request}")),
        Ok(Goes::Back(address)) => return to(address),
        Err(Error::Refusal { msg, .. }) => msg,
        Err(Error::Fault(e)) => {
            tracing::error!(error = %e, "authorization failed");
            "Something went wrong. Try again later.".into()
        }
    };
    let mut page = PROBLEM[0].to_owned();
    for c in why.chars() {
        match c {
            '<' | '>' | '&' | '"' | '\'' => page += &format!("&#{};", u32::from(c)),
            c => page.push(c),
        }
    }
    page += PROBLEM[1];
    let html = [(header::CONTENT_TYPE, "text/html; charset=utf-8")];
    (StatusCode::BAD_REQUEST, html, page).into_response()
}

/// Reads who the client is: HTTP Basic or fields of the form.
fn client(headers: &HeaderMap, form: &mut Fields) -> ClientAuth {
    let basic = || {
        let (scheme, words) = headers
            .get(header::AUTHORIZATION)?
            .to_str()
            .ok()?
            .split_once(' ')?;
        let words = BASE64_STANDARD.decode(words).ok()?;
        let words = String::from_utf8_lossy(&words);
        let (id, secret) = words.split_once(':')?;
        scheme.eq_ignore_ascii_case("Basic").then(|| ClientAuth {
            id: id.into(),
            secret: secret.into(),
        })
    };
    basic().unwrap_or_else(|| ClientAuth {
        id: form.take("client_id"),
        secret: form.take("client_secret"),
    })
}

async fn token(State(s): State<Service>, headers: HeaderMap, body: Body) -> Response {
    let Some(mut form) = Fields::form(&headers, body).await else {
        return refused("invalid_request", "the body must be a form");
    };
    let a = client(&headers, &mut form);
    let pair = match form.take("grant_type").as_str() {
        "authorization_code" => {
            let (code, redirect) = (form.take("code"), form.take("redirect_uri"));
            s.exchange(a, code, redirect, form.take("code_verifier"))
                .await
        }
        "refresh_token" => s.refresh(a, form.take("refresh_token")).await,
        _ => {
            let why = "grant_type must be authorization_code or refresh_token";
            return refused("unsupported_grant_type", why);
        }
    };
    match pair {
        Ok(p) => {
            let out = json!({
                "access_token": p.access,
                "token_type": "Bearer",
                "expires_in": ACCESS_TTL.whole_seconds(),
                "refresh_token": p.refresh,
                "scope": SCOPE,
            });
            answer(StatusCode::OK, &out)
        }
        Err(e) => failed(e),
    }
}

async fn revoke(State(s): State<Service>, headers: HeaderMap, body: Body) -> Response {
    let Some(mut form) = Fields::form(&headers, body).await else {
        let why = json!({"error": "invalid_request"});
        return answer(StatusCode::BAD_REQUEST, &why);
    };
    let a = client(&headers, &mut form);
    match s.revoke(&a, &form.take("token")).await {
        Ok(()) => (StatusCode::OK, CORS).into_response(),
        Err(e) => failed(e),
    }
}

/// Lets only calls with an access token on to the MCP endpoint, and tells it by
/// [`Caller`] whose they are. Every token has the only scope there is, so none
/// is refused for its scope.
pub async fn bearer(State(s): State<Service>, mut req: Request, next: Next) -> Response {
    let header = req.headers().get(header::AUTHORIZATION);
    let words = header.map(|h| String::from_utf8_lossy(h.as_bytes()).into_owned());
    let words = words.unwrap_or_default();
    let words: Vec<_> = words.split_whitespace().collect();
    let token = match words[..] {
        [scheme, token] if scheme.eq_ignore_ascii_case("bearer") => token.to_owned(),
        _ => return unauthorized(&s, "", "no bearer token"),
    };
    let (actor, expires) = match s.verify(&token).await {
        Ok(known) => known,
        Err(e) if e.is(Kind::Unauthenticated) => {
            return unauthorized(&s, r#"error="invalid_token", "#, "invalid token");
        }
        Err(e) => {
            tracing::error!(error = %e, "checking an access token failed");
            return (StatusCode::INTERNAL_SERVER_ERROR, "internal error\n").into_response();
        }
    };
    let who = actor.clone();
    let still: Still = Arc::new(move || {
        let (s, who, token) = (s.clone(), who.clone(), token.clone());
        Box::pin(async move { s.still(&who, &token, expires).await })
    });
    req.extensions_mut().insert(Caller { actor, still });
    next.run(req).await
}

/// Sends an agent to where it gets a token (RFC 9728).
fn unauthorized(s: &Service, error: &str, why: &str) -> Response {
    let Service { issuer, .. } = s;
    let challenge =
        format!(r#"Bearer {error}resource_metadata="{issuer}{RESOURCE_MCP}", scope="{SCOPE}""#);
    let headers = [(header::WWW_AUTHENTICATE, challenge)];
    (StatusCode::UNAUTHORIZED, headers, format!("{why}\n")).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn who_the_client_is() {
        const FORM: &str = "application/x-www-form-urlencoded";
        let posted = "client_id=a&client_id=b&client_secret=s+1%2B";
        for (content, authorization, id, secret) in [
            (FORM, "", "a", "s 1+"),
            (
                "Application/X-WWW-Form-Urlencoded ; charset=utf-8",
                "",
                "a",
                "s 1+",
            ),
            (FORM, "basic YzpkOmU=", "c", "d:e"),
            (FORM, "Basic YzpkOmU", "a", "s 1+"), // not in base64
            (FORM, "Bearer YzpkOmU=", "a", "s 1+"),
            ("application/json", "", "", ""),
            ("", "", "", ""),
        ] {
            let mut headers = HeaderMap::new();
            headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content));
            if !authorization.is_empty() {
                let authorization = HeaderValue::from_static(authorization);
                headers.insert(header::AUTHORIZATION, authorization);
            }
            let form = Fields::form(&headers, posted.into()).await;
            let who = client(&headers, &mut form.unwrap());
            let who = (who.id.as_str(), who.secret.as_str());
            assert_eq!(who, (id, secret), "{content} {authorization}");
        }
        let headers =
            HeaderMap::from_iter([(header::CONTENT_TYPE, HeaderValue::from_static(FORM))]);
        let large = async |n| Fields::form(&headers, "x".repeat(n).into()).await;
        assert!(large(MAX_BODY).await.is_some() && large(MAX_BODY + 1).await.is_none());
    }
}
