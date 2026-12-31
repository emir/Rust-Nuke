//! Categories of stories.
use super::need;
use crate::{ctx::{AdminCtx, Ctx, Fields}, db, error::Result, i18n::{filters, t}, members::cut, news::MODULE, web::{self, Notice}};
use askama::Template;
use axum::{Router, extract::{Path, Query}, routing::get};
use std::collections::HashMap;

pub fn router() -> Router {
    Router::new()
        .route("/news/categories/add", get(add_form).post(add))
        .route("/news/categories/edit", get(edit).post(save))
        .route("/news/categories/delete", get(choose_delete).post(delete))
        .route("/news/categories/{id}/move", get(move_form).post(move_stories))
}

pub async fn names(ctx: &Ctx) -> Result<Vec<(i64, String)>> {
    Ok(sqlx::query!("SELECT id, title FROM categories ORDER BY title").fetch_all(&ctx.app.db).await?.into_iter().map(|r| (r.id, r.title)).collect())
}
async fn find(ctx: &Ctx, id: i64) -> Result<String> {
    match sqlx::query_scalar!("SELECT title FROM categories WHERE id = ?", id).fetch_optional(&ctx.app.db).await? {
        Some(title) => Ok(title),
        None => Err(web::not_found(ctx).await?.into()),
    }
}

/// Every step is one short form.
enum Step { Add, Choose, Rename { id: i64, title: String }, Delete, Full { id: i64, title: String, stories: i64 }, Move { title: String } }
#[derive(Template)]
#[template(path = "admin/category.html")]
struct Page { step: Step, categories: Vec<(i64, String)> }

async fn page(ctx: &Ctx, step: Step) -> Result {
    let mut categories = names(ctx).await?;
    if let Step::Move { title } = &step { categories.retain(|c| c.1 != *title) }
    ctx.page(&t("Categories Administration"), Page { step, categories }).await
}
async fn say(ctx: &Ctx, text: &str, back: &str) -> Result {
    let title = t("Categories Administration");
    ctx.page(&title, Notice { title: &title, text: t(text), back }).await
}

async fn add_form(AdminCtx(ctx, _): AdminCtx) -> Result { need(&ctx, MODULE).await?; page(&ctx, Step::Add).await }

/// Stores a name; `None` creates a category.
async fn store(ctx: &Ctx, id: Option<i64>, title: &str, back: &str) -> Result {
    let title = cut(title, 20);
    if title.is_empty() { return say(ctx, "You must complete all compulsory fields", back).await }
    let mut tx = db::write(&ctx.app.db).await?;
    if sqlx::query_scalar!(r#"SELECT EXISTS (SELECT 1 FROM categories WHERE title = ? AND id IS NOT ?) AS "e!: bool""#, title, id).fetch_one(&mut *tx).await? {
        drop(tx); return say(ctx, "This Category already exists!", back).await;
    }
    match id {
        Some(id) => sqlx::query!("UPDATE categories SET title = ? WHERE id = ?", title, id).execute(&mut *tx).await?,
        None => sqlx::query!("INSERT INTO categories (title) VALUES (?)", title).execute(&mut *tx).await?,
    };
    tx.commit().await?;
    say(ctx, if id.is_some() { "Category Saved!" } else { "New Category Added!" }, "/admin/news").await
}
async fn add(AdminCtx(ctx, _): AdminCtx, form: Fields) -> Result {
    need(&ctx, MODULE).await?;
    store(&ctx, None, form.get("title"), "/admin/news/categories/add").await
}

async fn edit(AdminCtx(ctx, _): AdminCtx, Query(q): Query<HashMap<String, String>>) -> Result {
    need(&ctx, MODULE).await?;
    let Some(id) = q.get("id").and_then(|i| i.parse().ok()) else { return page(&ctx, Step::Choose).await };
    let title = find(&ctx, id).await?;
    page(&ctx, Step::Rename { id, title }).await
}
async fn save(AdminCtx(ctx, _): AdminCtx, form: Fields) -> Result {
    need(&ctx, MODULE).await?;
    let id = form.int("id");
    find(&ctx, id).await?;
    store(&ctx, Some(id), form.get("title"), &format!("/admin/news/categories/edit?id={id}")).await
}

async fn choose_delete(AdminCtx(ctx, _): AdminCtx) -> Result { need(&ctx, MODULE).await?; page(&ctx, Step::Delete).await }
/// A category with stories is only deleted once it is clear what happens to them.
async fn delete(AdminCtx(ctx, _): AdminCtx, form: Fields) -> Result {
    need(&ctx, MODULE).await?;
    let id = form.int("id");
    let title = find(&ctx, id).await?;
    let mut tx = db::write(&ctx.app.db).await?;
    let stories = sqlx::query_scalar!(r#"SELECT COUNT(*) AS "n!: i64" FROM stories WHERE category_id = ?"#, id).fetch_one(&mut *tx).await?;
    if stories > 0 && !form.yes("all") { drop(tx); return page(&ctx, Step::Full { id, title, stories }).await }
    sqlx::query!("DELETE FROM categories WHERE id = ?", id).execute(&mut *tx).await?;
    tx.commit().await?;
    say(&ctx, "Category Deleted!", "/admin/news").await
}

async fn move_form(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    need(&ctx, MODULE).await?;
    let title = find(&ctx, id).await?;
    page(&ctx, Step::Move { title }).await
}
/// Moves the stories to another category, or to the ordinary articles, and removes the empty one.
async fn move_stories(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>, form: Fields) -> Result {
    need(&ctx, MODULE).await?;
    find(&ctx, id).await?;
    let to = Some(form.int("to")).filter(|t| *t != 0);
    if let Some(to) = to { find(&ctx, to).await?; }
    if to == Some(id) { return page(&ctx, Step::Choose).await }
    let mut tx = db::write(&ctx.app.db).await?;
    sqlx::query!("UPDATE stories SET category_id = ? WHERE category_id = ?", to, id).execute(&mut *tx).await?;
    sqlx::query!("DELETE FROM categories WHERE id = ?", id).execute(&mut *tx).await?;
    tx.commit().await?;
    say(&ctx, "Congratulations! The move has been completed!", "/admin/news").await
}
