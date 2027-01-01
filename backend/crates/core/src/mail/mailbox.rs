//! Mailboxes with their send levels.

use crate::address;
use crate::kernel::{Kind, Result, Time, Uuid, refusal};

/// How a connection to a mail server is encrypted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Security {
    /// Nobody said it, which no server may be saved with.
    #[default]
    Unset,
    /// From the first byte (IMAP 993, SMTP 465).
    Tls,
    /// Upgrades a plain connection (IMAP 143, SMTP 587). Without the upgrade
    /// mailgate does not log in.
    StartTls,
}

/// A word for each value, as the database and the agents know them.
macro_rules! words {
    ($type:ident { $($value:ident = $word:literal,)* }) => {
        impl $type {
            pub const ALL: &'static [$type] = &[$($type::$value),*];

            pub fn as_str(self) -> &'static str {
                match self { $($type::$value => $word,)* }
            }

            pub fn parse(word: &str) -> Option<$type> {
                match word { $($word => Some($type::$value),)* _ => None }
            }
        }

        impl std::fmt::Display for $type {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}
pub(super) use words;

words!(Security {
    Unset = "",
    Tls = "tls",
    StartTls = "starttls",
});

/// How far an agent may go with a mailbox.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Level {
    /// Read only.
    Read,
    /// Read and write drafts; nothing is sent.
    Drafts,
    /// Drafts are sent after the owner approved them.
    #[default]
    Approve,
    /// Sent directly if every recipient is on the allowlist, otherwise as
    /// `Approve`.
    Allowlist,
    /// Every draft is sent at once, without approval, up to the daily limit.
    Direct,
}

words!(Level {
    Read = "read",
    Drafts = "drafts",
    Approve = "approve",
    Allowlist = "allowlist",
    Direct = "direct",
});

/// Who files a sent message in the Sent folder.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SentCopy {
    /// mailgate puts the copy there.
    #[default]
    Append,
    /// The server does it itself (Gmail, some others).
    Server,
}

words!(SentCopy {
    Append = "append",
    Server = "server",
});

const MAX_DAILY_LIMIT: i32 = 1000;
const MAX_NAME: usize = 60;
const MAX_HOST: usize = 253;
const MAX_ALLOWLIST: usize = 200;

/// One mail server of a mailbox.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Server {
    pub host: String,
    pub port: i32,
    pub security: Security,
}

impl Server {
    fn clean(mut self, what: &str) -> Result<Server> {
        let invalid = |msg: String| Err(refusal(Kind::Invalid, msg));
        self.host = self.host.trim().to_lowercase();
        if self.host.is_empty()
            || self.host.len() > MAX_HOST
            || self.host.contains([' ', '/', ':', '@'])
        {
            return invalid(format!(
                "the {what} server needs a host name such as mail.example.com"
            ));
        }
        if !(1..=65535).contains(&self.port) {
            return invalid(format!("the {what} port must be 1 to 65535"));
        }
        if self.security == Security::Unset {
            return invalid(format!("the {what} security must be tls or starttls"));
        }
        Ok(self)
    }
}

/// What the owner chooses for a mailbox.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    pub name: String,
    pub address: String,
    pub username: String,
    pub imap: Server,
    pub smtp: Server,
    pub level: Level,
    /// Addresses ("a@example.com") and domains ("@example.com").
    pub allowlist: Vec<String>,
    pub sent_copy: SentCopy,
    /// Caps how many drafts go out without approval in 24 hours (allowlist and
    /// direct); beyond it they wait for the owner. 0: no cap.
    pub daily_limit: i32,
    /// These two are found when the mailbox is checked; the owner may change
    /// them.
    pub drafts_folder: String,
    pub sent_folder: String,
}

