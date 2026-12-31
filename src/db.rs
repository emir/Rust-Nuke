use crate::modules;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions};
use std::{path::Path, time::Duration};

pub type Tx = sqlx::Transaction<'static, sqlx::Sqlite>;

pub async fn open(file: &Path) -> Result<SqlitePool, Box<dyn std::error::Error + Send + Sync>> {
    let options = SqliteConnectOptions::new()
        .filename(file)
        .create_if_missing(true)
        .foreign_keys(true)
        .journal_mode(SqliteJournalMode::Wal)
        .busy_timeout(Duration::from_secs(5));
    let pool = SqlitePoolOptions::new().max_connections(8).connect_with(options).await?;
    sqlx::migrate!().run(&pool).await?;
    // Modules are compiled in: register the ones this database has not seen yet.
    for m in modules::ALL {
        let audience = m.audience.as_str();
        sqlx::query!(
            "INSERT INTO modules (name, title, active, audience) VALUES (?, ?, ?, ?) ON CONFLICT DO NOTHING",
            m.name, m.title, m.active, audience
        )
        .execute(&pool)
        .await?;
    }
    Ok(pool)
}

/// A transaction that takes the write lock at once, so two writers queue up instead of failing.
pub async fn write(pool: &SqlitePool) -> sqlx::Result<Tx> {
    pool.begin_with("BEGIN IMMEDIATE").await
}

pub fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}
