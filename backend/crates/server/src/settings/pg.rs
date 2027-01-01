//! Stores the settings of the installation in PostgreSQL.

use mailgate_core::kernel::{Kind, Result, async_trait, refusal};
use mailgate_core::settings::{self, Data, Values};
use sqlx::{PgPool, Row};

pub struct Store(PgPool);

impl Store {
    pub fn new(db: PgPool) -> Store {
        Store(db)
    }
}

/// What is not set is NULL in the table.
fn null(n: i32) -> Option<i32> {
    (n != 0).then_some(n)
}

#[async_trait]
impl settings::Store for Store {
    async fn get(&self) -> Result<Data> {
        let row = sqlx::query(
            "SELECT version, max_attachment_mb, share_links, max_link_gb, keep_days, \
             keep_after_days, space_gb, updated_at FROM platform_settings",
        );
        let Some(row) = row.fetch_optional(&self.0).await? else {
            return Ok(Data::default());
        };
        let number = |column: &str| -> sqlx::Result<i32> {
            Ok(row.try_get::<Option<i32>, _>(column)?.unwrap_or_default())
        };
        Ok(Data {
            version: row.try_get("version")?,
            chosen: Values {
                max_attachment_mb: number("max_attachment_mb")?,
                share_links: row.try_get("share_links")?,
                max_link_gb: number("max_link_gb")?,
                keep_days: number("keep_days")?,
                keep_after_days: number("keep_after_days")?,
                space_gb: number("space_gb")?,
            },
            updated_at: row.try_get("updated_at")?,
        })
    }

    async fn save(&self, mut d: Data) -> Result<Data> {
        let sql = match d.version {
            0 => {
                "INSERT INTO platform_settings (version, max_attachment_mb, share_links, \
                 max_link_gb, keep_days, keep_after_days, space_gb, updated_at) \
                 VALUES ($1 + 1, $2, $3, $4, $5, $6, $7, $8) ON CONFLICT (only_row) DO NOTHING"
            }
            _ => {
                "UPDATE platform_settings SET version = version + 1, max_attachment_mb = $2, \
                 share_links = $3, max_link_gb = $4, keep_days = $5, keep_after_days = $6, \
                 space_gb = $7, updated_at = $8 WHERE version = $1"
            }
        };
        let save = sqlx::query(sql)
            .bind(d.version)
            .bind(null(d.chosen.max_attachment_mb))
            .bind(d.chosen.share_links)
            .bind(null(d.chosen.max_link_gb))
            .bind(null(d.chosen.keep_days))
            .bind(null(d.chosen.keep_after_days))
            .bind(null(d.chosen.space_gb))
            .bind(d.updated_at);
        if save.execute(&self.0).await?.rows_affected() == 0 {
            return Err(refusal(
                Kind::Conflict,
                "the settings were changed in the meantime; reload them",
            ));
        }
        d.version += 1;
        Ok(d)
    }
}

#[cfg(test)]
mod tests {
    use settings::Store as _;
    use time::macros::datetime;

    use super::*;
    use crate::db::testdb;

    #[tokio::test]
    async fn round_trip_and_version() {
        testdb::with(async |db| {
            let s = Store::new(db.clone());
            assert_eq!(s.get().await.unwrap(), Data::default());
            let mut d = Data {
                version: 0,
                chosen: Values {
                    max_attachment_mb: 40,
                    keep_days: 14,
                    ..Values::default()
                },
                updated_at: Some(datetime!(2026-12-29 12:00:00.000678 UTC)),
            };
            for version in 1..=2 {
                d = s.save(d).await.unwrap();
                assert_eq!(d.version, version);
                assert_eq!(s.get().await.unwrap(), d);
                d.chosen = Values {
                    share_links: true,
                    max_link_gb: 1,
                    keep_after_days: 3,
                    space_gb: 9,
                    ..Values::default()
                };
            }
            let unset = "SELECT count(*) FROM platform_settings WHERE keep_days IS NULL";
            let unset: i64 = sqlx::query_scalar(unset).fetch_one(&db).await.unwrap();
            assert_eq!(unset, 1);
            // Somebody was faster, with the first settings or with later ones.
            for version in [0, 1] {
                let e = s.save(Data { version, ..d }).await.unwrap_err();
                assert!(e.is(Kind::Conflict), "{version}: {e}");
            }
        })
        .await;
    }
}
