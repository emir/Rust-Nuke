//! Content: pages written by administrators, with or without a category.
use crate::{ctx::Ctx, error::Result, i18n::{filters, t}, members::page_html, text, web};
use askama::Template;
use axum::{Router, extract::{Path, Query}, routing::get};
use std::collections::HashMap;

const MODULE: &str = "Content";
pub fn router() -> Router {
    Router::new()
        .route("/content", get(async |ctx: Ctx| { web::enter(&ctx, MODULE).await?; ctx.html(&t("Content"), &home(&ctx).await?).await }))
        .route("/content/category/{id}", get(category)).route("/content/{id}", get(page))
}

pub struct Category { pub id: i64, pub title: String, pub description: String, pub pages: i64 }
impl Category { fn html(&self) -> String { page_html(&self.description) } }
#[derive(Default)]
pub struct Page {
    pub id: i64, pub category_id: Option<i64>, pub category: Option<String>, pub title: String, pub subtitle: String, pub header: String, pub body: String, pub footer: String,
    pub signature: String, pub active: bool, pub reads: i64, pub created_at: i64,
}

impl Page {
    pub fn is_in(&self, category: impl std::borrow::Borrow<i64>) -> bool { self.category_id == Some(*category.borrow()) }
}

/// `pages` counts the active ones.
pub async fn categories(ctx: &Ctx) -> Result<Vec<Category>> {
    Ok(sqlx::query_as!(Category,
        r#"SELECT id, title, description, (SELECT COUNT(*) FROM pages p WHERE p.category_id = c.id AND active) AS "pages!: i64" FROM page_categories c ORDER BY title COLLATE NOCASE"#
    ).fetch_all(&ctx.app.db).await?)
}
pub async fn pages(ctx: &Ctx) -> Result<Vec<Page>> {
    Ok(sqlx::query_as!(Page,
        r#"SELECT p.id, category_id, c.title AS "category?", p.title, subtitle, header, body, footer, signature, active, reads, created_at
           FROM pages p LEFT JOIN page_categories c ON c.id = p.category_id ORDER BY created_at, p.id"#
    ).fetch_all(&ctx.app.db).await?)
}
pub async fn find(ctx: &Ctx, id: i64) -> Result<Option<Page>> { Ok(pages(ctx).await?.into_iter().find(|p| p.id == id)) }

#[derive(Template)]
#[template(path = "content/index.html")]
struct Index<'a> { site: &'a str, categories: Vec<Category>, active: Vec<Page>, inactive: Vec<Page>, admin: bool, back: bool }

async fn list(ctx: &Ctx, only: Option<i64>, categories: Vec<Category>) -> Result<String> {
    let admin = ctx.manages(MODULE);
    let (active, mut inactive): (Vec<_>, Vec<_>) = pages(ctx).await?.into_iter().filter(|p| p.category_id == only).partition(|p| p.active);
    if !admin { inactive.clear() }
    Ok(Index { site: &ctx.settings.site_name, categories, active, inactive, admin, back: only.is_some() }.render()?)
}
pub async fn home(ctx: &Ctx) -> Result<String> {
    let categories = categories(ctx).await?.into_iter().filter(|c| c.pages > 0).collect();
    list(ctx, None, categories).await
}
async fn category(ctx: Ctx, Path(id): Path<i64>) -> Result {
    web::enter(&ctx, MODULE).await?;
    let Some(c) = categories(&ctx).await?.into_iter().find(|c| c.id == id) else { return web::not_found(&ctx).await };
    ctx.html(&format!("{}: {}", t("Content"), c.title), &list(&ctx, Some(id), vec![]).await?).await
}

#[derive(Template)]
#[template(path = "content/page.html")]
struct Show<'a> { site: &'a str, p: &'a Page, html: String, page: i64, pages: i64 }
impl Show<'_> {
    fn html_of(&self, text: &str) -> String { page_html(text) }
    fn date(&self) -> String { text::short_date(self.p.created_at, "%Y-%m-%d") }
}
async fn page(ctx: Ctx, Path(id): Path<i64>, Query(q): Query<HashMap<String, String>>) -> Result {
    web::enter(&ctx, MODULE).await?;
    let Some(mut p) = find(&ctx, id).await?.filter(|p| p.active || ctx.manages(MODULE)) else {
        let page = ctx.page(&t("Content"), Missing).await?;
        return Ok(axum::response::IntoResponse::into_response((axum::http::StatusCode::NOT_FOUND, page)));
    };
    let body = std::mem::take(&mut p.body);
    let (part, page, pages) = text::page_of(&body, q.get("page").and_then(|n| n.parse().ok()).unwrap_or(1));
    if page == 1 {
        sqlx::query!("UPDATE pages SET reads = reads + 1 WHERE id = ?", id).execute(&ctx.app.db).await?;
        p.reads += 1;
    }
    ctx.page(&p.title, Show { site: &ctx.settings.site_name, p: &p, html: page_html(part), page, pages }).await
}
#[derive(Template)]
#[template(source = r#"<section class="table-box">
<p>{{ "Sorry... This page doesn't exist."|t }}</p>
</section>"#, ext = "html")]
struct Missing;
