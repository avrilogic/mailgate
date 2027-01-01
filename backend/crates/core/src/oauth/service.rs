//! The use cases of the authorization server.

use std::sync::Arc;

use url::Url;

use crate::kernel::{self, Actor, Clock, Ids, Kind, Result, Spawn, Time, Uuid, refusal, to_end};

use super::grant::{bad_code, bad_refresh};
use super::*;

/// Holds the use cases. What changes something in more than one step goes to
/// its end even if the caller leaves.
#[derive(Clone)]
pub struct Service {
    pub store: Arc<dyn Store>,
    pub secrets: Arc<dyn Secrets>,
    pub accounts: Arc<dyn Accounts>,
    pub mailboxes: Arc<dyn Mailboxes>,
    /// The MCP endpoint that the tokens are for, such as
    /// <https://mail.example.org/mcp>.
    pub resource: String,
    /// The public address of mailgate.
    pub issuer: String,
    pub now: Clock,
    pub new_id: Ids,
    /// Hears of every change of a connection: the account and the connection.
    pub changed: Option<Arc<dyn Fn(Uuid, Uuid) + Send + Sync>>,
    pub spawn: Spawn,
}

/// Where the browser goes on with an authorization request.
pub enum Next {
    /// To the consent page, with this request.
    Consent(Uuid),
    /// Back to the client at this address, which hears what is wrong.
    Back(String),
}

/// A request on the consent page.
pub struct Pending {
    pub request: Request,
    pub client: Client,
    /// The actor's active connection to the client.
    pub existing: Option<Connection>,
}

/// How a client presents itself at the token endpoint.
#[derive(Clone, Debug, Default)]
pub struct ClientAuth {
    pub id: String,
    /// Empty if it gives none.
    pub secret: String,
}

/// What the token endpoint hands out, in clear.
pub struct Pair {
    pub access: String,
    pub refresh: String,
}

fn only_a_person(actor: &Actor, what: &str) -> Result<()> {
    match actor.agent() {
        true => Err(refusal(
            Kind::Forbidden,
            format!("only a person can {what}"),
        )),
        false => Ok(()),
    }
}

fn bad_token() -> kernel::Error {
    refusal(
        Kind::Unauthenticated,
        "the access token is invalid or expired",
    )
}

/// None for what is not there.
fn found<T>(read: Result<T>) -> Result<Option<T>> {
    match read {
        Err(e) if e.is(Kind::NotFound) => Ok(None),
        read => read.map(Some),
    }
}

impl Service {
    fn changed(&self, actor: &Actor, connection: Uuid) {
        if let Some(changed) = &self.changed {
            changed(actor.id, connection);
        }
    }

    /// Stores a new client. Its secret is returned once; a public client has
    /// none.
    pub async fn register(&self, r: Registration) -> Answer<(Client, Option<String>)> {
        let secret = (r.auth_method != AUTH_NONE).then(|| self.secrets.new_token());
        let hash = secret.as_deref().map(|s| self.secrets.hash_token(s));
        let c = Client::new(self.secrets.new_token(), r, hash, (self.now)())?;
        self.store.insert_client(&c).await?;
        Ok((c, secret))
    }

    /// Starts an authorization. An error is for the person, who sees it here
    /// and not at the client.
    pub async fn authorize(&self, p: &AuthorizeParams) -> Result<Next> {
        let Some(c) = found(self.store.client(&p.client_id).await)? else {
            return Err(refusal(
                Kind::Invalid,
                "the application is not registered here; connect it again",
            ));
        };
        let redirect = c.redirect(&p.redirect_uri)?;
        let now = (self.now)();
        match Request::new((self.new_id)(), &c, redirect, p, &self.resource, now) {
            Ok(r) => {
                self.store.insert_request(&r).await?;
                Ok(Next::Consent(r.id))
            }
            Err(e) => {
                let why = [("error", e.code), ("error_description", &e.description)];
                self.back(redirect, &p.state, &why).map(Next::Back)
            }
        }
    }

    /// The address of the client with an answer in its query.
    fn back(&self, redirect: &str, state: &str, answer: &[(&str, &str)]) -> Result<String> {
        let mut url = Url::parse(redirect)?;
        let mut ours = answer.to_vec();
        if !state.is_empty() {
            ours.push(("state", state));
        }
        ours.push(("iss", &self.issuer)); // RFC 9207
        let mut query: Vec<_> = url.query_pairs().into_owned().collect();
        query.retain(|(name, _)| ours.iter().all(|(our, _)| our != name));
        let mut pairs = url.query_pairs_mut();
        pairs.clear().extend_pairs(query).extend_pairs(ours);
        drop(pairs);
        Ok(url.into())
    }

