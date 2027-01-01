//! Clients and the addresses they may be sent back to.

use url::Url;

use crate::kernel::{self, Kind, Time, refusal};

use super::{Error, error};

/// How a client may prove at the token endpoint who it is.
pub const AUTH_METHODS: [&str; 3] = [AUTH_NONE, "client_secret_post", AUTH_BASIC];
/// A public client has no secret: PKCE carries the proof.
pub const AUTH_NONE: &str = "none";
const AUTH_BASIC: &str = "client_secret_basic";

pub(super) const MAX_NAME: usize = 100;
const MAX_REDIRECTS: usize = 10;
const MAX_URI: usize = 500;

/// A registered client.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Client {
    pub id: String,
    pub name: String,
    pub redirect_uris: Vec<String>,
    /// None for a public client.
    pub secret_hash: Option<Vec<u8>>,
    /// One of [`AUTH_METHODS`].
    pub auth_method: String,
    pub created_at: Time,
}

/// What a client asks for.
#[derive(Clone, Debug, Default)]
pub struct Registration {
    pub name: String,
    pub redirect_uris: Vec<String>,
    /// Empty for the usual one, client_secret_basic.
    pub auth_method: String,
    pub grant_types: Vec<String>,
    pub response_types: Vec<String>,
}

impl Client {
    /// Checks a registration.
    pub fn new(
        id: String,
        r: Registration,
        secret_hash: Option<Vec<u8>>,
        now: Time,
    ) -> Result<Client, Error> {
        let invalid = |why: String| Err(error("invalid_client_metadata", why));
        let auth_method = match r.auth_method.as_str() {
            "" => AUTH_BASIC.into(),
            _ => r.auth_method,
        };
        if !AUTH_METHODS.contains(&auth_method.as_str()) {
            return invalid(
                "token_endpoint_auth_method must be none, client_secret_post or \
                 client_secret_basic"
                    .into(),
            );
        }
        let known = |g: &&String| matches!(g.as_str(), "authorization_code" | "refresh_token");
        if let Some(g) = r.grant_types.iter().find(|g| !known(g)) {
            return invalid(format!("grant type {g:?} is not supported"));
        }
        if let Some(t) = r.response_types.iter().find(|t| *t != "code") {
            return invalid(format!("response type {t:?} is not supported"));
        }
        if !(1..=MAX_REDIRECTS).contains(&r.redirect_uris.len()) {
            return Err(error(
                "invalid_redirect_uri",
                format!("give 1 to {MAX_REDIRECTS} redirect URIs"),
            ));
        }
        r.redirect_uris.iter().try_for_each(|u| check_redirect(u))?;
        let name = match r.name.trim() {
            "" => "Unnamed client".into(),
            name => name.chars().take(MAX_NAME).collect(),
        };
        Ok(Client {
            id,
            name,
            redirect_uris: r.redirect_uris,
            secret_hash: secret_hash.filter(|_| auth_method != AUTH_NONE),
            auth_method,
            created_at: now,
        })
    }

    /// Whether the client may be sent there: to what it registered, and on the
    /// same machine at any port (RFC 8252 §7.3).
    pub fn redirect_allowed(&self, uri: &str) -> bool {
        fn here(uri: &str) -> Option<(&'static str, &str)> {
            let a = Address::read(uri).filter(|a| a.scheme == "http")?;
            Some((a.loopback()?, a.path))
        }
        let asked = here(uri);
        let mut registered = self.redirect_uris.iter();
        registered.any(|r| r == uri || (asked.is_some() && here(r) == asked))
    }

    /// Decides where the answer to an authorization request goes. Without an
    /// allowed redirect URI there is nowhere safe: the person is told instead
    /// (RFC 6749 §4.1.2.1).
    pub fn redirect<'a>(&'a self, asked: &'a str) -> kernel::Result<&'a str> {
        match self.redirect_uris.as_slice() {
            [only] if asked.is_empty() => Ok(only),
            _ if self.redirect_allowed(asked) => Ok(asked),
            _ => Err(refusal(
                Kind::Invalid,
                format!("the redirect URI {asked:?} is not registered for this client"),
            )),
        }
    }

    /// Checks the client's secret by its hash; none if it gave no secret.
    pub fn authenticate(&self, hash: Option<&[u8]>) -> Result<(), Error> {
        let proven = match (&self.secret_hash, hash) {
            _ if self.auth_method == AUTH_NONE => true,
            (Some(secret), Some(hash)) => same(secret, hash),
            _ => false,
        };
        match proven {
            true => Ok(()),
            false => Err(error("invalid_client", "client authentication failed")),
        }
    }
}

/// Compares secrets without telling by the time it takes how much is right.
pub(super) fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |d, (a, b)| d | (a ^ b)) == 0
}

/// An address as it is written. `Url` mends what it reads, as browsers do. What
/// needs mending is refused here, or the browser could go somewhere else than
/// where these checks looked.
struct Address<'a> {
    scheme: String,
    /// With its port.
    host: &'a str,
    path: &'a str,
}

