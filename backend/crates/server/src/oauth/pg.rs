//! Stores the authorization server's data in PostgreSQL.

use mailgate_core::kernel::{Actor, Error, Kind, Result, Time, Uuid, async_trait, refusal};
use mailgate_core::oauth::{
    self, Client, Code, Connection, ConnectionData, ConnectionRow, REQUEST_TTL, Request, Token,
    TokenKind,
};
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, PgPool, Row};

pub struct Store(pub PgPool);

fn no_such(what: &str) -> impl FnOnce() -> Error {
    move || refusal(Kind::NotFound, format!("there is no such {what}"))
}

fn kind(k: TokenKind) -> &'static str {
    match k {
        TokenKind::Access => "access",
        TokenKind::Refresh => "refresh",
    }
}

fn data(r: &PgRow) -> Result<ConnectionData> {
    Ok(ConnectionData {
        id: r.try_get("id")?,
        account_id: r.try_get("account_id")?,
        client_id: r.try_get("client_id")?,
        version: r.try_get("version")?,
        name: r.try_get("name")?,
        mailboxes: r.try_get("mailbox_ids")?,
        created_at: r.try_get("created_at")?,
        last_used_at: r.try_get("last_used_at")?,
        revoked_at: r.try_get("revoked_at")?,
    })
}

fn connection(r: &PgRow) -> Result<Connection> {
    data(r).map(Connection::restore)
}

/// Saves a connection; none if somebody changed it since it was read.
async fn save(db: &mut PgConnection, actor: &Actor, c: &Connection) -> Result<Option<Connection>> {
    let d = c.data();
    let row = sqlx::query(
        "UPDATE connections SET version = version + 1, name = $4, mailbox_ids = $5, \
         last_used_at = $6, revoked_at = $7 \
         WHERE id = $1 AND account_id = $2 AND version = $3 RETURNING *",
    )
    .bind(d.id)
    .bind(actor.id)
    .bind(d.version)
    .bind(&d.name)
    .bind(&d.mailboxes)
    .bind(d.last_used_at)
    .bind(d.revoked_at);
    row.fetch_optional(db)
        .await?
        .as_ref()
        .map(connection)
        .transpose()
}

/// Saves a connection; a revoked one loses its tokens.
async fn write(db: &mut PgConnection, actor: &Actor, c: &Connection) -> Result<Connection> {
    let Some(saved) = save(db, actor, c).await? else {
        return Err(refusal(
            Kind::Conflict,
            "the connection was changed in the meantime; reload it",
        ));
    };
    if !c.active() {
        let tokens = sqlx::query("DELETE FROM oauth_tokens WHERE connection_id = $1");
        tokens.bind(c.data().id).execute(db).await?;
    }
    Ok(saved)
}

