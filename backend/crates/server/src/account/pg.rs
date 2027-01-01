//! Stores accounts, sessions and invitations in PostgreSQL.

use mailgate_core::account::{self, Account, Identity, Invitation, Session};
use mailgate_core::kernel::{Error, Kind, Result, Time, Uuid, async_trait, refusal};
use sqlx::postgres::{PgArguments, PgRow};
use sqlx::query::Query;
use sqlx::{PgConnection, PgPool, Postgres, Row};

pub struct Store(pub PgPool);

macro_rules! accounts {
    ($rest:literal) => {
        concat!(
            "SELECT a.id, a.version, a.email, a.name, a.password_hash, a.is_admin, a.created_at, \
             a.disabled_at FROM accounts a ",
            $rest
        )
    };
}

macro_rules! invitations {
    ($rest:literal) => {
        concat!(
            "SELECT id, token_hash, created_by, email, created_at, expires_at, used_at, used_by \
             FROM invitations ",
            $rest
        )
    };
}

fn restore(row: &PgRow) -> Result<Account> {
    Ok(Account {
        id: row.try_get("id")?,
        version: row.try_get("version")?,
        email: row.try_get("email")?,
        name: row.try_get("name")?,
        password_hash: row.try_get("password_hash")?,
        admin: row.try_get("is_admin")?,
        created_at: row.try_get("created_at")?,
        disabled_at: row.try_get("disabled_at")?,
    })
}

fn restore_invitation(row: &PgRow) -> Result<Invitation> {
    Ok(Invitation {
        id: row.try_get("id")?,
        token_hash: row.try_get("token_hash")?,
        created_by: row.try_get("created_by")?,
        email: row.try_get("email")?,
        created_at: row.try_get("created_at")?,
        expires_at: row.try_get("expires_at")?,
        used_at: row.try_get("used_at")?,
        used_by: row.try_get("used_by")?,
    })
}

fn changed() -> Error {
    refusal(
        Kind::Conflict,
        "the account was changed in the meantime; try again",
    )
}

/// Runs an INSERT; a value that somebody has already is refused with `taken`.
async fn insert(
    db: &mut PgConnection,
    sql: Query<'_, Postgres, PgArguments>,
    taken: impl Into<String>,
) -> Result<()> {
    match sql.execute(db).await {
        Err(sqlx::Error::Database(d)) if d.is_unique_violation() => {
            Err(refusal(Kind::Exists, taken))
        }
        done => Ok(done.map(drop)?),
    }
}

fn new_account(a: &Account) -> Query<'_, Postgres, PgArguments> {
    sqlx::query(
        "INSERT INTO accounts (id, email, name, password_hash, is_admin, created_at) \
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(a.id)
    .bind(&a.email)
    .bind(&a.name)
    .bind(&a.password_hash)
    .bind(a.admin)
    .bind(a.created_at)
}

fn new_google(account: Uuid, id: &Identity, now: Time) -> Query<'_, Postgres, PgArguments> {
    sqlx::query(
        "INSERT INTO google_identities (subject, account_id, email, created_at) \
         VALUES ($1, $2, $3, $4)",
    )
    .bind(&id.subject)
    .bind(account)
    .bind(&id.email)
    .bind(now)
}

/// Writes what may change of an account, at the version it was read with.
/// Nothing changes if somebody changed it since.
async fn save(db: &mut PgConnection, a: &Account) -> Result<()> {
    let done = sqlx::query(
        "UPDATE accounts SET version = version + 1, password_hash = $3, disabled_at = $4 \
         WHERE id = $1 AND version = $2",
    )
    .bind(a.id)
    .bind(a.version)
    .bind(&a.password_hash)
    .bind(a.disabled_at)
    .execute(db)
    .await?;
    match done.rows_affected() {
        0 => Err(changed()),
        _ => Ok(()),
    }
}