impl<'a> Address<'a> {
    fn read(uri: &'a str) -> Option<Address<'a>> {
        let scheme = Url::parse(uri).ok()?.scheme().to_owned();
        let (written, rest) = uri.split_once(':')?;
        let rest = &rest[..rest.find(['?', '#']).unwrap_or(rest.len())];
        let (host, path) = match rest.strip_prefix("//") {
            Some(rest) => rest.split_at(rest.find('/').unwrap_or(rest.len())),
            None => ("", rest),
        };
        let host = host.rsplit_once('@').map_or(host, |(_, host)| host);
        let mended = !written.eq_ignore_ascii_case(&scheme)
            || uri.contains(|c: char| c.is_ascii_control() || c == '\\')
            || host.contains('%');
        (!mended).then_some(Address { scheme, host, path })
    }

    /// Which name of the person's own machine it has, if it has one.
    fn loopback(&self) -> Option<&'static str> {
        let mut names = ["localhost", "127.0.0.1", "[::1]"].into_iter();
        names.find(|name| {
            let port = self.host.strip_prefix(name);
            port.is_some_and(|p| p.is_empty() || p.starts_with(':'))
        })
    }
}

/// Allows https, http on the same machine, and the private schemes of native
/// apps (RFC 8252); never fragments.
fn check_redirect(uri: &str) -> Result<(), Error> {
    let invalid = |why: String| Err(error("invalid_redirect_uri", why));
    let fragment = uri.split_once('#').is_some_and(|(_, f)| !f.is_empty());
    let Some(a) = Address::read(uri).filter(|_| uri.len() <= MAX_URI && !fragment) else {
        return invalid(format!("{uri:?} is not a valid redirect URI"));
    };
    match a.scheme.as_str() {
        "https" if a.host.is_empty() => invalid(format!("{uri:?} has no host")),
        "http" if a.loopback().is_none() => invalid(format!(
            "plain http is allowed for localhost only, not {uri:?}"
        )),
        "https" | "http" => Ok(()),
        s @ ("javascript" | "data" | "file" | "vbscript") => {
            invalid(format!("scheme {s:?} is not allowed"))
        }
        s if !s.contains('.') => invalid(format!(
            "a custom scheme must be a reverse domain name such as com.example.app, not {s:?}"
        )),
        _ => Ok(()),
    }
}

/// Where the browser goes back to, as a person reads it: the host, or the
/// scheme of an app.
pub(super) fn host(uri: &str) -> String {
    match Address::read(uri) {
        Some(a) if a.host.is_empty() => a.scheme + ":",
        Some(a) => a.host.into(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client(uris: &[&str], more: Registration) -> Result<Client, Error> {
        let redirect_uris = uris.iter().map(|u| u.to_string()).collect();
        let r = Registration {
            redirect_uris,
            ..more
        };
        Client::new("id".into(), r, Some(vec![1]), Time::UNIX_EPOCH)
    }

    #[test]
    fn registration() {
        let public = Registration {
            name: " App ".into(),
            auth_method: AUTH_NONE.into(),
            ..Default::default()
        };
        let uris = [
            "https://app.example.test/cb",
            "http://localhost:33418/callback",
            "http://[::1]/cb",
            "com.example.app:/cb",
        ];
        let c = client(&uris, public).unwrap();
        assert_eq!((c.name.as_str(), &c.secret_hash), ("App", &None));
        assert!(c.authenticate(None).is_ok());

        let c = client(&uris[..1], Registration::default()).unwrap();
        assert_eq!(c.auth_method, "client_secret_basic");
        assert!(c.authenticate(Some(&[1])).is_ok());
        for wrong in [None, Some(&[2][..]), Some(&[])] {
            assert_eq!(c.authenticate(wrong).unwrap_err().code, "invalid_client");
        }

        for bad in [
            "http://example.com/cb",
            "http://localhost.example.com/cb",
            "http://localhost@example.com/cb",
            "http://example.com\\@localhost/cb",
            "http:localhost/cb",
            "javascript:alert(1)",
            "https://x.test/cb#f",
            "https:x.test/cb",
            "https:///x.test/cb",
            " https://x.test/cb",
            "https://x.te\tst/cb",
            "myapp:/cb",
            "/cb",
            "",
        ] {
            let e = client(&[bad], Registration::default()).unwrap_err();
            assert_eq!(e.code, "invalid_redirect_uri", "{bad:?}");
        }
        let grant = Registration {
            grant_types: vec!["client_credentials".into()],
            ..Default::default()
        };
        assert!(client(&uris, grant).is_err());
    }

    #[test]
    fn redirects() {
        let uris = ["https://app.example.test/cb", "http://localhost:1/cb"];
        let c = client(&uris, Registration::default()).unwrap();
        for (uri, allowed) in [
            ("https://app.example.test/cb", true),
            ("https://app.example.test/other", false),
            ("https://app.example.test:444/cb", false),
            ("http://localhost:5555/cb", true),
            ("http://localhost/cb", true),
            ("http://localhost:5555/other", false),
            ("http://127.0.0.1:1/cb", false),
            ("https://localhost:5555/cb", false),
            ("http://localhost:5@example.com/cb", false),
            ("", false),
        ] {
            assert_eq!(c.redirect(uri).is_ok(), allowed, "{uri:?}");
        }
        let c = client(&uris[..1], Registration::default()).unwrap();
        assert_eq!(c.redirect("").unwrap(), uris[0], "the only one");

        for (uri, shown) in [
            ("http://127.0.0.1:9/cb", "127.0.0.1:9"),
            ("https://app.test@example.test/cb?a", "example.test"),
            ("com.example.app:/cb", "com.example.app:"),
        ] {
            assert_eq!(host(uri), shown);
        }
    }
}
