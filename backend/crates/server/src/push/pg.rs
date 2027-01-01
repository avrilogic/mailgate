//! Stores push subscriptions in PostgreSQL.

use mailgate_core::kernel::{Actor, Result, Time, Uuid, async_trait};
use mailgate_core::push::{self, Subscription};
use sqlx::PgPool;

pub struct Store(pub PgPool);

#[async_trait]
impl push::Store for Store {
    async fn save(&self, s: &Subscription, most: i64) -> Result<()> {
        let mut tx = self.0.begin().await?;
        sqlx::query(
            "INSERT INTO push_subscriptions \
             (id, account_id, endpoint, p256dh, auth, user_agent, created_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7) \
             ON CONFLICT (endpoint) DO UPDATE SET account_id = EXCLUDED.account_id, \
             p256dh = EXCLUDED.p256dh, auth = EXCLUDED.auth, user_agent = EXCLUDED.user_agent, \
             created_at = EXCLUDED.created_at",
        )
        .bind(s.id)
        .bind(s.account_id)
        .bind(&s.endpoint)
        .bind(&s.p256dh)
        .bind(&s.auth)
        .bind(&s.user_agent)
        .bind(s.created_at)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "DELETE FROM push_subscriptions p WHERE p.account_id = $1 AND p.id NOT IN ( \
             SELECT k.id FROM push_subscriptions k WHERE k.account_id = $1 \
             ORDER BY k.created_at DESC LIMIT $2)",
        )
        .bind(s.account_id)
        .bind(most)
        .execute(&mut *tx)
        .await?;
        Ok(tx.commit().await?)
    }

    async fn delete(&self, actor: &Actor, endpoint: &str) -> Result<()> {
        sqlx::query("DELETE FROM push_subscriptions WHERE account_id = $1 AND endpoint = $2")
            .bind(actor.id)
            .bind(endpoint)
            .execute(&self.0)
            .await?;
        Ok(())
    }

    async fn for_account(&self, account: Uuid) -> Result<Vec<Subscription>> {
        type Row = (Uuid, String, String, String, String, Time);
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT id, endpoint, p256dh, auth, user_agent, created_at \
             FROM push_subscriptions WHERE account_id = $1",
        )
        .bind(account)
        .fetch_all(&self.0)
        .await?;
        let restore = |(id, endpoint, p256dh, auth, user_agent, created_at)| Subscription {
            id,
            account_id: account,
            endpoint,
            p256dh,
            auth,
            user_agent,
            created_at,
        };
        Ok(rows.into_iter().map(restore).collect())
    }

    async fn gone(&self, id: Uuid) -> Result<()> {
        sqlx::query("DELETE FROM push_subscriptions WHERE id = $1")
            .bind(id)
            .execute(&self.0)
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use mailgate_core::kernel::Duration;
    use mailgate_core::push::Store as _;
    use time::macros::datetime;

    use super::*;
    use crate::db::testdb;

    #[tokio::test]
    async fn subscriptions() {
        testdb::with(async |pool| {
            let now = datetime!(2026-12-15 12:00 UTC);
            let [a, b] = [Uuid::now_v7(), Uuid::now_v7()].map(|id| Actor {
                id,
                ..Actor::default()
            });
            for account in [&a, &b] {
                sqlx::query(
                    "INSERT INTO accounts (id, email, name, password_hash, is_admin, created_at) \
                     VALUES ($1, $1::text || '@x.test', 'A', '', false, $2)",
                )
                .bind(account.id)
                .bind(now)
                .execute(&pool)
                .await
                .unwrap();
            }
            let s = Store(pool);
            let device = |account: &Actor, endpoint: &str, minute| Subscription {
                id: Uuid::now_v7(),
                account_id: account.id,
                endpoint: endpoint.into(),
                p256dh: "k".into(),
                auth: "a".into(),
                user_agent: "UA".into(),
                created_at: now + Duration::minutes(minute),
            };
            let list = async |account: &Actor| {
                let mut all = s.for_account(account.id).await.unwrap();
                all.sort_by_key(|s| s.created_at);
                all
            };
            let devices = [("one", 1), ("two", 2), ("three", 3)];
            let devices = devices.map(|(endpoint, minute)| device(&a, endpoint, minute));
            for d in &devices {
                s.save(d, 2).await.unwrap();
            }
            assert_eq!(list(&a).await, devices[1..], "the newest two");

            // Whoever signs in next at the same browser takes it over.
            s.save(&device(&b, "three", 9), 2).await.unwrap();
            assert_eq!(list(&a).await, devices[1..2]);
            s.delete(&a, "three").await.unwrap();
            assert_eq!(list(&b).await.len(), 1, "somebody else's stays");
            s.delete(&b, "three").await.unwrap();
            s.gone(devices[1].id).await.unwrap();
            assert!(list(&a).await.is_empty() && list(&b).await.is_empty());
        })
        .await;
    }
}
