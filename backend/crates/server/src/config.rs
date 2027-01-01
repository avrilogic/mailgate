//! Reads the settings from the environment; docu/configuration.md describes
//! them.

use mailgate_core::kernel::{Error, Kind, Result, refusal};
use url::Url;

/// Every setting.
#[derive(Clone)]
pub struct Config {
    pub database_url: String,
    pub addr: String,
    pub cookie_secure: bool,
    pub trust_proxy: bool,
    /// Where users and agents reach mailgate, without a slash at the end. OAuth
    /// issuer and MCP resource are derived from it.
    pub public_url: String,
    /// The 32 bytes that seal mailbox passwords: raw in a file, or base64 in
    /// the variable.
    pub secret_key: Secret,
    /// The ports mailbox servers may use.
    pub mail_ports: Vec<u16>,
    /// Lets mailboxes use servers in private networks.
    pub mail_allow_private: bool,
    /// The largest file on a draft, unless an admin sets another one in the web
    /// app.
    pub max_attachment_mb: i32,
    /// A folder for files that go out as a download link; empty if there are
    /// none.
    pub files_dir: String,
    /// Lets anybody sign up without an invitation.
    pub open_sign_up: bool,
    /// These two turn on Google sign-in.
    pub google_client_id: String,
    pub google_secret: Secret,
    /// They turn on Web Push; the subject is the operator's contact for the
    /// push services (mailto: or https:).
    pub vapid_keys: Secret,
    pub vapid_subject: String,
    /// Holds the operator's Markdown pages (imprint, privacy).
    pub pages_dir: String,
    /// These two turn on the report button.
    pub postgate_url: String,
    pub postgate_key: Secret,
    pub upstream: Upstream,
}

/// Reports to the author of mailgate (an outpost), off unless the operator
/// turns them on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Upstream {
    pub reports: bool,
    pub reporters: String,
    pub info: String,
    pub contact: String,
    pub url: String,
    pub app_key: String,
}

/// The author's outpost. The app key is not a secret: it names mailgate there.
const UPSTREAM_URL: &str = "https://postgate.jeanavril.com";
const UPSTREAM_APP_KEY: &str = "pgo_mailgate_9a91ba013a259cd5545b5a05";

/// Many mail servers take 20 to 25 MB per message, and a file grows by a third
/// in it.
const ATTACHMENT_MB: i32 = 15;

const DEFAULT_ADDR: &str = ":8840";

fn invalid(msg: impl Into<String>) -> Error {
    refusal(Kind::Invalid, msg)
}

/// Comes from a variable or from a file it names (`NAME_FILE`): files suit
/// Docker secrets, variables suit env files.
#[derive(Clone)]
pub struct Secret {
    name: &'static str,
    value: String,
    file: String,
}

impl Secret {
    /// Whether it was given.
    pub fn is_set(&self) -> bool {
        !self.value.is_empty() || !self.file.is_empty()
    }

    pub fn from_file(&self) -> bool {
        !self.file.is_empty()
    }

    /// The value, or the file's content if a file is named.
    pub fn read(&self) -> Result<Vec<u8>> {
        if !self.from_file() {
            return Ok(self.value.clone().into_bytes());
        }
        std::fs::read(&self.file).map_err(|e| invalid(format!("read {}_FILE: {e}", self.name)))
    }

    /// The value as text, without what an editor adds around it.
    pub fn read_text(&self) -> Result<String> {
        let text = String::from_utf8(self.read()?);
        let text = text.map_err(|_| invalid(format!("{} is not text", self.name)))?;
        Ok(text.trim().to_owned())
    }
}

/// The address to listen on; without a host it is every one of the machine.
pub fn addr(get: impl Fn(&str) -> Option<String>) -> String {
    let given = get("MAILGATE_ADDR").filter(|addr| !addr.is_empty());
    given.unwrap_or_else(|| DEFAULT_ADDR.to_owned())
}

impl Config {
    /// Reads the process environment.
    pub fn from_env() -> Result<Config> {
        Config::load(|name| std::env::var(name).ok())
    }