#[async_trait]
impl oauth::Store for Store {
    async fn insert_client(&self, c: &Client) -> Result<()> {
        sqlx::query(
            "INSERT INTO oauth_clients \
             (id, name, redirect_uris, secret_hash, auth_method, created_at) \
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(&c.id)
        .bind(&c.name)
        .bind(&c.redirect_uris)
        .bind(&c.secret_hash)
        .bind(&c.auth_method)
        .bind(c.created_at)
        .execute(&self.0)
        .await?;
        Ok(())
    }

    async fn client(&self, id: &str) -> Result<Client> {
        let row = sqlx::query("SELECT * FROM oauth_clients WHERE id = $1").bind(id);
        let row = row.fetch_optional(&self.0).await?;
        let r = row.ok_or_else(no_such("client"))?;
        Ok(Client {
            id: r.try_get("id")?,
            name: r.try_get("name")?,
            redirect_uris: r.try_get("redirect_uris")?,
            secret_hash: r.try_get("secret_hash")?,
            auth_method: r.try_get("auth_method")?,
            created_at: r.try_get("created_at")?,
        })
    }

    async fn insert_request(&self, r: &Request) -> Result<()> {
        let mut tx = self.0.begin().await?;
        sqlx::query("DELETE FROM oauth_requests WHERE expires_at < $1")
            .bind(r.expires_at - REQUEST_TTL)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "INSERT INTO oauth_requests \
             (id, client_id, redirect_uri, code_challenge, state, resource, scope, expires_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(r.id)
        .bind(&r.client_id)
        .bind(&r.redirect_uri)
        .bind(&r.code_challenge)
        .bind(&r.state)
        .bind(&r.resource)
        .bind(&r.scope)
        .bind(r.expires_at)
        .execute(&mut *tx)
        .await?;
        Ok(tx.commit().await?)
    }

    async fn request(&self, id: Uuid) -> Result<Request> {
        let row = sqlx::query("SELECT * FROM oauth_requests WHERE id = $1").bind(id);
        let Some(r) = row.fetch_optional(&self.0).await? else {
            return Err(refusal(
                Kind::NotFound,
                "the request is gone; start connecting again in the application",
            ));
        };
        Ok(Request {
            id: r.try_get("id")?,
            client_id: r.try_get("client_id")?,
            redirect_uri: r.try_get("redirect_uri")?,
            code_challenge: r.try_get("code_challenge")?,
            state: r.try_get("state")?,
            resource: r.try_get("resource")?,
            scope: r.try_get("scope")?,
            expires_at: r.try_get("expires_at")?,
        })
    }

    async fn delete_request(&self, id: Uuid) -> Result<()> {
        let delete = sqlx::query("DELETE FROM oauth_requests WHERE id = $1").bind(id);
        delete.execute(&self.0).await?;
        Ok(())
    }

    async fn grant(
        &self,
        actor: &Actor,
        request: Uuid,
        c: &Connection,
        is_new: bool,
        code: &Code,
    ) -> Result<()> {
        let mut tx = self.0.begin().await?;
        let ended = sqlx::query("DELETE FROM oauth_requests WHERE id = $1").bind(request);
        if ended.execute(&mut *tx).await?.rows_affected() == 0 {
            return Err(refusal(Kind::NotFound, "the request was already answered"));
        }
        let d = c.data();
        if is_new {
            sqlx::query(
                "INSERT INTO connections (id, account_id, client_id, version, name, mailbox_ids, \
                 created_at, last_used_at, revoked_at) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
            )
            .bind(d.id)
            .bind(actor.id)
            .bind(&d.client_id)
            .bind(d.version)
            .bind(&d.name)
            .bind(&d.mailboxes)
            .bind(d.created_at)
            .bind(d.last_used_at)
            .bind(d.revoked_at)
            .execute(&mut *tx)
            .await?;
        } else if save(&mut tx, actor, c).await?.is_none() {
            return Err(refusal(
                Kind::Conflict,
                "the connection was changed in the meantime; try again",
            ));
        }
        sqlx::query(
            "INSERT INTO oauth_codes \
             (hash, connection_id, client_id, redirect_uri, code_challenge, resource, expires_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(&code.hash)
        .bind(code.connection_id)
        .bind(&code.client_id)
        .bind(&code.redirect_uri)
        .bind(&code.code_challenge)
        .bind(&code.resource)
        .bind(code.expires_at)
        .execute(&mut *tx)
        .await?;
        Ok(tx.commit().await?)
    }

    async fn active_connection(&self, actor: &Actor, client: &str) -> Result<Connection> {
        let row = sqlx::query(
            "SELECT * FROM connections \
             WHERE account_id = $1 AND client_id = $2 AND revoked_at IS NULL \
             ORDER BY id DESC LIMIT 1",
        );
        let row = row.bind(actor.id).bind(client).fetch_optional(&self.0);
        connection(&row.await?.ok_or_else(no_such("connection"))?)
    }

    async fn connection(&self, actor: &Actor, id: Uuid) -> Result<Connection> {
        let row = sqlx::query("SELECT * FROM connections WHERE id = $1 AND account_id = $2");
        let row = row.bind(id).bind(actor.id).fetch_optional(&self.0);
        connection(&row.await?.ok_or_else(no_such("connection"))?)
    }

    async fn save_connection(&self, actor: &Actor, c: &Connection) -> Result<Connection> {
        let mut tx = self.0.begin().await?;
        let saved = write(&mut tx, actor, c).await?;
        tx.commit().await?;
        Ok(saved)
    }

    async fn save_connections(&self, actor: &Actor, list: &[Connection]) -> Result<()> {
        let mut tx = self.0.begin().await?;
        for c in list {
            write(&mut tx, actor, c).await?;
        }
        Ok(tx.commit().await?)
    }

    async fn list_connections(&self, actor: &Actor) -> Result<Vec<ConnectionRow>> {
        let rows = sqlx::query(
            "SELECT c.*, k.name AS client_name \
             FROM connections c JOIN oauth_clients k ON k.id = c.client_id \
             WHERE c.account_id = $1 ORDER BY c.id DESC",
        );
        let rows = rows.bind(actor.id).fetch_all(&self.0).await?;
        let row = |r: &PgRow| {
            Ok(ConnectionRow {
                data: data(r)?,
                client_name: r.try_get("client_name")?,
            })
        };
        rows.iter().map(row).collect()
    }

    async fn take_code(&self, hash: &[u8]) -> Result<Code> {
        let row = sqlx::query("DELETE FROM oauth_codes WHERE hash = $1 RETURNING *").bind(hash);
        let row = row.fetch_optional(&self.0).await?;
        let r = row.ok_or_else(no_such("code"))?;
        Ok(Code {
            hash: r.try_get("hash")?,
            connection_id: r.try_get("connection_id")?,
            client_id: r.try_get("client_id")?,
            redirect_uri: r.try_get("redirect_uri")?,
            code_challenge: r.try_get("code_challenge")?,
            resource: r.try_get("resource")?,
            expires_at: r.try_get("expires_at")?,
        })
    }

    async fn token(&self, hash: &[u8]) -> Result<(Token, Connection)> {
        // No column of one table is called like one of the other.
        let row = sqlx::query(
            "SELECT t.*, c.* FROM oauth_tokens t JOIN connections c ON c.id = t.connection_id \
             WHERE t.hash = $1",
        );
        let row = row.bind(hash).fetch_optional(&self.0).await?;
        let r = row.ok_or_else(no_such("token"))?;
        let token = Token {
            hash: r.try_get("hash")?,
            connection_id: r.try_get("connection_id")?,
            kind: match r.try_get("kind")? {
                "refresh" => TokenKind::Refresh,
                _ => TokenKind::Access, // the table takes nothing else
            },
            family: r.try_get("family")?,
            expires_at: r.try_get("expires_at")?,
            used_at: r.try_get("used_at")?,
        };
        Ok((token, connection(&r)?))
    }

    async fn issue_tokens(
        &self,
        old: Option<&[u8]>,
        tokens: &[Token],
        connection: Uuid,
        now: Time,
    ) -> Result<()> {
        let mut tx = self.0.begin().await?;
        // The connection's row first, as everywhere: whoever ends its tokens
        // waits for these, and no two wait for each other.
        sqlx::query("UPDATE connections SET last_used_at = $2 WHERE id = $1")
            .bind(connection)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        if let Some(old) = old {
            let sql = "UPDATE oauth_tokens SET used_at = $2 WHERE hash = $1 AND used_at IS NULL";
            let used = sqlx::query(sql).bind(old).bind(now);
            if used.execute(&mut *tx).await?.rows_affected() == 0 {
                return Err(refusal(
                    Kind::Conflict,
                    "the refresh token was used in the meantime",
                ));
            }
        }
        sqlx::query("DELETE FROM oauth_tokens WHERE expires_at < $1")
            .bind(now)
            .execute(&mut *tx)
            .await?;
        for t in tokens {
            sqlx::query(
                "INSERT INTO oauth_tokens (hash, connection_id, kind, family, expires_at, used_at) \
                 VALUES ($1, $2, $3, $4, $5, NULL)",
            )
            .bind(&t.hash)
            .bind(t.connection_id)
            .bind(kind(t.kind))
            .bind(t.family)
            .bind(t.expires_at)
            .execute(&mut *tx)
            .await?;
        }
        Ok(tx.commit().await?)
    }

    async fn revoke_family(&self, family: Uuid) -> Result<()> {
        let delete = sqlx::query("DELETE FROM oauth_tokens WHERE family = $1").bind(family);
        delete.execute(&self.0).await?;
        Ok(())
    }

    async fn revoke_token(&self, hash: &[u8]) -> Result<()> {
        let mut tx = self.0.begin().await?;
        let gone = sqlx::query("DELETE FROM oauth_tokens WHERE hash = $1 RETURNING kind, family");
        let gone = gone.bind(hash).fetch_optional(&mut *tx).await?;
        if let Some(r) = gone
            && r.try_get::<&str, _>("kind")? == kind(TokenKind::Refresh)
        {
            sqlx::query("DELETE FROM oauth_tokens WHERE family = $1")
                .bind(r.try_get::<Uuid, _>("family")?)
                .execute(&mut *tx)
                .await?;
        }
        Ok(tx.commit().await?)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use base64::Engine;
    use base64::prelude::BASE64_URL_SAFE_NO_PAD;
    use mailgate_core::kernel::Duration;
    use mailgate_core::oauth::{
        Accounts, AuthorizeParams, ClientAuth, Failure, Mailboxes, Next, Pair, Registration,
        Secrets, Service, Store as _,
    };
    use sha2::{Digest, Sha256};

    use super::*;
    use crate::db::testdb;

    const REDIRECT: &str = "https://app.example.test/cb?a=1";

    /// Stands for the other modules: everybody is active, and every mailbox
    /// but one is theirs.
    struct Others;

    impl Secrets for Others {
        fn new_token(&self) -> String {
            Uuid::new_v4().to_string()
        }

        fn hash_token(&self, token: &str) -> Vec<u8> {
            Sha256::digest(token).to_vec()
        }
    }

    #[async_trait]
    impl Accounts for Others {
        async fn active(&self, _: Uuid) -> Result<bool> {
            Ok(true)
        }
    }

    #[async_trait]
    impl Mailboxes for Others {
        async fn owned(&self, _: &Actor, ids: &[Uuid]) -> Result<()> {
            match ids.contains(&Uuid::nil()) {
                true => Err(no_such("mailbox")()),
                false => Ok(()),
            }
        }
    }

    /// Cut to microseconds, the precision PostgreSQL stores.
    fn now() -> Time {
        let t = Time::now_utc();
        t - Duration::nanoseconds(i64::from(t.nanosecond() % 1000))
    }

    /// Somebody with a client that wants to connect.
    struct World {
        db: PgPool,
        s: Service,
        actor: Actor,
        client: ClientAuth,
        changes: Arc<Mutex<Vec<Uuid>>>,
    }

    impl World {
        async fn new(db: &PgPool) -> World {
            let changes = Arc::new(Mutex::new(Vec::new()));
            let heard = changes.clone();
            let s = Service {
                store: Arc::new(Store(db.clone())),
                secrets: Arc::new(Others),
                accounts: Arc::new(Others),
                mailboxes: Arc::new(Others),
                resource: "https://mail.example.org/mcp".into(),
                issuer: "https://mail.example.org".into(),
                now,
                new_id: Uuid::now_v7,
                changed: Some(Arc::new(move |_, c| heard.lock().unwrap().push(c))),
                spawn: |work| {
                    tokio::spawn(work);
                },
            };
            let registered = s.register(Registration {
                name: "App".into(),
                redirect_uris: vec![REDIRECT.into()],
                ..Default::default()
            });
            let (client, secret) = registered.await.unwrap();
            World {
                db: db.clone(),
                actor: person(db).await,
                client: ClientAuth {
                    id: client.id,
                    secret: secret.unwrap(),
                },
                changes,
                s,
            }
        }

        async fn ask(&self, state: &str) -> Uuid {
            let p = AuthorizeParams {
                response_type: "code".into(),
                client_id: self.client.id.clone(),
                code_challenge: BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest("v".repeat(43))),
                code_challenge_method: "S256".into(),
                state: state.into(),
                ..Default::default()
            };
            match self.s.authorize(&p).await.unwrap() {
                Next::Consent(id) => id,
                Next::Back(to) => panic!("back to {to}"),
            }
        }

        /// The person lets the client in, and the answer's query.
        async fn allow(&self, name: &str, mailboxes: &[Uuid]) -> HashMap<String, String> {
            let id = self.ask("s 1").await;
            let to = self
                .s
                .decide(&self.actor, id, true, name.into(), mailboxes.to_vec());
            query(&to.await.unwrap())
        }

        async fn exchange(&self, code: &str) -> std::result::Result<Pair, Failure> {
            let verifier = "v".repeat(43);
            let (a, code) = (self.client.clone(), code.to_owned());
            self.s.exchange(a, code, REDIRECT.into(), verifier).await
        }

        async fn refresh(&self, token: &str) -> std::result::Result<Pair, Failure> {
            self.s.refresh(self.client.clone(), token.into()).await
        }

        async fn count(&self, sql: &'static str) -> i64 {
            sqlx::query_scalar(sql).fetch_one(&self.db).await.unwrap()
        }

        async fn tokens(&self) -> i64 {
            self.count("SELECT count(*) FROM oauth_tokens").await
        }
    }

    async fn person(db: &PgPool) -> Actor {
        let id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO accounts (id, email, name, password_hash, is_admin, created_at) \
             VALUES ($1, $2, 'Ada', '', false, now())",
        )
        .bind(id)
        .bind(format!("{id}@example.org"))
        .execute(db)
        .await
        .unwrap();
        Actor {
            id,
            ..Default::default()
        }
    }

    fn query(url: &str) -> HashMap<String, String> {
        let url = url::Url::parse(url).unwrap();
        url.query_pairs().into_owned().collect()
    }

    fn code(done: std::result::Result<Pair, Failure>) -> &'static str {
        match done {
            Ok(_) => "",
            Err(Failure::OAuth(e)) => e.code,
            Err(Failure::Other(e)) => panic!("{e}"),
        }
    }