impl Store {
    async fn found(&self, sql: Query<'_, Postgres, PgArguments>) -> Result<Account> {
        let row = sql.fetch_optional(&self.0).await?;
        let none = || refusal(Kind::NotFound, "there is no such account");
        restore(&row.ok_or_else(none)?)
    }
}

#[async_trait]
impl account::Store for Store {
    async fn insert(&self, a: &Account) -> Result<()> {
        let taken = format!("there is already an account for {}", a.email);
        let mut db = self.0.acquire().await?;
        insert(&mut db, new_account(a), taken).await
    }

    async fn by_id(&self, id: Uuid) -> Result<Account> {
        self.found(sqlx::query(accounts!("WHERE a.id = $1")).bind(id))
            .await
    }

    async fn by_email(&self, email: &str) -> Result<Account> {
        self.found(sqlx::query(accounts!("WHERE a.email = $1")).bind(email))
            .await
    }

    async fn by_session(&self, token_hash: &[u8], now: Time) -> Result<Account> {
        let sql = sqlx::query(accounts!(
            "JOIN sessions s ON s.account_id = a.id WHERE s.token_hash = $1 AND s.expires_at > $2"
        ));
        self.found(sql.bind(token_hash).bind(now)).await
    }

    async fn list(&self) -> Result<Vec<Account>> {
        let rows = sqlx::query(accounts!("ORDER BY a.email"));
        rows.fetch_all(&self.0).await?.iter().map(restore).collect()
    }

    async fn start_session(&self, s: &Session, version: i64) -> Result<()> {
        let mut tx = self.0.begin().await?;
        // The account's row first, as everywhere: no two wait for each other.
        // Its lock makes a change wait until the session is there to be ended.
        let done = sqlx::query(
            "INSERT INTO sessions (token_hash, account_id, created_at, expires_at) \
             SELECT $1::bytea, a.id, $2::timestamptz, $3::timestamptz \
             FROM accounts a WHERE a.id = $4 AND a.version = $5 FOR SHARE",
        )
        .bind(&s.token_hash)
        .bind(s.created_at)
        .bind(s.expires_at)
        .bind(s.account_id)
        .bind(version)
        .execute(&mut *tx)
        .await?;
        if done.rows_affected() == 0 {
            return Err(changed());
        }
        sqlx::query("DELETE FROM sessions WHERE expires_at <= $1")
            .bind(s.created_at)
            .execute(&mut *tx)
            .await?;
        Ok(tx.commit().await?)
    }

    async fn end_session(&self, token_hash: &[u8]) -> Result<()> {
        sqlx::query("DELETE FROM sessions WHERE token_hash = $1")
            .bind(token_hash)
            .execute(&self.0)
            .await?;
        Ok(())
    }

    async fn save_password(&self, a: &Account, keep: &[u8]) -> Result<()> {
        let mut tx = self.0.begin().await?;
        save(&mut tx, a).await?;
        sqlx::query("DELETE FROM sessions WHERE account_id = $1 AND token_hash <> $2")
            .bind(a.id)
            .bind(keep)
            .execute(&mut *tx)
            .await?;
        Ok(tx.commit().await?)
    }

    // The codes and tokens are the oauth module's rows; they go here because
    // everything has to end in one transaction
    // (specs/002-disable-accounts/plan.md).
    async fn end_access(&self, a: &Account, admins: usize) -> Result<()> {
        let mut tx = self.0.begin().await?;
        let active = sqlx::query(
            "SELECT id FROM accounts WHERE is_admin AND disabled_at IS NULL \
             ORDER BY id FOR NO KEY UPDATE",
        )
        .fetch_all(&mut *tx)
        .await?;
        if active.len() != admins {
            return Err(changed());
        }
        save(&mut tx, a).await?;
        for sql in [
            // Tokens being issued for them are stored first, so that they end too.
            "SELECT id FROM connections WHERE account_id = $1 ORDER BY id FOR UPDATE",
            "DELETE FROM oauth_tokens t USING connections c \
             WHERE c.id = t.connection_id AND c.account_id = $1",
            "DELETE FROM oauth_codes k USING connections c \
             WHERE c.id = k.connection_id AND c.account_id = $1",
            "DELETE FROM sessions WHERE account_id = $1",
        ] {
            sqlx::query(sql).bind(a.id).execute(&mut *tx).await?;
        }
        Ok(tx.commit().await?)
    }

