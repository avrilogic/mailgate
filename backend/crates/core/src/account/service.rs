//! The use cases of accounts and sessions.

use std::sync::Arc;

use crate::kernel::{Actor, Clock, Ids, Kind, Result, Spawn, Uuid, fault, refusal, to_end};

use super::model::{MAX_EMAIL, admin_only, check_new_password, clean_email, clean_name};
use super::throttle::Throttle;
use super::{Account, Connections, SESSION_LENGTH, Secrets, Session, Store, disabled};

/// Holds the use cases. Its clones share the throttle.
#[derive(Clone)]
pub struct Service {
    pub store: Arc<dyn Store>,
    pub secrets: Arc<dyn Secrets>,
    pub now: Clock,
    pub new_id: Ids,
    pub spawn: Spawn,
    /// Lets anybody sign up without an invitation.
    pub open_sign_up: bool,
    /// Ends the connections of agents with a password change.
    pub connections: Option<Arc<dyn Connections>>,
    throttle: Arc<Throttle>,
    /// Is checked where there is no password to check, so that it takes as long
    /// as a wrong one.
    decoy: Arc<str>,
}

impl Service {
    /// Returns a service that needs an invitation to sign up and knows no
    /// connections.
    pub async fn new(
        store: Arc<dyn Store>,
        secrets: Arc<dyn Secrets>,
        now: Clock,
        new_id: Ids,
        spawn: Spawn,
    ) -> Result<Service> {
        Ok(Service {
            decoy: secrets.hash_password("decoy").await?.into(),
            store,
            secrets,
            now,
            new_id,
            spawn,
            open_sign_up: false,
            connections: None,
            throttle: Arc::default(),
        })
    }

    pub(super) fn account(&self, email: String, name: String, password_hash: String) -> Account {
        Account {
            id: (self.new_id)(),
            version: 1,
            email,
            name,
            password_hash,
            admin: false,
            created_at: (self.now)(),
            disabled_at: None,
        }
    }

    /// Adds an account and returns its first password. The command line uses it
    /// for the first admin.
    pub async fn create(&self, email: &str, name: &str, admin: bool) -> Result<(Account, String)> {
        let (email, name) = (clean_email(email)?, clean_name(name)?);
        let password = self.secrets.new_password();
        let hash = self.secrets.hash_password(&password).await?;
        let a = Account {
            admin,
            ..self.account(email, name, hash)
        };
        self.store.insert(&a).await?;
        Ok((a, password))
    }

    /// `create` for a signed-in admin.
    pub async fn create_by(
        &self,
        actor: &Actor,
        email: &str,
        name: &str,
        admin: bool,
    ) -> Result<(Account, String)> {
        admin_only(actor)?;
        self.create(email, name, admin).await
    }

    /// Every account, for an admin.
    pub async fn list(&self, actor: &Actor) -> Result<Vec<Account>> {
        admin_only(actor)?;
        self.store.list().await
    }

    /// Whether an account may be used. Other modules ask it before they act for
    /// a person who is not there: agents' calls, push messages.
    pub async fn active(&self, id: Uuid) -> Result<bool> {
        match self.store.by_id(id).await {
            Err(e) if e.is(Kind::NotFound) => Ok(false),
            found => Ok(found?.active()),
        }
    }

    /// Shuts an account out and ends all access to it.
    pub async fn disable(&self, actor: &Actor, id: Uuid) -> Result<Account> {
        let now = (self.now)();
        self.change(actor, id, |a, admins| a.disable(actor, admins, now))
            .await
    }

    /// Lets an account in again. It ends all access once more: what was being
    /// handed out at the moment of disabling was refused so far and must not
    /// come to life now.
    pub async fn enable(&self, actor: &Actor, id: Uuid) -> Result<Account> {
        self.change(actor, id, |a, _| a.enable(actor)).await
    }

    async fn change(
        &self,
        actor: &Actor,
        id: Uuid,
        decide: impl FnOnce(&mut Account, usize) -> Result<()>,
    ) -> Result<Account> {
        let list = self.list(actor).await?;
        let admins = list.iter().filter(|a| a.admin && a.active()).count();
        let found = list.into_iter().find(|a| a.id == id);
        let mut a = found.ok_or_else(|| refusal(Kind::NotFound, "there is no such account"))?;
        decide(&mut a, admins)?;
        self.store.end_access(&a, admins).await?;
        Ok(a)
    }