impl Settings {
    pub(super) fn clean(mut self) -> Result<Settings> {
        let invalid = |msg: String| Err(refusal(Kind::Invalid, msg));
        self.name = self.name.trim().to_owned();
        if !(1..=MAX_NAME).contains(&self.name.chars().count()) {
            return invalid(format!("the name must have 1 to {MAX_NAME} characters"));
        }
        self.address = address(&self.address)?;
        self.username = self.username.trim().to_owned();
        if self.username.is_empty() {
            self.username = self.address.clone();
        }
        self.imap = self.imap.clean("IMAP")?;
        self.smtp = self.smtp.clean("SMTP")?;
        if !(0..=MAX_DAILY_LIMIT).contains(&self.daily_limit) {
            return invalid(format!(
                "the daily limit must be 0 (none) to {MAX_DAILY_LIMIT}"
            ));
        }
        if self.allowlist.len() > MAX_ALLOWLIST {
            return invalid(format!(
                "the allowlist may have at most {MAX_ALLOWLIST} entries"
            ));
        }
        let mut list = Vec::with_capacity(self.allowlist.len());
        for entry in &self.allowlist {
            let mut e = entry.trim().to_lowercase();
            if e.is_empty() {
                continue;
            }
            if e.starts_with('@') {
                if e.len() < 4 || !e.contains('.') || e.matches('@').count() > 1 {
                    return invalid(format!("{e:?} is not a domain; write it as @example.com"));
                }
            } else {
                e = address(&e)?;
            }
            if !list.contains(&e) {
                list.push(e);
            }
        }
        self.allowlist = list;
        self.drafts_folder = self.drafts_folder.trim().to_owned();
        self.sent_folder = self.sent_folder.trim().to_owned();
        Ok(self)
    }
}

/// Checks one e-mail address and returns it in lower case without a display
/// name.
pub fn address(s: &str) -> Result<String> {
    match address::parse(s.trim()) {
        Some(found) => Ok(found.to_lowercase()),
        None => Err(refusal(
            Kind::Invalid,
            format!("{s:?} is not an e-mail address"),
        )),
    }
}

/// A mailbox as it is stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MailboxData {
    pub id: Uuid,
    pub account_id: Uuid,
    pub version: i64,
    pub settings: Settings,
    /// The sealed app password; only the vault opens it.
    pub secret: Vec<u8>,
    pub checked_at: Option<Time>,
    pub check_error: String,
    pub created_at: Time,
    pub updated_at: Time,
}

/// The aggregate.
#[derive(Clone, Debug)]
pub struct Mailbox(MailboxData);

/// The special folders a check found; empty if none.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Folders {
    pub drafts: String,
    pub sent: String,
}

/// What happens to a draft that is to be sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// The owner must approve it first.
    NeedsApproval,
    /// The level lets it go without approval.
    SendNow,
}

impl Mailbox {
    /// Rebuilds a stored mailbox; only stores call it.
    pub fn restore(d: MailboxData) -> Mailbox {
        Mailbox(d)
    }

    pub fn data(&self) -> &MailboxData {
        &self.0
    }

    /// Makes a mailbox. The caller has checked the login and sealed the
    /// password.
    pub fn new(
        id: Uuid,
        owner: Uuid,
        s: Settings,
        secret: Vec<u8>,
        found: &Folders,
        now: Time,
    ) -> Result<Mailbox> {
        let mut m = Mailbox(MailboxData {
            id,
            account_id: owner,
            version: 1,
            settings: s.clean()?,
            secret,
            checked_at: None,
            check_error: String::new(),
            created_at: now,
            updated_at: now,
        });
        m.checked(found, now);
        Ok(m)
    }

    /// Whether new settings change how mailgate logs in, so that they must be
    /// tried before they are saved.
    pub fn needs_check(&self, s: &Settings, new_password: bool) -> bool {
        let Ok(s) = s.clone().clean() else {
            return false; // `change` refuses it anyway
        };
        let old = &self.0.settings;
        new_password || s.username != old.username || s.imap != old.imap || s.smtp != old.smtp
    }

