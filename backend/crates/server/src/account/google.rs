//! Signs people in with their Google account (OpenID Connect, authorization
//! code with PKCE). It is a redirect flow, so it is plain HTTP and not part of
//! the Connect contract.

use std::sync::Arc;

use aws_lc_rs::signature::{RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents};
use axum::Router;
use axum::extract::{RawQuery, State};
use axum::response::{AppendHeaders, IntoResponse, Response};
use axum::routing::get;
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD as BASE64};
use http::{HeaderMap, StatusCode, header};
use mailgate_core::account::{Identity, Service, is_disabled};
use mailgate_core::kernel::{Duration, Error, Kind, Result, Time, fault};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::OnceCell;
use url::{Url, form_urlencoded};

use super::{SESSION, cookie, sent, session_cookie};
use crate::password::random;

const ISSUER: &str = "https://accounts.google.com";
/// What Google sometimes writes into a token instead.
const ISSUER_BARE: &str = "accounts.google.com";
const FLOW: &str = "mailgate_google";
const FLOW_LENGTH: Duration = Duration::minutes(10);

/// How long Google may take for one answer.
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(10);

/// Serves /auth/google/start and /auth/google/callback.
pub struct Google {
    service: Service,
    client_id: String,
    client_secret: String,
    /// The callback, as Google knows it.
    callback: String,
    cookie_secure: bool,
    http: reqwest::Client,
    provider: OnceCell<Provider>,
}

/// Google's addresses.
#[derive(Deserialize)]
struct Provider {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    jwks_uri: String,
}

/// What the start remembers for the callback, in a short cookie.
#[derive(Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default)]
struct Flow {
    #[serde(rename = "s")]
    state: String,
    #[serde(rename = "n")]
    nonce: String,
    #[serde(rename = "v")]
    verifier: String,
    #[serde(rename = "i", skip_serializing_if = "String::is_empty")]
    invitation: String,
    #[serde(rename = "l", skip_serializing_if = "std::ops::Not::not")]
    link: bool,
    #[serde(rename = "x", skip_serializing_if = "String::is_empty")]
    next: String,
}

impl Flow {
    fn write(&self) -> Result<String> {
        Ok(BASE64.encode(serde_json::to_vec(self)?))
    }

    /// None if there is none, or if it is not ours.
    fn read(headers: &HeaderMap) -> Option<Flow> {
        let flow: Flow = decode(sent(headers, FLOW)).ok()?;
        (!flow.state.is_empty()).then_some(flow)
    }
}

/// Reads JSON in base64.
fn decode<T: DeserializeOwned>(text: &str) -> Result<T> {
    Ok(serde_json::from_slice(&BASE64.decode(text)?)?)
}

/// The first value of a parameter; empty if there is none.
fn param(query: &str, name: &str) -> String {
    let mut all = form_urlencoded::parse(query.as_bytes());
    all.find(|(n, _)| n == name)
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default()
}

/// Keeps the browser on this site.
fn safe_next(next: &str) -> &str {
    // Browsers drop tabs and line breaks and read \ as /, so "/<tab>/other.site"
    // would leave this site too.
    let strange = next.contains(|c: char| c.is_ascii_control() || c == '\\');
    match !strange && next.starts_with('/') && !next.starts_with("//") {
        true => next,
        false => "/",
    }
}

// Codes of what can go wrong. The page has the words for them
// (webui/src/lib/account/google.ts): a text in the address would let every link
// show anything on the sign-in page.
const OFFLINE: &str = "google_offline";
const EXPIRED: &str = "google_expired";
const CANCELLED: &str = "google_cancelled";
const REFUSED: &str = "google_refused";
const SIGNED_OUT: &str = "google_signed_out";
const UNKNOWN: &str = "google_unknown";
const EXISTS: &str = "google_exists";
const TAKEN: &str = "google_taken";
const INVITATION: &str = "google_invitation";
const OTHER_ADDRESS: &str = "google_other_address";
const DISABLED: &str = "google_disabled";
const FAILED: &str = "google_failed";

