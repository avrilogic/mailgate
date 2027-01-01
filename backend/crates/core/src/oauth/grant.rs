//! The way from an authorization request over a code to tokens.

use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};

use crate::kernel::{Duration, Time, Uuid};

use super::client::{host, same};
use super::{Client, Error, error};

/// How long a person has for the consent page.
pub const REQUEST_TTL: Duration = Duration::minutes(10);
const CODE_TTL: Duration = Duration::minutes(1);
pub const ACCESS_TTL: Duration = Duration::hours(1);
const REFRESH_TTL: Duration = Duration::days(30);

/// The only scope mailgate knows.
pub const SCOPE: &str = "mail";

const MAX_STATE: usize = 500;

/// The query of an authorization request.
#[derive(Clone, Debug, Default)]
pub struct AuthorizeParams {
    pub response_type: String,
    pub client_id: String,
    pub redirect_uri: String,
    pub code_challenge: String,
    pub code_challenge_method: String,
    pub state: String,
    pub resource: String,
    pub scope: String,
}

/// Waits for the person's consent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub id: Uuid,
    pub client_id: String,
    pub redirect_uri: String,
    pub code_challenge: String,
    pub state: String,
    pub resource: String,
    pub scope: String,
    pub expires_at: Time,
}

impl Request {
    /// Checks the rest of an authorization request. Its errors go back to the
    /// client's `redirect` URI.
    pub fn new(
        id: Uuid,
        client: &Client,
        redirect: &str,
        p: &AuthorizeParams,
        resource: &str,
        now: Time,
    ) -> Result<Request, Error> {
        if p.response_type != "code" {
            return Err(error(
                "unsupported_response_type",
                "only response_type=code is supported",
            ));
        }
        if p.code_challenge_method != "S256" || !(43..=128).contains(&p.code_challenge.len()) {
            return Err(error(
                "invalid_request",
                "PKCE with code_challenge_method=S256 is required",
            ));
        }
        if !p.resource.is_empty() && p.resource.trim_end_matches('/') != resource {
            return Err(error(
                "invalid_target",
                format!("the only resource here is {resource}"),
            ));
        }
        if p.state.len() > MAX_STATE {
            return Err(error("invalid_request", "state is too long"));
        }
        if p.scope.split_whitespace().any(|s| s != SCOPE) {
            return Err(error("invalid_scope", format!("the only scope is {SCOPE}")));
        }
        Ok(Request {
            id,
            client_id: client.id.clone(),
            redirect_uri: redirect.into(),
            code_challenge: p.code_challenge.clone(),
            state: p.state.clone(),
            resource: resource.into(),
            scope: SCOPE.into(),
            expires_at: now + REQUEST_TTL,
        })
    }

    /// Whether the person took too long for it.
    pub fn expired(&self, now: Time) -> bool {
        now >= self.expires_at
    }

    /// Where the browser goes back to, so that the person sees who asks: a host
    /// with its port, or the scheme of an app such as "com.example.app:".
    pub fn redirect_host(&self) -> String {
        host(&self.redirect_uri)
    }

    /// Issues a code for a granted request.
    pub fn code(&self, hash: Vec<u8>, connection_id: Uuid, now: Time) -> Code {
        Code {
            hash,
            connection_id,
            client_id: self.client_id.clone(),
            redirect_uri: self.redirect_uri.clone(),
            code_challenge: self.code_challenge.clone(),
            resource: self.resource.clone(),
            expires_at: now + CODE_TTL,
        }
    }
}

/// An authorization code, stored by its hash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Code {
    pub hash: Vec<u8>,
    pub connection_id: Uuid,
    pub client_id: String,
    pub redirect_uri: String,
    pub code_challenge: String,
    pub resource: String,
    pub expires_at: Time,
}

pub(super) fn bad_code() -> Error {
    invalid_grant("the authorization code is invalid, expired or used")
}

pub(super) fn bad_refresh() -> Error {
    invalid_grant("the refresh token is invalid, expired or used")
}

fn invalid_grant(why: &str) -> Error {
    error("invalid_grant", why)
}

