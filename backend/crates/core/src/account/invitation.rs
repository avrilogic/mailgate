//! The rules of an invitation.

use crate::kernel::{Actor, Duration, Kind, Result, Time, Uuid, refusal};

use super::model::{admin_only, clean_email};

/// How long an invitation link works.
pub const INVITATION_LENGTH: Duration = Duration::days(14);

/// Lets one person sign up. Only the hash of its token is stored; the link
/// with the token is shown once.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invitation {
    pub id: Uuid,
    pub token_hash: Vec<u8>,
    pub created_by: Uuid,
    /// If it is not empty, only this address may sign up with it.
    pub email: String,
    pub created_at: Time,
    pub expires_at: Time,
    pub used_at: Option<Time>,
    pub used_by: Option<Uuid>,
}

impl Invitation {
    pub fn new(
        id: Uuid,
        by: &Actor,
        token_hash: Vec<u8>,
        email: &str,
        now: Time,
    ) -> Result<Invitation> {
        admin_only(by)?;
        Ok(Invitation {
            id,
            token_hash,
            created_by: by.id,
            email: match email {
                "" => String::new(),
                email => clean_email(email)?,
            },
            created_at: now,
            expires_at: now + INVITATION_LENGTH,
            used_at: None,
            used_by: None,
        })
    }

    /// Checks that the invitation may make an account for `email`.
    pub fn check(&self, email: &str, now: Time) -> Result<()> {
        if self.used_at.is_some() {
            return Err(used());
        }
        if now >= self.expires_at {
            return Err(refusal(
                Kind::Precondition,
                "this invitation has expired; ask for a new one",
            ));
        }
        if !self.email.is_empty() && self.email != email {
            return Err(refusal(
                Kind::Forbidden,
                "this invitation is for another e-mail address",
            ));
        }
        Ok(())
    }
}

pub(super) fn used() -> crate::kernel::Error {
    refusal(
        Kind::Precondition,
        "this invitation was already used; ask for a new one",
    )
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;

    #[test]
    fn what_it_allows() {
        const NOW: Time = datetime!(2026-01-02 03:04:05 UTC);
        let admin = Actor {
            admin: true,
            ..Actor::default()
        };
        let new = |by: &Actor, email: &str| Invitation::new(Uuid::nil(), by, vec![], email, NOW);
        let kind = |done: Result<()>| done.err().and_then(|e| e.kind());
        assert_eq!(
            kind(new(&Actor::default(), "").map(drop)),
            Some(Kind::Forbidden)
        );
        assert_eq!(kind(new(&admin, "anna").map(drop)), Some(Kind::Invalid));

        let open = new(&admin, "").unwrap();
        let named = new(&admin, "Anna@Example.org").unwrap();
        let spent = Invitation {
            used_at: Some(NOW),
            ..open.clone()
        };
        let days = |n| NOW + Duration::days(n);
        for (i, email, now, want) in [
            (&open, "bob@example.org", days(13), None),
            (&open, "", days(14), Some(Kind::Precondition)),
            (&named, "anna@example.org", NOW, None),
            (&named, "bob@example.org", NOW, Some(Kind::Forbidden)),
            (&spent, "", NOW, Some(Kind::Precondition)),
        ] {
            assert_eq!(kind(i.check(email, now)), want, "{i:?} for {email}");
        }
    }
}