/// What an error of `sign_in_google` means for the person.
fn code(e: &Error, f: &Flow) -> &'static str {
    match e.kind() {
        _ if is_disabled(e) => DISABLED, // Google confirmed that it is their account
        Some(Kind::Unauthenticated) => REFUSED,
        Some(Kind::Forbidden) if !f.invitation.is_empty() => OTHER_ADDRESS,
        Some(Kind::Forbidden) => UNKNOWN,
        Some(Kind::Exists) if f.link => TAKEN,
        Some(Kind::Exists) => EXISTS,
        Some(Kind::NotFound | Kind::Precondition) => INVITATION,
        _ => {
            tracing::error!(error = %e, "google sign-in failed");
            FAILED
        }
    }
}

/// The sign-in page with the code of what went wrong.
fn failed(code: &str) -> String {
    format!("/login?error={code}")
}

fn redirect(to: &str) -> Response {
    // A header takes ASCII only.
    let to: String = to
        .chars()
        .map(|c| match c.is_ascii() {
            true => c.to_string(),
            false => form_urlencoded::byte_serialize(c.to_string().as_bytes()).collect(),
        })
        .collect();
    (StatusCode::FOUND, [(header::LOCATION, to)]).into_response()
}

async fn start(State(g): State<Arc<Google>>, RawQuery(query): RawQuery) -> Response {
    let query = query.unwrap_or_default();
    let flow = Flow {
        state: BASE64.encode(random::<24>()),
        nonce: BASE64.encode(random::<24>()),
        verifier: BASE64.encode(random::<32>()),
        invitation: param(&query, "invitation"),
        link: param(&query, "link") == "1",
        next: safe_next(&param(&query, "next")).to_owned(),
    };
    let to = async { Ok::<_, Error>((g.page(g.provider().await?, &flow)?, flow.write()?)) };
    match to.await {
        Ok((to, flow)) => {
            let flow = cookie(FLOW, &flow, FLOW_LENGTH, g.cookie_secure);
            ([(header::SET_COOKIE, flow)], redirect(&to)).into_response()
        }
        Err(e) => {
            tracing::error!(error = %e, "google discovery failed");
            redirect(&failed(OFFLINE))
        }
    }
}

async fn callback(
    State(g): State<Arc<Google>>,
    headers: HeaderMap,
    RawQuery(query): RawQuery,
) -> Response {
    let mut cookies = vec![cookie(FLOW, "", FLOW_LENGTH, g.cookie_secure)];
    let to = match g.finish(&headers, &query.unwrap_or_default()).await {
        Ok((next, token)) => {
            cookies.extend(token.map(|token| session_cookie(&token, g.cookie_secure)));
            next
        }
        Err(page) => page,
    };
    let cookies = cookies.into_iter().map(|c| (header::SET_COOKIE, c));
    (AppendHeaders(cookies), redirect(&to)).into_response()
}

impl Google {
    /// `public_url` is mailgate's address; the callback is below it.
    pub fn new(
        service: Service,
        client_id: &str,
        client_secret: &str,
        public_url: &str,
        cookie_secure: bool,
    ) -> Result<Google> {
        Ok(Google {
            service,
            client_id: client_id.to_owned(),
            client_secret: client_secret.to_owned(),
            callback: format!("{public_url}/auth/google/callback"),
            cookie_secure,
            http: reqwest::Client::builder().timeout(PATIENCE).build()?,
            provider: OnceCell::new(),
        })
    }

    pub fn routes(self) -> Router {
        Router::new()
            .route("/auth/google/start", get(start))
            .route("/auth/google/callback", get(callback))
            .with_state(Arc::new(self))
    }

    /// Finds Google's addresses once; until it works, sign-in fails.
    async fn provider(&self) -> Result<&Provider> {
        let find = async || -> Result<Provider> {
            let page = format!("{ISSUER}/.well-known/openid-configuration");
            let found: Provider = self.fetch(&page).await?;
            match found.issuer == ISSUER {
                true => Ok(found),
                false => Err(fault(format!("another issuer: {}", found.issuer))),
            }
        };
        self.provider.get_or_try_init(find).await
    }

    async fn fetch<T: DeserializeOwned>(&self, page: &str) -> Result<T> {
        let answer = self.http.get(page).send().await?.error_for_status()?;
        Ok(answer.json().await?)
    }