    /// Checks the password and starts a session; returns its token. `client` is
    /// the caller's network address, for the throttle. The answer does not say
    /// whether the e-mail address or the password was wrong; that an account is
    /// disabled is told only with the right password.
    pub async fn sign_in(
        &self,
        email: &str,
        password: &str,
        client: &str,
    ) -> Result<(Account, String)> {
        let wrong = || refusal(Kind::Unauthenticated, "e-mail or password is wrong");
        let email = email.trim().to_lowercase();
        if email.len() > MAX_EMAIL {
            return Err(wrong()); // no account has it, and the throttle need not remember it
        }
        let key = format!("{email} {client}");
        let start = (self.now)();
        if !self.throttle.start(&key, start) {
            return Err(refusal(
                Kind::Exhausted,
                "too many failed sign-ins; try again in a few minutes",
            ));
        }
        let found = self.with_password(&email, password).await;
        let found = found.inspect_err(|_| self.throttle.take_back(&key, start))?;
        let a = found.ok_or_else(wrong)?;
        self.throttle.succeeded(&key);
        let token = self.start_session(&a).await?;
        Ok((a, token))
    }

    /// The account with this e-mail address and password. An account made with
    /// Google may have no password; then none is right, as for an unknown
    /// address.
    async fn with_password(&self, email: &str, password: &str) -> Result<Option<Account>> {
        let found = match self.store.by_email(email).await {
            Err(e) if e.is(Kind::NotFound) => None,
            found => Some(found?),
        };
        let found = found.filter(|a| !a.password_hash.is_empty());
        let hash = found.as_ref().map_or(&*self.decoy, |a| &a.password_hash);
        let right = self.secrets.verify_password(hash, password).await?;
        Ok(found.filter(|_| right))
    }

    pub(super) fn new_session(&self, account_id: Uuid) -> (String, Session) {
        let (token, now) = (self.secrets.new_token(), (self.now)());
        let session = Session {
            token_hash: self.secrets.hash_token(&token),
            account_id,
            created_at: now,
            expires_at: now + SESSION_LENGTH,
        };
        (token, session)
    }

    /// The one way into an existing account.
    pub(super) async fn start_session(&self, a: &Account) -> Result<String> {
        if !a.active() {
            return Err(disabled());
        }
        let (token, session) = self.new_session(a.id);
        self.store.start_session(&session, a.version).await?;
        Ok(token)
    }

    /// The account of a session token.
    pub async fn authenticate(&self, token: &str) -> Result<Account> {
        let sign_in = || refusal(Kind::Unauthenticated, "please sign in");
        if token.is_empty() {
            return Err(sign_in());
        }
        let hash = self.secrets.hash_token(token);
        match self.store.by_session(&hash, (self.now)()).await {
            Ok(a) if !a.active() => Err(sign_in()),
            Err(e) if e.is(Kind::NotFound) => Err(sign_in()),
            found => found,
        }
    }

    /// Ends one session.
    pub async fn sign_out(&self, token: &str) -> Result<()> {
        let hash = self.secrets.hash_token(token);
        self.store.end_session(&hash).await
    }

    /// Sets a new password and ends every other session than that of `token`.
    /// The connections of agents go on unless `end_connections` is set. They end
    /// first: if saving the password fails then, the person can try again with
    /// the password they know.
    pub async fn change_password(
        &self,
        a: &Account,
        token: &str,
        current: &str,
        next: &str,
        end_connections: bool,
    ) -> Result<()> {
        // An account made with Google has no password yet; it sets its first.
        if !a.password_hash.is_empty()
            && !(self.secrets.verify_password(&a.password_hash, current)).await?
        {
            return Err(refusal(Kind::Invalid, "the current password is wrong"));
        }
        check_new_password(next)?;
        let mut a = a.clone();
        a.password_hash = self.secrets.hash_password(next).await?;
        let keep = self.secrets.hash_token(token);
        let me = self.clone();
        to_end(self.spawn, async move {
            if end_connections {
                let connections = me.connections.as_ref();
                let connections = connections.ok_or_else(|| fault("nobody keeps connections"))?;
                let actor = Actor {
                    id: a.id,
                    admin: a.admin,
                    ..Actor::default()
                };
                connections.revoke_connections(&actor).await?;
            }
            me.store.save_password(&a, &keep).await
        })
        .await
    }
}