    async fn insert_invitation(&self, i: &Invitation) -> Result<()> {
        sqlx::query(
            "INSERT INTO invitations (id, token_hash, created_by, email, created_at, expires_at, \
             used_at, used_by) VALUES ($1, $2, $3, $4, $5, $6, NULL, NULL)",
        )
        .bind(i.id)
        .bind(&i.token_hash)
        .bind(i.created_by)
        .bind(&i.email)
        .bind(i.created_at)
        .bind(i.expires_at)
        .execute(&self.0)
        .await?;
        Ok(())
    }

    async fn list_invitations(&self) -> Result<Vec<Invitation>> {
        let rows = sqlx::query(invitations!("ORDER BY id DESC"));
        let rows = rows.fetch_all(&self.0).await?;
        rows.iter().map(restore_invitation).collect()
    }

    async fn delete_invitation(&self, id: Uuid) -> Result<()> {
        let done = sqlx::query("DELETE FROM invitations WHERE id = $1 AND used_at IS NULL")
            .bind(id)
            .execute(&self.0)
            .await?;
        match done.rows_affected() {
            0 => Err(refusal(
                Kind::NotFound,
                "there is no unused invitation with this id",
            )),
            _ => Ok(()),
        }
    }

    async fn invitation_by_token(&self, token_hash: &[u8]) -> Result<Invitation> {
        let row = sqlx::query(invitations!("WHERE token_hash = $1")).bind(token_hash);
        let row = row.fetch_optional(&self.0).await?;
        let none = || refusal(Kind::NotFound, "there is no such invitation");
        restore_invitation(&row.ok_or_else(none)?)
    }

    async fn join(
        &self,
        a: &Account,
        invitation: Option<Uuid>,
        google: Option<&Identity>,
        s: &Session,
    ) -> Result<()> {
        let mut tx = self.0.begin().await?;
        let taken = format!(
            "there is already an account for {}; sign in instead",
            a.email
        );
        insert(&mut tx, new_account(a), taken).await?;
        if let Some(id) = invitation {
            let done = sqlx::query(
                "UPDATE invitations SET used_at = $1, used_by = $2 \
                 WHERE id = $3 AND used_at IS NULL",
            )
            .bind(a.created_at)
            .bind(a.id)
            .bind(id)
            .execute(&mut *tx)
            .await?;
            if done.rows_affected() == 0 {
                return Err(refusal(
                    Kind::Conflict,
                    "the invitation was used in the meantime",
                ));
            }
        }
        if let Some(id) = google {
            let taken = "this Google account is already linked to another account";
            insert(&mut tx, new_google(a.id, id, a.created_at), taken).await?;
        }
        sqlx::query(
            "INSERT INTO sessions (token_hash, account_id, created_at, expires_at) \
             VALUES ($1, $2, $3, $4)",
        )
        .bind(&s.token_hash)
        .bind(s.account_id)
        .bind(s.created_at)
        .bind(s.expires_at)
        .execute(&mut *tx)
        .await?;
        Ok(tx.commit().await?)
    }

    async fn by_google(&self, subject: &str) -> Result<Account> {
        let sql = sqlx::query(accounts!(
            "JOIN google_identities g ON g.account_id = a.id WHERE g.subject = $1"
        ));
        self.found(sql.bind(subject)).await
    }