    /// Reads MAILGATE_* variables through `get`.
    pub fn load(get: impl Fn(&str) -> Option<String>) -> Result<Config> {
        let raw = |name: &str| get(name).unwrap_or_default();
        let text = |name: &str| raw(name).trim().to_owned();
        let or = |name: &str, default: &str| match text(name) {
            none if none.is_empty() => default.to_owned(),
            given => given,
        };
        let secret = |name: &'static str| Secret {
            name,
            value: raw(name),
            file: raw(&format!("{name}_FILE")),
        };
        let boolean = |name: &str, default: bool| match raw(name).as_str() {
            "" => Ok(default),
            "1" | "t" | "T" | "true" | "TRUE" | "True" => Ok(true),
            "0" | "f" | "F" | "false" | "FALSE" | "False" => Ok(false),
            v => Err(invalid(format!("{name} must be true or false, not {v:?}"))),
        };
        let required = |name: &str, example: &str| match raw(name) {
            none if none.is_empty() => Err(invalid(format!("{name} is missing{example}"))),
            given => Ok(given),
        };

        let database_url = required("MAILGATE_DATABASE_URL", "")?;
        let secret_key = secret("MAILGATE_SECRET_KEY");
        if !secret_key.is_set() {
            return Err(invalid(
                "MAILGATE_SECRET_KEY_FILE (a file with 32 random bytes) or MAILGATE_SECRET_KEY (them in base64) is missing",
            ));
        }
        let public_url = required("MAILGATE_PUBLIC_URL", ", e.g. https://mailgate.example.com")?;
        let public_url = public_url.trim_end_matches('/').to_owned();
        let good = Url::parse(&public_url).is_ok_and(|u| {
            matches!(u.scheme(), "http" | "https") && u.has_host() && u.path() == "/"
        });
        if !good {
            return Err(invalid(format!(
                "MAILGATE_PUBLIC_URL must be an http or https address without a path, not {public_url:?}"
            )));
        }

        let google_client_id = text("MAILGATE_GOOGLE_CLIENT_ID");
        let google_secret = secret("MAILGATE_GOOGLE_CLIENT_SECRET");
        let postgate_url = text("MAILGATE_POSTGATE_URL");
        let postgate_key = secret("MAILGATE_POSTGATE_KEY");
        for (given, other, names) in [
            (
                &google_client_id,
                &google_secret,
                "MAILGATE_GOOGLE_CLIENT_ID and MAILGATE_GOOGLE_CLIENT_SECRET(_FILE)",
            ),
            (
                &postgate_url,
                &postgate_key,
                "MAILGATE_POSTGATE_URL and MAILGATE_POSTGATE_KEY(_FILE)",
            ),
        ] {
            if given.is_empty() == other.is_set() {
                return Err(invalid(format!("set both {names}, or neither")));
            }
        }

        let upstream = Upstream {
            reports: boolean("MAILGATE_UPSTREAM_REPORTS", false)?,
            reporters: or("MAILGATE_UPSTREAM_REPORTERS", "admins"),
            info: or("MAILGATE_UPSTREAM_INFO", "version"),
            contact: text("MAILGATE_UPSTREAM_CONTACT"),
            url: or("MAILGATE_UPSTREAM_URL", UPSTREAM_URL),
            app_key: or("MAILGATE_UPSTREAM_APP_KEY", UPSTREAM_APP_KEY),
        };
        if !["guests", "users", "admins"].contains(&upstream.reporters.as_str()) {
            return Err(invalid(format!(
                "MAILGATE_UPSTREAM_REPORTERS must be guests, users or admins, not {:?}",
                upstream.reporters
            )));
        }

        let max_attachment_mb = match text("MAILGATE_MAX_ATTACHMENT_MB").as_str() {
            "" => ATTACHMENT_MB,
            v => v.parse().map_err(|_| {
                let must = "must be a whole number";
                invalid(format!("MAILGATE_MAX_ATTACHMENT_MB {must}, not {v:?}"))
            })?,
        };
        let mail_ports = or("MAILGATE_MAIL_PORTS", "143,465,587,993");
        let ports = mail_ports.split(',').map(|p| p.trim().parse::<u16>().ok());
        let ports = ports.map(|p| p.filter(|p| *p != 0)).collect();
        let Some(ports) = ports else {
            return Err(invalid(format!(
                "MAILGATE_MAIL_PORTS must be port numbers separated by commas, not {mail_ports:?}"
            )));
        };