    /// Replaces the settings; `secret` is none to keep the password.
    pub fn change(&mut self, s: Settings, secret: Option<Vec<u8>>, now: Time) -> Result<()> {
        let mut s = s.clean()?;
        let old = &self.0.settings;
        if s.drafts_folder.is_empty() {
            s.drafts_folder.clone_from(&old.drafts_folder);
        }
        if s.sent_folder.is_empty() {
            s.sent_folder.clone_from(&old.sent_folder);
        }
        (self.0.settings, self.0.updated_at) = (s, now);
        if let Some(secret) = secret {
            self.0.secret = secret;
        }
        Ok(())
    }

    /// Notes that the login works. Folders found fill only what the owner has
    /// not set.
    pub fn checked(&mut self, found: &Folders, now: Time) {
        self.0.checked_at = Some(now);
        self.0.check_error.clear();
        let fill = |folder: &mut String, found: &str, usual: &str| {
            for name in [found, usual] {
                if folder.is_empty() {
                    name.clone_into(folder);
                }
            }
        };
        let s = &mut self.0.settings;
        fill(&mut s.drafts_folder, &found.drafts, "Drafts");
        fill(&mut s.sent_folder, &found.sent, "Sent");
    }

    fn reading_only(&self) -> Result<()> {
        let s = &self.0.settings;
        if s.level == Level::Read {
            return Err(self.allows("reading"));
        }
        Ok(())
    }

    fn allows(&self, what: &str) -> crate::kernel::Error {
        refusal(
            Kind::Forbidden,
            format!(
                "mailbox {:?} allows {what} only; the owner can change its send level in mailgate under Mailboxes",
                self.0.settings.name
            ),
        )
    }

    /// Refuses moving, marking and deleting on a read-only mailbox.
    pub fn may_organize(&self) -> Result<()> {
        self.reading_only()
    }

    /// Refuses drafts on a read-only mailbox.
    pub fn may_draft(&self) -> Result<()> {
        self.reading_only()
    }

    /// Decides about a draft to the given recipients. `sent_today` is how many
    /// drafts of this mailbox went out without approval in the last 24 hours;
    /// at the daily limit everything waits for the owner again.
    pub fn send_decision(&self, recipients: &[String], sent_today: i64) -> Result<Decision> {
        let s = &self.0.settings;
        let direct = match s.level {
            Level::Read => return Err(self.allows("reading")),
            Level::Drafts => return Err(self.allows("drafts")),
            Level::Approve => false,
            Level::Allowlist => !recipients.is_empty() && self.allowed(recipients),
            Level::Direct => !recipients.is_empty(),
        };
        if direct && (s.daily_limit == 0 || sent_today < s.daily_limit.into()) {
            return Ok(Decision::SendNow);
        }
        Ok(Decision::NeedsApproval)
    }

    fn allowed(&self, recipients: &[String]) -> bool {
        let list = &self.0.settings.allowlist;
        recipients.iter().all(|r| {
            let r = r.to_lowercase();
            let domain = r.split_once('@').map_or("", |(_, domain)| domain);
            list.contains(&r) || list.contains(&format!("@{domain}"))
        })
    }
}

#[cfg(test)]
pub(super) mod tests {
    use time::macros::datetime;

    use super::*;

    pub const NOW: Time = datetime!(2026-12-15 12:00 UTC);

    pub fn settings() -> Settings {
        let server = |host: &str, port, security| Server {
            host: host.into(),
            port,
            security,
        };
        Settings {
            name: "Work".into(),
            address: "Jean <JEAN@example.com>".into(),
            imap: server("MX.example.com", 993, Security::Tls),
            smtp: server("mx.example.com", 587, Security::StartTls),
            ..Default::default()
        }
    }

    pub fn mailbox(s: Settings) -> Result<Mailbox> {
        let (id, owner) = (Uuid::from_u128(1), Uuid::from_u128(2));
        Mailbox::new(id, owner, s, Vec::new(), &Folders::default(), NOW)
    }

