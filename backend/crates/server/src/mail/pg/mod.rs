//! Stores mail in PostgreSQL: one file for each port, and here what they
//! share.

mod drafts;
mod mailboxes;
mod shared;
mod uploads;

pub use drafts::DraftRows;
pub use mailboxes::Mailboxes;
pub use shared::SharedRows;
pub use uploads::UploadRows;

use mailgate_core::kernel::{Result, fault};
use sqlx::Row;
use sqlx::postgres::PgRow;

/// Reads a word that stands for a value. The tables allow no unknown ones.
fn word<T>(row: &PgRow, column: &str, parse: fn(&str) -> Option<T>) -> Result<T> {
    let word: &str = row.try_get(column)?;
    parse(word).ok_or_else(|| fault(format!("unknown {column} {word:?} in the database")))
}

#[cfg(test)]
mod tests {
    use mailgate_core::kernel::{Actor, Duration, Time, Uuid};
    use sqlx::PgPool;

    /// Times with microseconds, as the database keeps them.
    pub fn at(seconds: i64) -> Time {
        Time::from_unix_timestamp(1_798_545_600 + seconds).unwrap() + Duration::microseconds(678)
    }

    pub async fn account(db: &PgPool) -> Actor {
        let id = Uuid::now_v7();
        let sql = "INSERT INTO accounts (id, email, name, password_hash, is_admin, created_at) \
                   VALUES ($1, $2, 'A', '', false, now())";
        let insert = sqlx::query(sql).bind(id).bind(format!("{id}@example.org"));
        insert.execute(db).await.unwrap();
        Actor {
            id,
            ..Actor::default()
        }
    }

    pub async fn run(db: &PgPool, sql: &'static str) {
        sqlx::query(sql).execute(db).await.unwrap();
    }

    pub async fn count(db: &PgPool, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql).fetch_one(db).await.unwrap()
    }
}