    async fn link_google(&self, account: Uuid, id: &Identity, now: Time) -> Result<()> {
        let taken = "a Google account is already linked; unlink it first, or this Google account \
                     belongs to somebody else";
        let mut db = self.0.acquire().await?;
        insert(&mut db, new_google(account, id, now), taken).await
    }

    async fn unlink_google(&self, account: Uuid) -> Result<()> {
        sqlx::query("DELETE FROM google_identities WHERE account_id = $1")
            .bind(account)
            .execute(&self.0)
            .await?;
        Ok(())
    }

    async fn google_of(&self, account: Uuid) -> Result<String> {
        let email = sqlx::query_scalar("SELECT email FROM google_identities WHERE account_id = $1")
            .bind(account)
            .fetch_optional(&self.0)
            .await?;
        email.ok_or_else(|| refusal(Kind::NotFound, "no Google account is linked"))
    }
}

#[cfg(test)]
mod tests {
    use account::Store as _;
    use mailgate_core::kernel::{Actor, Duration};
    use time::macros::datetime;

    use super::*;
    use crate::db::testdb;

    const NOW: Time = datetime!(2026-01-02 03:04:05.678901 UTC);

    fn account(email: &str, admin: bool) -> Account {
        Account {
            id: Uuid::now_v7(),
            version: 1,
            email: email.into(),
            name: "A".into(),
            password_hash: "h".into(),
            admin,
            created_at: NOW,
            disabled_at: None,
        }
    }

    fn session(token: &str, a: &Account) -> Session {
        Session {
            token_hash: token.into(),
            account_id: a.id,
            created_at: NOW,
            expires_at: NOW + Duration::HOUR,
        }
    }

    fn kind<T>(done: Result<T>) -> Option<Kind> {
        done.err()
            .map(|e| e.kind().unwrap_or_else(|| panic!("{e}")))
    }

    #[tokio::test]
    async fn accounts_and_sessions() {
        testdb::with(async |pool| {
            let s = Store(pool);
            let mut a = account("a@example.org", false);
            s.insert(&a).await.unwrap();
            let twin = account("a@example.org", false);
            assert_eq!(kind(s.insert(&twin).await), Some(Kind::Exists));
            assert_eq!(s.by_id(a.id).await.unwrap(), a);
            let nobody = s.by_email("b@example.org").await;
            assert_eq!(kind(nobody), Some(Kind::NotFound));

            let signed_in =
                async |token: &str, at: Time| match s.by_session(token.as_bytes(), at).await {
                    Err(e) if e.is(Kind::NotFound) => false,
                    found => found.unwrap().id == a.id,
                };
            for token in ["one", "two"] {
                s.start_session(&session(token, &a), 1).await.unwrap();
            }
            assert!(signed_in("one", NOW).await && !signed_in("other", NOW).await);
            assert!(!signed_in("one", NOW + Duration::HOUR).await, "expired");

            a.password_hash = "new".into();
            s.save_password(&a, b"two").await.unwrap();
            assert!(!signed_in("one", NOW).await && signed_in("two", NOW).await);
            let saved = s.by_email(&a.email).await.unwrap();
            assert_eq!((saved.password_hash.as_str(), saved.version), ("new", 2));

            // What was decided on the old state does not count any more.
            let late = s.start_session(&session("late", &a), a.version).await;
            assert_eq!(kind(late), Some(Kind::Conflict));
            assert!(!signed_in("late", NOW).await);
            let again = s.save_password(&a, b"two").await;
            assert_eq!(kind(again), Some(Kind::Conflict));

            s.end_session(b"two").await.unwrap();
            assert!(!signed_in("two", NOW).await);
        })
        .await;
    }