    /// The page at Google where the person chooses their account.
    fn page(&self, p: &Provider, f: &Flow) -> Result<String> {
        let mut page = Url::parse(&p.authorization_endpoint)?;
        let challenge = BASE64.encode(Sha256::digest(&f.verifier));
        page.query_pairs_mut().extend_pairs([
            ("client_id", self.client_id.as_str()),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
            ("nonce", &f.nonce),
            ("prompt", "select_account"),
            ("redirect_uri", &self.callback),
            ("response_type", "code"),
            ("scope", "openid email profile"),
            ("state", &f.state),
        ]);
        Ok(page.into())
    }

    /// Returns where the browser goes, and the token of a new session if there
    /// is one; or the page that says what went wrong.
    async fn finish(
        &self,
        headers: &HeaderMap,
        query: &str,
    ) -> std::result::Result<(String, Option<String>), String> {
        let flow = Flow::read(headers).filter(|f| param(query, "state") == f.state);
        let flow = flow.ok_or_else(|| failed(EXPIRED))?;
        if !param(query, "error").is_empty() {
            return Err(failed(CANCELLED));
        }
        let provider = self.provider().await.map_err(|e| {
            tracing::error!(error = %e, "google discovery failed");
            failed(OFFLINE)
        })?;
        let found = self.identity(provider, &param(query, "code"), &flow).await;
        let id = found.map_err(|e| {
            tracing::warn!(error = %e, "google sign-in refused");
            failed(REFUSED)
        })?;
        let link_to = match flow.link {
            true => {
                let found = self.service.authenticate(sent(headers, SESSION)).await;
                Some(found.map_err(|_| failed(SIGNED_OUT))?)
            }
            false => None,
        };
        let done = self
            .service
            .sign_in_google(&id, &flow.invitation, link_to.as_ref());
        match (done.await, flow.link) {
            (Ok(token), true) => Ok(("/account".into(), token)),
            (Ok(token), false) => Ok((safe_next(&flow.next).to_owned(), token)),
            (Err(e), true) => Err(format!("/account?error={}", code(&e, &flow))),
            (Err(e), false) => Err(failed(code(&e, &flow))),
        }
    }

    /// Changes the code for a token and reads who it is.
    async fn identity(&self, p: &Provider, code: &str, f: &Flow) -> Result<Identity> {
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct Answer {
            id_token: String,
            error: String,
            error_description: String,
        }
        let form = form_urlencoded::Serializer::new(String::new())
            .extend_pairs([
                ("grant_type", "authorization_code"),
                ("code", code),
                ("code_verifier", &f.verifier),
                ("redirect_uri", &self.callback),
                ("client_id", &self.client_id),
                ("client_secret", &self.client_secret),
            ])
            .finish();
        let form_type = "application/x-www-form-urlencoded";
        let asked = self.http.post(&p.token_endpoint);
        let asked = asked.header(header::CONTENT_TYPE, form_type).body(form);
        let answer = asked.send().await?;
        let status = answer.status();
        let a: Answer = answer.json().await?;
        if !status.is_success() || a.id_token.is_empty() {
            let (error, more) = (a.error, a.error_description);
            return Err(fault(format!("no id_token, {status}: {error} {more}")));
        }
        let keys: Keys = self.fetch(&p.jwks_uri).await?;
        let now = (self.service.now)();
        verify(&a.id_token, &keys.keys, &self.client_id, &f.nonce, now)
    }
}

