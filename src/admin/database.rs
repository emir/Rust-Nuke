//! The data file: referers, backup and optimization.
use super::go;
use crate::{ctx::SuperCtx, error::Result, i18n::{filters, t}};
use askama::Template;
use axum::{Router, body::Body, http::header, response::IntoResponse, routing::get};
use sqlx::SqlitePool;
use std::collections::BTreeMap;

pub fn router() -> Router {
    Router::new().route("/referers", get(referers).post(forget)).route("/backup", get(backup)).route("/optimize", get(optimize))
}

#[derive(Template)]
#[template(path = "admin/referers.html")]
struct Referers { list: Vec<(i64, String)> }
async fn referers(SuperCtx(ctx): SuperCtx) -> Result {
    let list = sqlx::query!("SELECT id, url FROM referers ORDER BY id").fetch_all(&ctx.app.db).await?.into_iter().map(|r| (r.id, r.url)).collect();
    ctx.page(&t("HTTP Referers"), Referers { list }).await
}
async fn forget(SuperCtx(ctx): SuperCtx) -> Result {
    sqlx::query!("DELETE FROM referers").execute(&ctx.app.db).await?;
    go("/admin")
}

/// A copy of the whole data file. It is complete even while others are writing.
async fn backup(SuperCtx(ctx): SuperCtx) -> Result {
    let copy = ctx.app.config.data_dir.join(format!("backup-{}.tmp", crate::auth::random_text(12)?));
    let made = sqlx::query("VACUUM INTO ?").bind(copy.to_string_lossy()).execute(&ctx.app.db).await;
    // Once open, the file can lose its name: it is gone when the download ends, however that happens.
    let file = tokio::fs::File::open(&copy).await;
    tokio::fs::remove_file(&copy).await.ok();
    made?;
    let file = file?;
    let name = format!("attachment; filename=\"rustnuke-{}.db\"", crate::text::short_date(crate::db::now(), "%Y-%m-%d"));
    Ok((
        [(header::CONTENT_TYPE, "application/vnd.sqlite3".to_owned()), (header::CONTENT_DISPOSITION, name), (header::CACHE_CONTROL, "no-store".to_owned())],
        Body::from_stream(tokio_util::io::ReaderStream::with_capacity(file, 64 * 1024)),
    ).into_response())
}

struct Table { name: String, size: i64, saved: i64 }
impl Table {
    fn size(&self) -> String { format!("{:.1} Kb", self.size as f64 / 1024.0) }
    fn saved(&self) -> String { kb(self.saved) }
}
/// "4 Kb", "2.1 Kb"
fn kb(bytes: i64) -> String { format!("{} Kb", (bytes as f64 / 102.4).round() / 10.0) }

/// Bytes each table takes with its indexes, and the space deleted data has left behind.
async fn sizes(db: &SqlitePool) -> Result<BTreeMap<String, i64>> {
    let mut all: BTreeMap<String, i64> = sqlx::query_as::<_, (String, i64)>(
        "SELECT COALESCE(s.tbl_name, d.name), SUM(d.pgsize) FROM dbstat d LEFT JOIN sqlite_schema s ON s.name = d.name WHERE d.aggregate = TRUE GROUP BY 1"
    ).fetch_all(db).await?.into_iter().collect();
    let free: i64 = sqlx::query_scalar("SELECT freelist_count * page_size FROM pragma_freelist_count, pragma_page_size").fetch_one(db).await?;
    all.insert(FREE.into(), free);
    Ok(all)
}
/// Sorts before the names of tables.
const FREE: &str = "(deleted data)";

#[derive(Template)]
#[template(path = "admin/optimize.html")]
struct Optimize { tables: Vec<Table>, saved: String, runs: i64, total: String }
async fn optimize(SuperCtx(ctx): SuperCtx) -> Result {
    let db = &ctx.app.db;
    let before = sizes(db).await?;
    sqlx::query("VACUUM").execute(db).await?;
    sqlx::query("PRAGMA optimize").execute(db).await?;
    // The write-ahead log now holds the whole new file: put it where it belongs.
    sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)").execute(db).await?;
    let mut after = sizes(db).await?;
    let tables: Vec<Table> = before.into_iter().map(|(name, old)| {
        let size = after.remove(&name).unwrap_or(0);
        Table { name, size, saved: (old - size).max(0) }
    }).collect();
    let saved: i64 = tables.iter().map(|t| t.saved).sum();
    ctx.app.change_settings(|s| { s.optimize_runs += 1; s.optimize_saved += saved }).await?;
    let s = ctx.app.settings();
    ctx.page(&t("Database Optimization"), Optimize { tables, saved: kb(saved), runs: s.optimize_runs, total: kb(s.optimize_saved) }).await
}
