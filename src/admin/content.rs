//! Content Manager: pages and their categories.
use super::{Confirm, go, incomplete, need};
use crate::{content::{Category, Page, categories, find, pages}, ctx::{AdminCtx, Ctx, Fields}, db::now, error::Result, i18n::{filters, t}, members::cut, web};
use askama::Template;
use axum::{Router, extract::{Path, Query}, routing::{get, post}};

const MODULE: &str = "Content";
const TITLE: &str = "Content Manager";
const HOME: &str = "/admin/content";

pub fn router() -> Router {
    Router::new()
        .route("/content", get(list).post(add))
        .route("/content/{id}", get(edit).post(save))
        .route("/content/{id}/toggle", post(toggle))
        .route("/content/{id}/delete", get(ask_delete).post(delete))
        .route("/content/category", get(choose).post(add_category))
        .route("/content/category/{id}", get(edit_category).post(save_category))
        .route("/content/category/{id}/delete", get(ask_delete_category).post(delete_category))
}

#[derive(Template)]
#[template(path = "admin/content/list.html")]
struct List { pages: Vec<Page>, categories: Vec<Category>, new: Page }
async fn list(AdminCtx(ctx, _): AdminCtx) -> Result {
    need(&ctx, MODULE).await?;
    ctx.page(&t(TITLE), List { pages: pages(&ctx).await?, categories: categories(&ctx).await?, new: Page { active: true, ..Page::default() } }).await
}

async fn page(ctx: &Ctx, id: i64) -> Result<Page> {
    need(ctx, MODULE).await?;
    match find(ctx, id).await? { Some(p) => Ok(p), None => Err(web::not_found(ctx).await?.into()) }
}

/// Stores a new page (`id` 0) or changes one.
async fn store(ctx: &Ctx, id: i64, form: &Fields) -> Result {
    let (title, subtitle, category, active, now) = (cut(form.get("title"), 255), cut(form.get("subtitle"), 255), form.int("cid"), form.yes("active"), now());
    let (header, body, footer, signature) = (form.get("page_header"), form.get("text"), form.get("page_footer"), form.get("signature"));
    if title.is_empty() { return incomplete(ctx, TITLE, &if id == 0 { HOME.into() } else { format!("{HOME}/{id}") }).await }
    let db = &ctx.app.db;
    if id == 0 {
        sqlx::query!("INSERT INTO pages (category_id, title, subtitle, header, body, footer, signature, active, created_at) VALUES ((SELECT id FROM page_categories WHERE id = ?), ?, ?, ?, ?, ?, ?, ?, ?)",
            category, title, subtitle, header, body, footer, signature, active, now).execute(db).await?;
    } else {
        sqlx::query!("UPDATE pages SET category_id = (SELECT id FROM page_categories WHERE id = ?), title = ?, subtitle = ?, header = ?, body = ?, footer = ?, signature = ?, active = ? WHERE id = ?",
            category, title, subtitle, header, body, footer, signature, active, id).execute(db).await?;
    }
    go(HOME)
}
async fn add(AdminCtx(ctx, _): AdminCtx, form: Fields) -> Result {
    need(&ctx, MODULE).await?;
    store(&ctx, 0, &form).await
}
#[derive(Template)]
#[template(path = "admin/content/edit.html")]
struct Edit { p: Page, categories: Vec<Category> }
async fn edit(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    ctx.page(&t(TITLE), Edit { p: page(&ctx, id).await?, categories: categories(&ctx).await? }).await
}
async fn save(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>, form: Fields) -> Result {
    page(&ctx, id).await?;
    store(&ctx, id, &form).await
}
async fn toggle(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    page(&ctx, id).await?;
    sqlx::query!("UPDATE pages SET active = NOT active WHERE id = ?", id).execute(&ctx.app.db).await?;
    go(HOME)
}
async fn ask_delete(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    let title = page(&ctx, id).await?.title;
    let text = t("Are you sure you want to delete the page {title}?").replace("{title}", &title);
    ctx.page(&t(TITLE), Confirm { head: TITLE, title: format!("{} {title}", t("Delete Page:")), text, no: HOME, yes_first: false }).await
}
async fn delete(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    page(&ctx, id).await?;
    sqlx::query!("DELETE FROM pages WHERE id = ?", id).execute(&ctx.app.db).await?;
    go(HOME)
}

// ---- categories

async fn category(ctx: &Ctx, id: i64) -> Result<Category> {
    need(ctx, MODULE).await?;
    match categories(ctx).await?.into_iter().find(|c| c.id == id) { Some(c) => Ok(c), None => Err(web::not_found(ctx).await?.into()) }
}
async fn choose(AdminCtx(ctx, _): AdminCtx, Query(q): Query<Vec<(String, String)>>) -> Result {
    need(&ctx, MODULE).await?;
    go(&format!("{HOME}/category/{}", Fields::from(q).int("cid")))
}
async fn add_category(AdminCtx(ctx, _): AdminCtx, form: Fields) -> Result {
    need(&ctx, MODULE).await?;
    let (title, description) = (cut(form.get("cat_title"), 255), form.get("description"));
    if title.is_empty() { return incomplete(&ctx, TITLE, HOME).await }
    sqlx::query!("INSERT INTO page_categories (title, description) VALUES (?, ?)", title, description).execute(&ctx.app.db).await?;
    go(HOME)
}
#[derive(Template)]
#[template(path = "admin/content/category.html")]
struct EditCategory { c: Category }
async fn edit_category(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    ctx.page(&t(TITLE), EditCategory { c: category(&ctx, id).await? }).await
}
async fn save_category(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>, form: Fields) -> Result {
    category(&ctx, id).await?;
    let (title, description) = (cut(form.get("cat_title"), 255), form.get("description"));
    if title.is_empty() { return incomplete(&ctx, TITLE, &format!("{HOME}/category/{id}")).await }
    sqlx::query!("UPDATE page_categories SET title = ?, description = ? WHERE id = ?", title, description, id).execute(&ctx.app.db).await?;
    go(HOME)
}
async fn ask_delete_category(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    let c = category(&ctx, id).await?;
    let text = t("WARNING: Are you sure you want to delete this category? Pages under this category, if they exist, will not be removed, but will not be attached to any category.");
    ctx.page(&t(TITLE), Confirm { head: TITLE, title: format!("{} {}", t("Delete Category:"), c.title), text, no: HOME, yes_first: false }).await
}
async fn delete_category(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    category(&ctx, id).await?;
    sqlx::query!("DELETE FROM page_categories WHERE id = ?", id).execute(&ctx.app.db).await?;
    go(HOME)
}