    #[tokio::test]
    async fn a_person_decides() {
        testdb::with(async |db| {
            let w = World::new(&db).await;
            let (one, two) = (Uuid::now_v7(), Uuid::now_v7());
            let other = person(&db).await;
            let agent = Actor {
                connection: Some(one),
                ..w.actor.clone()
            };

            let id = w.ask("s 1").await;
            let pending = w.s.pending(&w.actor, id).await.unwrap();
            assert_eq!(pending.request.redirect_host(), "app.example.test");
            assert!(pending.client.name == "App" && pending.existing.is_none());
            let e = w.s.pending(&agent, id).await.err().unwrap();
            assert!(e.is(Kind::Forbidden));
            let decide = |allow, ids| w.s.decide(&w.actor, id, allow, String::new(), ids);
            let e = decide(true, vec![Uuid::nil()]).await.unwrap_err();
            assert!(e.is(Kind::NotFound), "not their mailbox: {e}");
            let refused = query(&decide(false, vec![]).await.unwrap());
            for (name, value) in [
                ("a", "1"),
                ("error", "access_denied"),
                ("state", "s 1"),
                ("iss", "https://mail.example.org"),
            ] {
                assert_eq!(refused[name], value);
            }
            assert!(decide(true, vec![]).await.unwrap_err().is(Kind::NotFound));

            w.allow("", &[one]).await;
            // The same client again: no second connection, but other mailboxes.
            w.allow("Mine", &[two]).await;
            let rows = w.s.connections(&w.actor).await.unwrap();
            let [row] = &rows[..] else { panic!("{rows:?}") };
            let d = &row.data;
            assert_eq!(
                (d.version, d.name.as_str(), &d.mailboxes),
                (2, "Mine", &vec![two])
            );
            assert_eq!(row.client_name, "App");
            assert!(w.s.connections(&other).await.unwrap().is_empty());
            assert!(
                w.s.connections(&agent)
                    .await
                    .unwrap_err()
                    .is(Kind::Forbidden)
            );

            let change = async |actor: &Actor, version| {
                let done =
                    w.s.change_connection(actor, d.id, version, "New", vec![one]);
                done.await.map(|c| c.data().clone())
            };
            assert!(change(&other, 2).await.unwrap_err().is(Kind::NotFound));
            assert!(change(&w.actor, 1).await.unwrap_err().is(Kind::Conflict));
            let changed = change(&w.actor, 2).await.unwrap();
            assert_eq!((changed.version, changed.name.as_str()), (3, "New"));
            assert_eq!(*w.changes.lock().unwrap(), [d.id; 3]);

            // Two that answer the same request: the second one finds it gone.
            let store = Store(db.clone());
            let id = w.ask("").await;
            let request = store.request(id).await.unwrap();
            let c = store.connection(&w.actor, d.id).await.unwrap();
            let code = request.code(vec![1], d.id, now());
            let grant = || store.grant(&w.actor, id, &c, false, &code);
            grant().await.unwrap();
            assert!(grant().await.unwrap_err().is(Kind::NotFound));
            let stale = store.save_connection(&w.actor, &c).await;
            assert!(stale.unwrap_err().is(Kind::Conflict));
        })
        .await;
    }