    /// Two admins who disable themselves at the same moment both counted two.
    #[tokio::test]
    async fn one_admin_stays() {
        testdb::with(async |pool| {
            let s = Store(pool);
            let mut both = ["a@example.org", "b@example.org"].map(|email| account(email, true));
            let admin = Actor {
                admin: true,
                ..Actor::default()
            };
            for a in &mut both {
                s.insert(a).await.unwrap();
                s.start_session(&session(&a.email, a), 1).await.unwrap();
                a.disable(&admin, 2, NOW).unwrap();
            }
            let (one, two) = tokio::join!(s.end_access(&both[0], 2), s.end_access(&both[1], 2));
            let (one, two) = (kind(one), kind(two));
            assert!(
                [(None, Some(Kind::Conflict)), (Some(Kind::Conflict), None)].contains(&(one, two)),
                "one must go through and one not: {one:?}, {two:?}"
            );
            for (a, done) in both.iter().zip([one, two]) {
                let there = s.by_session(a.email.as_bytes(), NOW).await;
                let ended = done.is_none().then_some(Kind::NotFound);
                assert_eq!(kind(there), ended, "its session");
                assert_eq!(s.by_id(a.id).await.unwrap().active(), done.is_some());
            }
        })
        .await;
    }

    #[tokio::test]
    async fn invitations_and_google() {
        testdb::with(async |pool| {
            let s = Store(pool);
            let admin = account("admin@example.org", true);
            s.insert(&admin).await.unwrap();
            let actor = Actor {
                id: admin.id,
                admin: true,
                ..Actor::default()
            };
            let invite = async |token: &str, email: &str| {
                let hash = token.as_bytes().to_vec();
                let i = Invitation::new(Uuid::now_v7(), &actor, hash, email, NOW).unwrap();
                s.insert_invitation(&i).await.unwrap();
                i
            };
            let first = invite("first", "a@example.org").await;
            let second = invite("second", "").await;
            let list = s.list_invitations().await.unwrap();
            assert_eq!(list, [second.clone(), first.clone()], "newest first");
            assert_eq!(s.invitation_by_token(b"first").await.unwrap(), first);
            s.delete_invitation(second.id).await.unwrap();
            let gone = s.delete_invitation(second.id).await;
            assert_eq!(kind(gone), Some(Kind::NotFound));

            let a = account("a@example.org", false);
            let google = Identity {
                subject: "g-1".into(),
                email: "a@gmail.example".into(),
                name: "A".into(),
            };
            let join = async |a: &Account, invitation, google| {
                let started = session(&a.email, a);
                kind(s.join(a, invitation, google, &started).await)
            };
            assert_eq!(join(&a, Some(first.id), Some(&google)).await, None);
            let used = s.invitation_by_token(b"first").await.unwrap();
            assert_eq!((used.used_at, used.used_by), (Some(NOW), Some(a.id)));
            let gone = s.delete_invitation(first.id).await;
            assert_eq!(kind(gone), Some(Kind::NotFound), "it was used");
            assert_eq!(s.by_google("g-1").await.unwrap(), a);
            assert_eq!(s.google_of(a.id).await.unwrap(), google.email);
            assert!(s.by_session(a.email.as_bytes(), NOW).await.is_ok());

            // All or nothing.
            let b = account("b@example.org", false);
            let spent = join(&b, Some(first.id), None).await;
            assert_eq!(spent, Some(Kind::Conflict));
            assert_eq!(join(&b, None, Some(&google)).await, Some(Kind::Exists));
            assert_eq!(kind(s.by_id(b.id).await), Some(Kind::NotFound));
            let twin = account("a@example.org", false);
            assert_eq!(join(&twin, None, None).await, Some(Kind::Exists));

            let linked = s.link_google(admin.id, &google, NOW).await;
            assert_eq!(kind(linked), Some(Kind::Exists));
            s.unlink_google(a.id).await.unwrap();
            assert_eq!(kind(s.google_of(a.id).await), Some(Kind::NotFound));
            s.link_google(admin.id, &google, NOW).await.unwrap();
            assert_eq!(s.by_google("g-1").await.unwrap(), admin);
        })
        .await;
    }
}