        Ok(Config {
            database_url,
            addr: addr(&get),
            cookie_secure: boolean("MAILGATE_COOKIE_SECURE", true)?,
            trust_proxy: boolean("MAILGATE_TRUST_PROXY", false)?,
            secret_key,
            mail_ports: ports,
            mail_allow_private: boolean("MAILGATE_MAIL_ALLOW_PRIVATE", false)?,
            max_attachment_mb,
            files_dir: raw("MAILGATE_FILES_DIR"),
            open_sign_up: boolean("MAILGATE_OPEN_SIGNUP", false)?,
            google_client_id,
            google_secret,
            vapid_keys: secret("MAILGATE_VAPID_KEYS"),
            vapid_subject: or("MAILGATE_VAPID_SUBJECT", &public_url),
            pages_dir: raw("MAILGATE_PAGES_DIR"),
            postgate_url,
            postgate_key,
            upstream,
            public_url,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NEEDED: [(&str, &str); 3] = [
        ("MAILGATE_DATABASE_URL", "postgres://x"),
        ("MAILGATE_SECRET_KEY_FILE", "/run/key"),
        ("MAILGATE_PUBLIC_URL", "https://mail.example.test/"),
    ];

    fn load(env: &[(&str, &str)]) -> Result<Config> {
        Config::load(|name| {
            let found = env.iter().rfind(|(n, _)| *n == name);
            found.map(|(_, v)| (*v).to_owned())
        })
    }

    #[test]
    fn settings() {
        for n in 0..NEEDED.len() {
            assert!(load(&NEEDED[..n]).is_err(), "{} is required", NEEDED[n].0);
        }
        let c = load(&NEEDED).unwrap();
        assert_eq!(c.addr, ":8840");
        assert_eq!(c.public_url, "https://mail.example.test");
        assert_eq!(c.vapid_subject, c.public_url);
        assert!(c.cookie_secure && !c.trust_proxy && !c.mail_allow_private && !c.open_sign_up);
        assert!(c.secret_key.from_file() && !c.vapid_keys.is_set());
        assert_eq!(c.mail_ports, [143, 465, 587, 993]);
        assert_eq!(c.max_attachment_mb, 15);
        let upstream = Upstream {
            reports: false,
            reporters: "admins".into(),
            info: "version".into(),
            contact: String::new(),
            url: UPSTREAM_URL.into(),
            app_key: UPSTREAM_APP_KEY.into(),
        };
        assert_eq!(c.upstream, upstream);

        let own = [
            ("MAILGATE_MAIL_PORTS", "993, 2525"),
            ("MAILGATE_COOKIE_SECURE", "false"),
            ("MAILGATE_MAIL_ALLOW_PRIVATE", "true"),
            ("MAILGATE_MAX_ATTACHMENT_MB", "40"),
            ("MAILGATE_UPSTREAM_INFO", "version,platform"),
            ("MAILGATE_UPSTREAM_REPORTERS", "users"),
        ];
        let c = load(&[&NEEDED[..], &own].concat()).unwrap();
        assert!(!c.cookie_secure && c.mail_allow_private);
        assert_eq!(c.mail_ports, [993, 2525]);
        assert_eq!(c.max_attachment_mb, 40);
        assert_eq!(c.upstream.info, "version,platform");
        assert_eq!(c.upstream.reporters, "users");
    }

    #[test]
    fn wrong_values_are_refused_not_ignored() {
        for wrong in [
            ("MAILGATE_COOKIE_SECURE", "maybe"),
            ("MAILGATE_MAIL_PORTS", "993,x"),
            ("MAILGATE_MAIL_PORTS", "0"),
            ("MAILGATE_PUBLIC_URL", "https://mail.example.test/app"),
            ("MAILGATE_PUBLIC_URL", "mail.example.test"),
            ("MAILGATE_MAX_ATTACHMENT_MB", "25 MB"),
            ("MAILGATE_UPSTREAM_REPORTERS", "all"),
            ("MAILGATE_GOOGLE_CLIENT_ID", "without its secret"),
            ("MAILGATE_POSTGATE_KEY", "without its address"),
        ] {
            let c = load(&[&NEEDED[..], &[wrong]].concat());
            assert!(c.is_err(), "{wrong:?}");
        }
    }
}
