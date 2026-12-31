//! Members marked with a karma. Comments waiting for approval join in with the news.
use crate::{ctx::{Ctx, SuperCtx}, error::Result, i18n::{filters, t}, members::KARMA};
use askama::Template;
use axum::{Router, routing::get};

pub fn router() -> Router {
    Router::new()
        .route("/moderation", get(async |s: SuperCtx| page(s.0, false).await))
        .route("/moderation/users", get(async |s: SuperCtx| page(s.0, true).await))
}

struct Marked { karma: usize, label: &'static str, users: Vec<String> }

#[derive(Template)]
#[template(path = "admin/moderation.html")]
struct Page { count: usize, lists: Vec<Marked>, show: bool }

async fn page(ctx: Ctx, show: bool) -> Result {
    let marked = sqlx::query!("SELECT username, karma FROM users WHERE karma > 0 ORDER BY username").fetch_all(&ctx.app.db).await?;
    let lists = (1..=3).map(|k| Marked {
        karma: k, label: KARMA[k].0, users: marked.iter().filter(|m| m.karma == k as i64).map(|m| m.username.clone()).collect(),
    }).collect();
    ctx.page(&t("Moderation"), Page { count: marked.len(), lists, show }).await
}