/// The keys Google signs with.
#[derive(Deserialize)]
struct Keys {
    keys: Vec<Key>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Key {
    kid: String,
    kty: String,
    n: String,
    e: String,
}

impl Key {
    /// Whether this key made the signature (RS256).
    fn signed(&self, message: &str, signature: &[u8]) -> bool {
        let number = |text: &str| BASE64.decode(text);
        let ("RSA", Ok(n), Ok(e)) = (self.kty.as_str(), number(&self.n), number(&self.e)) else {
            return false;
        };
        RsaPublicKeyComponents { n, e }
            .to_parsed_public_key(&RSA_PKCS1_2048_8192_SHA256)
            .is_ok_and(|key| key.verify_sig(message.as_bytes(), signature).is_ok())
    }
}

/// Checks an id_token: signed by one of the keys, by Google, for us, in time,
/// for this sign-in, and with an address that Google has verified.
fn verify(token: &str, keys: &[Key], client_id: &str, nonce: &str, now: Time) -> Result<Identity> {
    #[derive(Deserialize)]
    struct Header {
        alg: String,
        #[serde(default)]
        kid: String,
        crit: Option<serde_json::Value>,
    }
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Audience {
        One(String),
        Many(Vec<String>),
    }
    #[derive(Deserialize)]
    struct Claims {
        iss: String,
        aud: Audience,
        exp: f64,
        nbf: Option<f64>,
        #[serde(default)]
        nonce: String,
        #[serde(default)]
        sub: String,
        #[serde(default)]
        email: String,
        #[serde(default)]
        email_verified: bool,
        #[serde(default)]
        name: String,
    }
    /// How much the clocks may differ.
    const LEEWAY: f64 = 300.0;

    let (message, signature) = token.rsplit_once('.').ok_or_else(|| fault("no token"))?;
    let (header, claims) = message.split_once('.').ok_or_else(|| fault("no token"))?;
    let header: Header = decode(header)?;
    // Google names no other algorithm.
    if header.alg != "RS256" || header.crit.is_some() {
        return Err(fault("signed in a way that we do not know"));
    }
    let signature = BASE64.decode(signature)?;
    let mut keys = keys.iter();
    if !keys.any(|key| {
        (header.kid.is_empty() || key.kid == header.kid) && key.signed(message, &signature)
    }) {
        return Err(fault("none of Google's keys made the signature"));
    }
    let c: Claims = decode(claims)?;
    let for_us = match &c.aud {
        Audience::One(aud) => aud == client_id,
        Audience::Many(all) => all.iter().any(|aud| aud == client_id),
    };
    let now = now.unix_timestamp_nanos() as f64 / 1e9;
    let checks = [
        ([ISSUER, ISSUER_BARE].contains(&c.iss.as_str()), "issuer"),
        (for_us, "audience"),
        (c.exp >= now, "time: expired"),
        (c.nbf.is_none_or(|nbf| nbf <= now + LEEWAY), "time: early"),
        (c.nonce == nonce, "nonce"),
        (c.email_verified, "e-mail: not verified"),
    ];
    if let Some((_, what)) = checks.iter().find(|(good, _)| !good) {
        return Err(fault(format!("the id_token has the wrong {what}")));
    }
    Ok(Identity {
        subject: c.sub,
        email: c.email,
        name: c.name,
    })
}

#[cfg(test)]
mod tests {
    use aws_lc_rs::rand::SystemRandom;
    use aws_lc_rs::rsa::{KeyPair, KeySize};
    use aws_lc_rs::signature::{KeyPair as _, RSA_PKCS1_SHA256};
    use mailgate_core::account::disabled;
    use mailgate_core::kernel::refusal;
    use serde_json::{Value, json};

    use super::*;

    #[test]
    fn next_stays_here() {
        for next in ["/drafts?id=1", "/drafts/1#x", "/"] {
            assert_eq!(safe_next(next), next);
        }
        for next in [
            "",
            "drafts",
            "https://evil.test",
            "//evil.test",
            "/\\evil.test",
            "/\t/evil.test",
            "/\n/evil.test",
            "/\r/evil.test",
            "/a\\..\\\\evil.test",
            "\t//evil.test",
        ] {
            assert_eq!(safe_next(next), "/", "{next:?}");
        }
        let res = redirect("/ü?a=b c");
        assert_eq!(res.headers()[header::LOCATION], "/%C3%BC?a=b c");
    }

    #[test]
    fn codes() {
        let plain = Flow::default;
        let invited = || Flow {
            invitation: "i".into(),
            ..plain()
        };
        let linking = || Flow {
            link: true,
            ..plain()
        };
        for (kind, flow, want) in [
            (Kind::Unauthenticated, plain(), REFUSED),
            (Kind::Forbidden, plain(), UNKNOWN),
            (Kind::Forbidden, invited(), OTHER_ADDRESS),
            (Kind::Exists, invited(), EXISTS),
            (Kind::Exists, linking(), TAKEN),
            (Kind::NotFound, invited(), INVITATION),
            (Kind::Precondition, invited(), INVITATION),
            (Kind::Invalid, plain(), FAILED),
        ] {
            assert_eq!(code(&refusal(kind, "x"), &flow), want, "{kind:?}, {flow:?}");
        }
        assert_eq!(code(&disabled(), &invited()), DISABLED);
        assert_eq!(code(&fault("x"), &plain()), FAILED);
    }