    #[tokio::test]
    async fn tokens_rotate() {
        testdb::with(async |db| {
            let w = World::new(&db).await;
            let granted = w.allow("", &[Uuid::now_v7()]).await;
            let first = w.exchange(&granted["code"]).await.ok().unwrap();
            assert_eq!(code(w.exchange(&granted["code"]).await), "invalid_grant");
            let (agent, _) = w.s.verify(&first.access).await.unwrap();
            assert!(agent.agent() && agent.id == w.actor.id && agent.mailboxes.len() == 1);
            let e = w.s.verify(&first.refresh).await.unwrap_err();
            assert!(e.is(Kind::Unauthenticated));

            // Whoever knows the token but not the secret gets nothing, and
            // nothing is used up.
            let stranger = ClientAuth {
                secret: String::new(),
                ..w.client.clone()
            };
            let refused = w.s.refresh(stranger, first.refresh.clone()).await;
            assert_eq!(code(refused), "invalid_client");

            let second = w.refresh(&first.refresh).await.ok().unwrap();
            assert!(w.s.verify(&first.access).await.is_ok(), "until it expires");
            assert_eq!(w.tokens().await, 4);
            // A used one comes back: the whole family ends.
            assert_eq!(code(w.refresh(&first.refresh).await), "invalid_grant");
            assert_eq!(w.tokens().await, 0);
            assert_eq!(code(w.refresh(&second.refresh).await), "invalid_grant");

            // Two at the same time: one gets through, but its tokens end with the
            // family, for nobody knows who of them is the thief.
            let p = w
                .exchange(&w.allow("", &[]).await["code"])
                .await
                .ok()
                .unwrap();
            let (a, b) = tokio::join!(w.refresh(&p.refresh), w.refresh(&p.refresh));
            let mut codes = [code(a), code(b)];
            codes.sort_unstable();
            assert_eq!(codes, ["", "invalid_grant"]);
            assert_eq!(w.tokens().await, 0);
        })
        .await;
    }