    /// A request that waits for the actor's consent.
    pub async fn pending(&self, actor: &Actor, id: Uuid) -> Result<Pending> {
        only_a_person(actor, "grant access")?;
        let request = self.store.request(id).await?;
        if request.expired((self.now)()) {
            return Err(refusal(
                Kind::NotFound,
                "the request has expired; start connecting again in the application",
            ));
        }
        let client = self.store.client(&request.client_id).await?;
        let existing = found(self.store.active_connection(actor, &client.id).await)?;
        Ok(Pending {
            request,
            client,
            existing,
        })
    }

    /// Answers a request and returns where to send the browser: back to the
    /// client with a code, or with access_denied.
    pub async fn decide(
        &self,
        actor: &Actor,
        id: Uuid,
        allow: bool,
        name: String,
        mailboxes: Vec<Uuid>,
    ) -> Result<String> {
        let (me, actor) = (self.clone(), actor.clone());
        to_end(self.spawn, async move {
            let p = me.pending(&actor, id).await?;
            let (redirect, state) = (&p.request.redirect_uri, &p.request.state);
            if !allow {
                me.store.delete_request(id).await?;
                let why = "the person refused access";
                let refused = [("error", "access_denied"), ("error_description", why)];
                return me.back(redirect, state, &refused);
            }
            me.mailboxes.owned(&actor, &mailboxes).await?;
            let (now, is_new) = ((me.now)(), p.existing.is_none());
            let c = match p.existing {
                Some(mut c) => {
                    c.grant(&name, mailboxes, now)?;
                    c
                }
                None => Connection::new((me.new_id)(), actor.id, &p.client, &name, mailboxes, now)?,
            };
            let connection = c.data().id;
            let code = me.secrets.new_token();
            let stored = p
                .request
                .code(me.secrets.hash_token(&code), connection, now);
            me.store.grant(&actor, id, &c, is_new, &stored).await?;
            me.changed(&actor, connection);
            me.back(redirect, state, &[("code", &code)])
        })
        .await
    }

    async fn client(&self, a: &ClientAuth) -> Answer<Client> {
        let Some(c) = found(self.store.client(&a.id).await)? else {
            return Err(error("invalid_client", "unknown client").into());
        };
        let hash = (!a.secret.is_empty()).then(|| self.secrets.hash_token(&a.secret));
        c.authenticate(hash.as_deref())?;
        Ok(c)
    }

    /// Turns a code into tokens.
    pub async fn exchange(
        &self,
        a: ClientAuth,
        code: String,
        redirect_uri: String,
        verifier: String,
    ) -> Answer<Pair> {
        let me = self.clone();
        let work = async move {
            let c = me.client(&a).await?;
            let taken = me.store.take_code(&me.secrets.hash_token(&code)).await;
            let code = found(taken)?.ok_or_else(bad_code)?;
            code.redeem(&c.id, &redirect_uri, &verifier, (me.now)())?;
            let family = (me.new_id)();
            Ok(me.issue(None, code.connection_id, family).await?)
        };
        to_end(self.spawn, async { Ok(work.await) }).await?
    }

    /// Exchanges a refresh token for a new pair. One that comes back after it
    /// was used revokes its whole family.
    pub async fn refresh(&self, a: ClientAuth, refresh: String) -> Answer<Pair> {
        let me = self.clone();
        let work = async move {
            let c = me.client(&a).await?;
            let hash = me.secrets.hash_token(&refresh);
            let (t, connection) = found(me.store.token(&hash).await)?.ok_or_else(bad_refresh)?;
            let connection_id = connection.data().id;
            if connection.data().client_id != c.id || !connection.active() {
                return Err(bad_refresh().into());
            }
            if !t.reused() {
                t.use_refresh((me.now)())?;
                match me.issue(Some(&hash), connection_id, t.family).await {
                    Err(e) if e.is(Kind::Conflict) => {} // used twice at the same moment
                    done => return Ok(done?),
                }
            }
            // The client hears the same whether this works or not.
            let _ = me.store.revoke_family(t.family).await;
            Err(bad_refresh().into())
        };
        to_end(self.spawn, async { Ok(work.await) }).await?
    }