    /// The cookie of a sign-in that began before an update still works after it.
    #[test]
    fn a_flow_in_its_cookie() {
        let flow = Flow {
            state: "state".into(),
            next: "/drafts".into(),
            ..Flow::default()
        };
        let written = flow.write().unwrap();
        let json = br#"{"s":"state","n":"","v":"","x":"/drafts"}"#;
        assert_eq!(written, BASE64.encode(json));
        let read = |value: &str| {
            let value = cookie(FLOW, value, FLOW_LENGTH, true).parse().unwrap();
            Flow::read(&HeaderMap::from_iter([(header::COOKIE, value)]))
        };
        assert_eq!(read(&written), Some(flow));
        let no_state = BASE64.encode("{}");
        for value in ["", "x", &no_state] {
            assert_eq!(read(value), None, "{value}");
        }
    }

    #[test]
    fn only_our_own_token_counts() {
        const NOW: i64 = 1_800_000_000;
        let now = Time::from_unix_timestamp(NOW).unwrap();
        let pair = KeyPair::generate(KeySize::Rsa2048).unwrap();
        // The modulus in DER: behind 9 bytes, 256 long; the exponent is 65537.
        let public = pair.public_key().as_ref();
        let key = |kid: &str| Key {
            kid: kid.into(),
            kty: "RSA".into(),
            n: BASE64.encode(&public[9..265]),
            e: "AQAB".into(),
        };
        let keys = [Key::default(), key("other"), key("ours")];
        let sign = |header: Value, claims: &Value| {
            let parts = [header.to_string(), claims.to_string()];
            let message = parts.map(|part| BASE64.encode(part)).join(".");
            let mut signature = vec![0; pair.public_modulus_len()];
            let random = SystemRandom::new();
            pair.sign(
                &RSA_PKCS1_SHA256,
                &random,
                message.as_bytes(),
                &mut signature,
            )
            .unwrap();
            format!("{message}.{}", BASE64.encode(signature))
        };
        let ours = json!({"alg": "RS256", "kid": "ours"});
        let claims = json!({
            "iss": ISSUER, "aud": "us", "exp": NOW + 1, "nonce": "n", "sub": "g-1",
            "email": "a@example.org", "email_verified": true, "name": "A",
        });
        let passes = |token: &str| verify(token, &keys, "us", "n", now).ok();
        let good = sign(ours.clone(), &claims);
        let id = passes(&good).unwrap();
        assert_eq!(
            (id.subject.as_str(), id.email.as_str(), id.name.as_str()),
            ("g-1", "a@example.org", "A")
        );

        for (name, value, good) in [
            ("iss", json!(ISSUER_BARE), true),
            ("iss", json!("https://evil.test"), false),
            ("aud", json!(["them", "us"]), true),
            ("aud", json!("them"), false),
            ("aud", json!([]), false),
            ("exp", json!(NOW), true),
            ("exp", json!(NOW - 1), false),
            ("exp", Value::Null, false),
            ("nbf", json!(NOW + 300), true),
            ("nbf", json!(NOW + 301), false),
            ("nonce", json!("m"), false),
            ("email_verified", json!(false), false),
            ("email_verified", json!("true"), false),
        ] {
            let mut claims = claims.clone();
            claims[name] = value.clone();
            let token = sign(ours.clone(), &claims);
            assert_eq!(passes(&token).is_some(), good, "{name}: {value}");
        }
        for (header, good) in [
            (json!({"alg": "RS256"}), true),
            (json!({"alg": "RS256", "kid": "unknown"}), false),
            (json!({"alg": "RS256", "crit": ["x"]}), false),
            (json!({"alg": "none"}), false),
            (json!({"alg": "HS256"}), false),
        ] {
            let token = sign(header.clone(), &claims);
            assert_eq!(passes(&token).is_some(), good, "{header}");
        }
        let (message, signature) = good.rsplit_once('.').unwrap();
        let (header, _) = message.split_once('.').unwrap();
        let other = BASE64.encode(claims.to_string().replace("g-1", "g-2"));
        for token in [
            format!("{header}.{other}.{signature}"),
            format!("{message}."),
            format!("{good}.x"),
            message.to_owned(),
            String::new(),
        ] {
            assert_eq!(passes(&token), None, "{token}");
        }
    }
}
