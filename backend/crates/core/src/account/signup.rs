//! The use cases of invitations, of signing up, and of a Google login.

use crate::kernel::{Actor, Kind, Result, Uuid, refusal};

use super::invitation::used;
use super::model::{admin_only, check_new_password, clean_email, clean_name};
use super::{Account, Identity, Invitation, Service};

impl Service {
    /// Makes an invitation and returns its token, shown once.
    pub async fn create_invitation(
        &self,
        actor: &Actor,
        email: &str,
    ) -> Result<(Invitation, String)> {
        let token = self.secrets.new_token();
        let hash = self.secrets.hash_token(&token);
        let i = Invitation::new((self.new_id)(), actor, hash, email, (self.now)())?;
        self.store.insert_invitation(&i).await?;
        Ok((i, token))
    }

    /// Every invitation, for an admin.
    pub async fn invitations(&self, actor: &Actor) -> Result<Vec<Invitation>> {
        admin_only(actor)?;
        self.store.list_invitations().await
    }

    /// Removes an unused invitation.
    pub async fn revoke_invitation(&self, actor: &Actor, id: Uuid) -> Result<()> {
        admin_only(actor)?;
        self.store.delete_invitation(id).await
    }

    async fn invitation(&self, token: &str) -> Result<Invitation> {
        let gone = || {
            refusal(
                Kind::NotFound,
                "this invitation link is not valid; ask for a new one",
            )
        };
        if token.is_empty() {
            return Err(gone());
        }
        let hash = self.secrets.hash_token(token);
        match self.store.invitation_by_token(&hash).await {
            Err(e) if e.is(Kind::NotFound) => Err(gone()),
            found => found,
        }
    }

    /// Tells the sign-up page whether a link works, and for which address if it
    /// names one.
    pub async fn check_invitation(&self, token: &str) -> Result<String> {
        let i = self.invitation(token).await?;
        i.check(&i.email, (self.now)())?;
        Ok(i.email)
    }

    /// Makes an account with an invitation (or without one when sign-up is open)
    /// and starts a session; returns its token.
    pub async fn sign_up(
        &self,
        invitation: &str,
        email: &str,
        name: &str,
        password: &str,
    ) -> Result<(Account, String)> {
        let (email, name) = (clean_email(email)?, clean_name(name)?);
        check_new_password(password)?;
        let hash = self.secrets.hash_password(password).await?;
        let a = self.account(email, name, hash);
        let token = self.join(invitation, &a, None).await?;
        Ok((a, token))
    }

    async fn join(&self, token: &str, a: &Account, google: Option<&Identity>) -> Result<String> {
        let invitation = match token {
            "" if self.open_sign_up => None,
            "" => {
                return Err(refusal(Kind::Forbidden, "signing up needs an invitation"));
            }
            token => {
                let i = self.invitation(token).await?;
                i.check(&a.email, (self.now)())?;
                Some(i.id)
            }
        };
        let (token, session) = self.new_session(a.id);
        match self.store.join(a, invitation, google, &session).await {
            Err(e) if e.is(Kind::Conflict) => Err(used()),
            done => done.map(|()| token),
        }
    }

    /// Signs in with a verified Google identity and returns the token of the new
    /// session. `link_to`, when given, is the signed-in account that links it;
    /// its session goes on, so there is no new one. Without a linked account a
    /// new one is made only with an invitation (or open sign-up). An account is
    /// never found by its e-mail address: a Google account takes over nothing it
    /// was not linked to.
    pub async fn sign_in_google(
        &self,
        id: &Identity,
        invitation: &str,
        link_to: Option<&Account>,
    ) -> Result<Option<String>> {
        if id.subject.is_empty() {
            return Err(refusal(
                Kind::Unauthenticated,
                "Google did not confirm the sign-in",
            ));
        }
        if let Some(a) = link_to {
            self.store.link_google(a.id, id, (self.now)()).await?;
            return Ok(None);
        }
        match self.store.by_google(&id.subject).await {
            Err(e) if e.is(Kind::NotFound) => {}
            found => return self.start_session(&found?).await.map(Some),
        }
        if invitation.is_empty() && !self.open_sign_up {
            return Err(refusal(
                Kind::Forbidden,
                "no account is linked to this Google login; sign in with your password and link \
                 it, or use an invitation",
            ));
        }
        let email = clean_email(&id.email)?;
        let name = match id.name.trim() {
            "" => email.split('@').next().unwrap_or_default(),
            name => name,
        };
        let name = clean_name(name)?;
        let a = self.account(email, name, String::new());
        self.join(invitation, &a, Some(id)).await.map(Some)
    }

    /// Removes the link; an account without a password keeps it.
    pub async fn unlink_google(&self, a: &Account) -> Result<()> {
        if a.password_hash.is_empty() {
            return Err(refusal(
                Kind::Precondition,
                "set a password first, or you cannot sign in any more",
            ));
        }
        self.store.unlink_google(a.id).await
    }

    /// The linked Google address; empty if there is none.
    pub async fn google_of(&self, a: &Account) -> Result<String> {
        match self.store.google_of(a.id).await {
            Err(e) if e.is(Kind::NotFound) => Ok(String::new()),
            found => found,
        }
    }
}