impl Code {
    /// Checks a code against the token request. A code is taken from the store
    /// before this runs, so it works once whatever the outcome.
    pub fn redeem(
        &self,
        client_id: &str,
        redirect_uri: &str,
        verifier: &str,
        now: Time,
    ) -> Result<(), Error> {
        if now >= self.expires_at || client_id != self.client_id {
            return Err(bad_code());
        }
        if !redirect_uri.is_empty() && redirect_uri != self.redirect_uri {
            return Err(invalid_grant(
                "redirect_uri differs from the authorization request",
            ));
        }
        if !(43..=128).contains(&verifier.len()) {
            return Err(invalid_grant("code_verifier is missing or malformed"));
        }
        let challenge = BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(verifier));
        if !same(challenge.as_bytes(), self.code_challenge.as_bytes()) {
            return Err(invalid_grant(
                "code_verifier does not match the code_challenge",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind {
    Access,
    Refresh,
}

/// Stored by its hash. Tokens of one family descend from the same authorization
/// code; when a used refresh token comes back, the whole family is revoked
/// (OAuth 2.1 §4.3.1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub hash: Vec<u8>,
    pub connection_id: Uuid,
    pub kind: TokenKind,
    pub family: Uuid,
    pub expires_at: Time,
    pub used_at: Option<Time>,
}

impl Token {
    /// The stored side of a pair, from the hashes of both.
    pub fn pair(
        access: Vec<u8>,
        refresh: Vec<u8>,
        connection_id: Uuid,
        family: Uuid,
        now: Time,
    ) -> [Token; 2] {
        let token = |hash, kind, ttl| Token {
            hash,
            connection_id,
            kind,
            family,
            expires_at: now + ttl,
            used_at: None,
        };
        [
            token(access, TokenKind::Access, ACCESS_TTL),
            token(refresh, TokenKind::Refresh, REFRESH_TTL),
        ]
    }

    /// Whether it is a refresh token that was already exchanged: somebody else
    /// may have it.
    pub fn reused(&self) -> bool {
        self.kind == TokenKind::Refresh && self.used_at.is_some()
    }

    /// Checks a refresh token before it is exchanged.
    pub fn use_refresh(&self, now: Time) -> Result<(), Error> {
        match self.kind == TokenKind::Refresh && now < self.expires_at && self.used_at.is_none() {
            true => Ok(()),
            false => Err(bad_refresh()),
        }
    }

    /// Whether it is an access token that may be used.
    pub fn valid(&self, now: Time) -> bool {
        self.kind == TokenKind::Access && now < self.expires_at
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::oauth::Registration;

    const NOW: Time = Time::UNIX_EPOCH;
    const SECOND: Duration = Duration::SECOND;
    const REDIRECT: &str = "https://app.example.test/cb";
    const RESOURCE: &str = "https://mail.example.org/mcp";

    #[test]
    fn request_and_code() {
        let r = Registration {
            redirect_uris: vec![REDIRECT.into()],
            ..Default::default()
        };
        let client = Client::new("cid".into(), r, None, NOW).unwrap();
        let verifier = "v".repeat(50);
        let good = AuthorizeParams {
            response_type: "code".into(),
            code_challenge: BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(&verifier)),
            code_challenge_method: "S256".into(),
            state: "s".into(),
            resource: format!("{RESOURCE}/"),
            scope: " mail mail".into(),
            ..Default::default()
        };
        let new =
            |p: &AuthorizeParams| Request::new(Uuid::nil(), &client, REDIRECT, p, RESOURCE, NOW);
        let refused = |change: fn(&mut AuthorizeParams), code| {
            let mut p = good.clone();
            change(&mut p);
            assert_eq!(new(&p).unwrap_err().code, code);
        };
        refused(
            |p| p.code_challenge_method = "plain".into(),
            "invalid_request",
        );
        refused(|p| p.code_challenge.clear(), "invalid_request");
        refused(|p| p.state = "s".repeat(501), "invalid_request");
        refused(
            |p| p.response_type = "token".into(),
            "unsupported_response_type",
        );
        refused(
            |p| p.resource = "https://x.test/mcp".into(),
            "invalid_target",
        );
        refused(|p| p.scope = "mail admin".into(), "invalid_scope");

        let r = new(&good).unwrap();
        assert_eq!((r.resource.as_str(), r.scope.as_str()), (RESOURCE, "mail"));
        assert!(!r.expired(NOW + REQUEST_TTL - SECOND) && r.expired(NOW + REQUEST_TTL));

        let code = r.code(vec![1], Uuid::nil(), NOW);
        let (soon, late) = (NOW + CODE_TTL - SECOND, NOW + CODE_TTL);
        for (client, redirect, verifier, now, ok) in [
            ("cid", REDIRECT, verifier.as_str(), soon, true),
            ("cid", "", &verifier, soon, true),
            ("cid", "", &"w".repeat(50), soon, false),
            ("cid", "", "short", soon, false),
            ("cid", "https://app.example.test/x", &verifier, soon, false),
            ("other", "", &verifier, soon, false),
            ("cid", "", &verifier, late, false),
        ] {
            let done = code.redeem(client, redirect, verifier, now);
            assert_eq!(done.is_ok(), ok, "{client} {redirect} {verifier}: {done:?}");
            assert!(done.is_ok() || done.unwrap_err().code == "invalid_grant");
        }
    }

    #[test]
    fn tokens() {
        let id = Uuid::nil();
        let [access, mut refresh] = Token::pair(vec![1], vec![2], id, id, NOW);
        assert!(access.valid(NOW + ACCESS_TTL - SECOND) && !access.valid(NOW + ACCESS_TTL));
        assert!(!refresh.valid(NOW) && access.use_refresh(NOW).is_err());
        assert!(refresh.use_refresh(NOW + REFRESH_TTL - SECOND).is_ok());
        assert!(refresh.use_refresh(NOW + REFRESH_TTL).is_err() && !refresh.reused());
        refresh.used_at = Some(NOW);
        assert!(refresh.reused() && refresh.use_refresh(NOW).is_err());
    }
}