    #[tokio::test]
    async fn tokens_end() {
        testdb::with(async |db| {
            let w = World::new(&db).await;
            let connect = async || {
                let granted = w.allow("", &[]).await;
                w.exchange(&granted["code"]).await.ok().unwrap()
            };
            // An access token goes alone, a refresh token takes its family.
            let p = connect().await;
            for (token, left) in [("unknown", 2), (&p.access, 1), (&p.refresh, 0)] {
                w.s.revoke(&w.client, token).await.unwrap();
                assert_eq!(w.tokens().await, left);
            }

            let p = connect().await;
            let (agent, expires) = w.s.verify(&p.access).await.unwrap();
            let still = async |expires| w.s.still(&agent, &p.access, expires).await;
            assert!(still(expires).await.is_ok());
            sqlx::query("UPDATE oauth_tokens SET expires_at = now() - interval '1 second'")
                .execute(&db)
                .await
                .unwrap();
            assert!(still(now()).await.is_ok(), "merely ran out");
            assert!(w.s.verify(&p.access).await.is_err());

            // With its connection everything ends.
            let p = connect().await;
            w.s.revoke_connections(&w.actor).await.unwrap();
            assert_eq!(w.tokens().await, 0);
            assert_eq!(code(w.refresh(&p.refresh).await), "invalid_grant");
            assert!(still(now()).await.unwrap_err().is(Kind::Unauthenticated));
            let rows = w.s.connections(&w.actor).await.unwrap();
            let d = &rows[0].data;
            assert!(d.revoked_at.is_some());
            let again = w.s.revoke_connection(&w.actor, d.id, d.version).await;
            assert!(again.unwrap_err().is(Kind::Precondition));
            // The client asks anew and gets another connection.
            connect().await;
            assert_eq!(w.s.connections(&w.actor).await.unwrap().len(), 2);
        })
        .await;
    }
}