    async fn issue(&self, old: Option<&[u8]>, connection: Uuid, family: Uuid) -> Result<Pair> {
        let (access, refresh) = (self.secrets.new_token(), self.secrets.new_token());
        let hash = |token| self.secrets.hash_token(token);
        let now = (self.now)();
        let tokens = Token::pair(hash(&access), hash(&refresh), connection, family, now);
        let issued = self.store.issue_tokens(old, &tokens, connection, now);
        issued.await?;
        Ok(Pair { access, refresh })
    }

    /// Ends a token (RFC 7009). An unknown one is no error.
    pub async fn revoke(&self, a: &ClientAuth, token: &str) -> Answer<()> {
        self.client(a).await?;
        let hash = self.secrets.hash_token(token);
        Ok(self.store.revoke_token(&hash).await?)
    }

    /// Who uses an access token, and when it expires.
    pub async fn verify(&self, token: &str) -> Result<(Actor, Time)> {
        let token = self.store.token(&self.secrets.hash_token(token)).await;
        let (t, c) = found(token)?.ok_or_else(bad_token)?;
        if !t.valid((self.now)()) {
            return Err(bad_token());
        }
        self.usable(&c).await?;
        Ok((c.actor(), t.expires_at))
    }

    /// Refuses a revoked connection and one of a disabled account.
    async fn usable(&self, c: &Connection) -> Result<()> {
        match self.accounts.active(c.data().account_id).await? && c.active() {
            true => Ok(()),
            false => Err(bad_token()),
        }
    }

    /// Whether a call that `verify` let through may go on. A token that merely
    /// ran out since does not end it.
    pub async fn still(&self, actor: &Actor, token: &str, expires: Time) -> Result<()> {
        if (self.now)() < expires {
            return self.verify(token).await.map(|_| ());
        }
        let id = actor.connection.ok_or_else(bad_token)?;
        let c = self.store.connection(actor, id).await?;
        self.usable(&c).await
    }

    /// The actor's connections, newest first.
    pub async fn connections(&self, actor: &Actor) -> Result<Vec<ConnectionRow>> {
        only_a_person(actor, "see connections")?;
        self.store.list_connections(actor).await
    }

    /// Renames a connection and sets its mailboxes.
    pub async fn change_connection(
        &self,
        actor: &Actor,
        id: Uuid,
        version: i64,
        name: &str,
        mailboxes: Vec<Uuid>,
    ) -> Result<Connection> {
        let mut c = self.load(actor, id, version).await?;
        self.mailboxes.owned(actor, &mailboxes).await?;
        c.change(name, mailboxes)?;
        self.save(actor, c).await
    }

    /// Ends a connection and its tokens.
    pub async fn revoke_connection(
        &self,
        actor: &Actor,
        id: Uuid,
        version: i64,
    ) -> Result<Connection> {
        let mut c = self.load(actor, id, version).await?;
        c.revoke((self.now)())?;
        self.save(actor, c).await
    }

    /// Ends every active connection of the actor, all or none.
    pub async fn revoke_connections(&self, actor: &Actor) -> Result<()> {
        let (me, actor) = (self.clone(), actor.clone());
        to_end(self.spawn, async move {
            let rows = me.connections(&actor).await?;
            let mut list: Vec<_> = rows
                .into_iter()
                .map(|r| Connection::restore(r.data))
                .filter(Connection::active)
                .collect();
            list.iter_mut().try_for_each(|c| c.revoke((me.now)()))?;
            me.store.save_connections(&actor, &list).await?;
            for c in &list {
                me.changed(&actor, c.data().id);
            }
            Ok(())
        })
        .await
    }

    async fn load(&self, actor: &Actor, id: Uuid, version: i64) -> Result<Connection> {
        only_a_person(actor, "change connections")?;
        let c = self.store.connection(actor, id).await?;
        if c.data().version != version {
            return Err(refusal(
                Kind::Conflict,
                "the connection was changed in the meantime; reload it",
            ));
        }
        Ok(c)
    }

    /// Saves a connection and tells of it. If that fails, somebody else may
    /// have changed it, so it is told too.
    async fn save(&self, actor: &Actor, c: Connection) -> Result<Connection> {
        let (me, actor) = (self.clone(), actor.clone());
        to_end(self.spawn, async move {
            let saved = me.store.save_connection(&actor, &c).await;
            me.changed(&actor, c.data().id);
            saved
        })
        .await
    }
}
