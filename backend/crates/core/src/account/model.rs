//! The rules of an account.

use crate::address;
use crate::kernel::{Actor, Duration, Error, Kind, Result, Time, Uuid, refusal};

/// The shortest password a person may choose.
pub const MIN_PASSWORD: usize = 12;
const MAX_PASSWORD: usize = 200;
pub(super) const MAX_EMAIL: usize = 254;
const MAX_NAME: usize = 80;

/// How long a browser stays signed in.
pub const SESSION_LENGTH: Duration = Duration::days(30);

/// A person who can sign in, unless an admin disabled it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub id: Uuid,
    pub version: i64,
    pub email: String,
    pub name: String,
    /// Empty for an account that only signs in with Google.
    pub password_hash: String,
    pub admin: bool,
    pub created_at: Time,
    /// None while the account is active.
    pub disabled_at: Option<Time>,
}

const DISABLED: &str = "this account is disabled; ask the administrator of this mailgate";

/// Only for somebody who proved that the account is theirs. Everybody else
/// must not learn that it exists.
pub fn disabled() -> Error {
    refusal(Kind::Forbidden, DISABLED)
}

/// Whether `e` is [`disabled`].
pub fn is_disabled(e: &Error) -> bool {
    matches!(e, Error::Refusal { msg, .. } if msg == DISABLED)
}

pub(super) fn admin_only(actor: &Actor) -> Result<()> {
    match actor.admin {
        true => Ok(()),
        false => Err(refusal(Kind::Forbidden, "only an admin can do this")),
    }
}

impl Account {
    /// Whether the account may be used at all: by its person, by their agents,
    /// and for messages to their devices.
    pub fn active(&self) -> bool {
        self.disabled_at.is_none()
    }

    /// Shuts the account out. `admins` is the number of active admins, this
    /// account included if it is one: the last of them stays, or nobody could
    /// manage accounts any more.
    pub fn disable(&mut self, by: &Actor, admins: usize, now: Time) -> Result<()> {
        admin_only(by)?;
        if !self.active() {
            return Err(refusal(
                Kind::Precondition,
                "the account is already disabled",
            ));
        }
        if self.admin && admins <= 1 {
            return Err(refusal(
                Kind::Precondition,
                "this is the last account that can manage others; make another admin first",
            ));
        }
        self.disabled_at = Some(now);
        Ok(())
    }

    /// Lets a disabled account in again.
    pub fn enable(&mut self, by: &Actor) -> Result<()> {
        admin_only(by)?;
        if self.active() {
            return Err(refusal(Kind::Precondition, "the account is not disabled"));
        }
        self.disabled_at = None;
        Ok(())
    }
}

/// A signed-in browser. Only the hash of its token is stored.
#[derive(Clone, Debug)]
pub struct Session {
    pub token_hash: Vec<u8>,
    pub account_id: Uuid,
    pub created_at: Time,
    pub expires_at: Time,
}

pub(super) fn clean_email(s: &str) -> Result<String> {
    let s = s.trim().to_lowercase();
    match s.len() <= MAX_EMAIL && address::parse(&s).as_ref() == Some(&s) {
        true => Ok(s),
        false => Err(refusal(Kind::Invalid, "enter a valid e-mail address")),
    }
}

pub(super) fn clean_name(s: &str) -> Result<String> {
    let s = s.trim();
    match (1..=MAX_NAME).contains(&s.chars().count()) {
        true => Ok(s.to_owned()),
        false => Err(refusal(
            Kind::Invalid,
            format!("name must have 1 to {MAX_NAME} characters"),
        )),
    }
}

pub(super) fn check_new_password(s: &str) -> Result<()> {
    match (MIN_PASSWORD..=MAX_PASSWORD).contains(&s.chars().count()) {
        true => Ok(()),
        false => Err(refusal(
            Kind::Invalid,
            format!("password must have {MIN_PASSWORD} to {MAX_PASSWORD} characters"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;

    /// Every action in every state, by everybody.
    #[test]
    fn disabling_and_enabling() {
        const NOW: Time = datetime!(2026-01-02 03:04:05 UTC);
        const NO: Option<Kind> = Some(Kind::Precondition);
        const NEVER: Option<Kind> = Some(Kind::Forbidden);
        for (name, admin, disabled, by_admin, admins, disable, enable) in [
            ("active", false, false, true, 1, None, NO),
            ("disabled", false, true, true, 1, NO, None),
            ("one of two admins", true, false, true, 2, None, NO),
            ("the last admin", true, false, true, 1, NO, NO),
            ("a disabled admin", true, true, true, 1, NO, None),
            ("active, by a person", false, false, false, 1, NEVER, NEVER),
            ("disabled, by a person", false, true, false, 1, NEVER, NEVER),
        ] {
            let by = Actor {
                admin: by_admin,
                ..Actor::default()
            };
            let before = Account {
                id: Uuid::from_u128(1),
                version: 1,
                email: "a@example.org".into(),
                name: "A".into(),
                password_hash: String::new(),
                admin,
                created_at: NOW,
                disabled_at: disabled.then_some(NOW),
            };
            let check = |done: Result<()>, after: Account, want: Option<Kind>, active: bool| {
                assert_eq!(done.err().and_then(|e| e.kind()), want, "{name}");
                match want {
                    None => assert_eq!(after.active(), active, "{name}"),
                    Some(_) => assert_eq!(after, before, "{name}: refused, so unchanged"),
                }
            };
            let mut a = before.clone();
            check(a.disable(&by, admins, NOW), a, disable, false);
            let mut a = before.clone();
            check(a.enable(&by), a, enable, true);
        }
    }

    #[test]
    fn what_people_enter() {
        let email = |s: &str| clean_email(s).ok();
        assert_eq!(
            email(" Anna@Example.org ").as_deref(),
            Some("anna@example.org")
        );
        let long = format!("{}@example.org", "a".repeat(MAX_EMAIL));
        for bad in ["", "anna", "Anna <anna@example.org>", &long] {
            assert_eq!(email(bad), None, "{bad}");
        }
        assert_eq!(clean_name(" Jürgen ").unwrap(), "Jürgen");
        assert!(clean_name(" ").is_err() && clean_name(&"ü".repeat(81)).is_err());
        for (length, good) in [(11, false), (12, true), (200, true), (201, false)] {
            assert_eq!(check_new_password(&"ü".repeat(length)).is_ok(), good);
        }
    }
}