    #[test]
    fn defaults() {
        let found = Folders {
            sent: "Gesendet".into(),
            ..Default::default()
        };
        let id = Uuid::from_u128(1);
        let m = Mailbox::new(id, id, settings(), b"x".to_vec(), &found, NOW).unwrap();
        let s = &m.data().settings;
        assert_eq!(s.address, "jean@example.com");
        assert_eq!(s.username, "jean@example.com");
        assert_eq!(s.imap.host, "mx.example.com");
        assert_eq!((s.level, s.sent_copy), (Level::Approve, SentCopy::Append));
        assert_eq!(s.drafts_folder, "Drafts");
        assert_eq!(s.sent_folder, "Gesendet");
    }

    #[test]
    fn refused_settings() {
        type Change = fn(&mut Settings);
        let cases: [(&str, Change); 9] = [
            ("no name", |s| s.name = " ".into()),
            ("bad address", |s| s.address = "nobody".into()),
            ("no host", |s| s.imap.host.clear()),
            ("host with path", |s| s.smtp.host = "mx/x".into()),
            ("bad port", |s| s.smtp.port = 0),
            ("bad security", |s| s.imap.security = Security::Unset),
            ("bad limit", |s| s.daily_limit = -1),
            ("bad domain", |s| s.allowlist = vec!["@x".into()]),
            ("bad entry", |s| s.allowlist = vec!["not an address".into()]),
        ];
        for (name, change) in cases {
            let mut s = settings();
            change(&mut s);
            let e = mailbox(s).unwrap_err();
            assert!(e.is(Kind::Invalid), "{name}: {e}");
        }
    }

    #[test]
    fn decisions() {
        use Decision::{NeedsApproval, SendNow};
        let mut s = settings();
        s.allowlist = ["Anna@Friends.test", "@family.test", "anna@friends.test"]
            .map(String::from)
            .to_vec();
        let mut m = mailbox(s.clone()).unwrap();
        assert_eq!(
            m.data().settings.allowlist,
            ["anna@friends.test", "@family.test"]
        );
        let (anna, mom, boss) = ("anna@friends.test", "MOM@family.test", "boss@work.test");
        for (level, to, want) in [
            (Level::Read, anna, None),
            (Level::Drafts, anna, None),
            (Level::Approve, anna, Some(NeedsApproval)),
            (Level::Allowlist, anna, Some(SendNow)),
            (Level::Allowlist, mom, Some(SendNow)),
            (Level::Allowlist, boss, Some(NeedsApproval)),
            (Level::Allowlist, "", Some(NeedsApproval)),
            (Level::Direct, anna, Some(SendNow)),
            (Level::Direct, boss, Some(SendNow)),
            (Level::Direct, "", Some(NeedsApproval)),
        ] {
            s.level = level;
            m.change(s.clone(), None, NOW).unwrap();
            let to: Vec<String> = to.split_whitespace().map(String::from).collect();
            match (m.send_decision(&to, 0), want) {
                (Ok(got), Some(want)) => assert_eq!(got, want, "{level} to {to:?}"),
                (Err(e), None) => assert!(e.is(Kind::Forbidden), "{level}: {e}"),
                (got, _) => panic!("{level} to {to:?}: {got:?}, want {want:?}"),
            }
            assert_eq!(m.may_draft().is_err(), level == Level::Read, "{level}");
        }
        // Several recipients: all must be allowed.
        s.level = Level::Allowlist;
        m.change(s, None, NOW).unwrap();
        let both = [anna.to_owned(), boss.to_owned()];
        assert_eq!(m.send_decision(&both, 0).unwrap(), NeedsApproval);
    }

    #[test]
    fn what_needs_a_check() {
        let m = mailbox(settings()).unwrap();
        let mut s = settings();
        s.name = "Renamed".into();
        s.level = Level::Drafts;
        assert!(!m.needs_check(&s, false), "a new name or level");
        assert!(m.needs_check(&s, true), "a new password");
        s.smtp.port = 465;
        assert!(m.needs_check(&s, false), "a new server");
    }
}
