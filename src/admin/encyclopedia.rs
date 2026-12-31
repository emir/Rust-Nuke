//! Encyclopedia Manager: encyclopedias and their terms.
use super::{Confirm, go, incomplete, need};
use crate::{ctx::{AdminCtx, Ctx, Fields}, encyclopedia::{Encyclopedia, Term, all, find, find_term, terms, used}, error::Result, i18n::{filters, t}, members::cut, text};
use askama::Template;
use axum::{Router, extract::Path, routing::{get, post}};

const MODULE: &str = "Encyclopedia";
const TITLE: &str = "Encyclopedia Manager";
const HOME: &str = "/admin/encyclopedia";

pub fn router() -> Router {
    Router::new()
        .route("/encyclopedia", get(list).post(add))
        .route("/encyclopedia/{id}", get(edit).post(save))
        .route("/encyclopedia/{id}/toggle", post(toggle))
        .route("/encyclopedia/{id}/delete", get(ask_delete).post(delete))
        .route("/encyclopedia/{id}/letter/{letter}", get(letter))
        .route("/encyclopedia/move", post(move_terms))
        .route("/encyclopedia/terms", post(add_term))
        .route("/encyclopedia/terms/{id}", get(edit_term).post(save_term))
        .route("/encyclopedia/terms/{id}/delete", get(ask_delete_term).post(delete_term))
}
async fn one(ctx: &Ctx, id: i64) -> Result<Encyclopedia> { need(ctx, MODULE).await?; find(ctx, id).await }
async fn term(ctx: &Ctx, id: i64) -> Result<Term> { need(ctx, MODULE).await?; find_term(ctx, id).await }

#[derive(Template)]
#[template(path = "admin/encyclopedia/list.html")]
struct List { all: Vec<Encyclopedia> }
async fn list(AdminCtx(ctx, _): AdminCtx) -> Result {
    need(&ctx, MODULE).await?;
    ctx.page(&t(TITLE), List { all: all(&ctx).await? }).await
}
async fn add(AdminCtx(ctx, _): AdminCtx, form: Fields) -> Result {
    need(&ctx, MODULE).await?;
    let (title, description, active) = (cut(form.get("title"), 255), form.get("description"), form.yes("active"));
    if title.is_empty() { return incomplete(&ctx, TITLE, HOME).await }
    sqlx::query!("INSERT INTO encyclopedias (title, description, active) VALUES (?, ?, ?)", title, description, active).execute(&ctx.app.db).await?;
    go(HOME)
}

#[derive(Template)]
#[template(path = "admin/encyclopedia/edit.html")]
struct Edit { e: Encyclopedia, rows: [Vec<char>; 2], used: Vec<char>, base: String }
async fn edit(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    let e = one(&ctx, id).await?;
    ctx.page(&t(TITLE), Edit { e, rows: text::letters(18), used: used(&ctx, id).await?, base: format!("{HOME}/{id}/letter") }).await
}
async fn save(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>, form: Fields) -> Result {
    one(&ctx, id).await?;
    let (title, description, active) = (cut(form.get("title"), 255), form.get("description"), form.yes("active"));
    if title.is_empty() { return incomplete(&ctx, TITLE, &format!("{HOME}/{id}")).await }
    sqlx::query!("UPDATE encyclopedias SET title = ?, description = ?, active = ? WHERE id = ?", title, description, active, id).execute(&ctx.app.db).await?;
    go(HOME)
}
async fn toggle(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    one(&ctx, id).await?;
    sqlx::query!("UPDATE encyclopedias SET active = NOT active WHERE id = ?", id).execute(&ctx.app.db).await?;
    go(HOME)
}
async fn ask_delete(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    let e = one(&ctx, id).await?;
    let text = t("Are you sure you want to delete this Encyclopedia and ALL its content?");
    ctx.page(&t(TITLE), Confirm { head: TITLE, title: format!("{} {}", t("Delete Encyclopedia:"), e.title), text, no: HOME, yes_first: false }).await
}
async fn delete(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    one(&ctx, id).await?;
    sqlx::query!("DELETE FROM encyclopedias WHERE id = ?", id).execute(&ctx.app.db).await?;
    go(HOME)
}

// ---- terms

#[derive(Template)]
#[template(path = "admin/encyclopedia/letter.html")]
struct Letter { e: Encyclopedia, letter: char, terms: Vec<(i64, String)> }
async fn letter(AdminCtx(ctx, _): AdminCtx, Path((id, letter)): Path<(i64, char)>) -> Result {
    let e = one(&ctx, id).await?;
    ctx.page(&t(TITLE), Letter { e, letter, terms: terms(&ctx, id, letter).await? }).await
}
async fn move_terms(AdminCtx(ctx, _): AdminCtx, form: Fields) -> Result {
    let (from, to) = (form.int("eid"), form.int("new_eid"));
    one(&ctx, from).await?;
    one(&ctx, to).await?;
    sqlx::query!("UPDATE encyclopedia_terms SET encyclopedia_id = ? WHERE encyclopedia_id = ?", to, from).execute(&ctx.app.db).await?;
    go(HOME)
}
async fn add_term(AdminCtx(ctx, _): AdminCtx, form: Fields) -> Result {
    let (id, title, body) = (form.int("eid"), cut(form.get("title"), 255), form.get("text"));
    one(&ctx, id).await?;
    if title.is_empty() || body.is_empty() { return incomplete(&ctx, TITLE, HOME).await }
    sqlx::query!("INSERT INTO encyclopedia_terms (encyclopedia_id, title, body) VALUES (?, ?, ?)", id, title, body).execute(&ctx.app.db).await?;
    go(HOME)
}
#[derive(Template)]
#[template(path = "admin/encyclopedia/term.html")]
struct EditTerm { w: Term, all: Vec<Encyclopedia> }
async fn edit_term(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    ctx.page(&t(TITLE), EditTerm { w: term(&ctx, id).await?, all: all(&ctx).await? }).await
}
async fn save_term(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>, form: Fields) -> Result {
    term(&ctx, id).await?;
    let (to, title, body) = (form.int("eid"), cut(form.get("title"), 255), form.get("text"));
    one(&ctx, to).await?;
    if title.is_empty() || body.is_empty() { return incomplete(&ctx, TITLE, &format!("{HOME}/terms/{id}")).await }
    sqlx::query!("UPDATE encyclopedia_terms SET encyclopedia_id = ?, title = ?, body = ? WHERE id = ?", to, title, body, id).execute(&ctx.app.db).await?;
    go(HOME)
}
async fn ask_delete_term(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    let w = term(&ctx, id).await?;
    ctx.page(&t(TITLE), Confirm { head: TITLE, title: format!("{} {}", t("Delete Encyclopedia Terms:"), w.title), text: t("Are you sure you want to delete this Term?"), no: HOME, yes_first: false }).await
}
async fn delete_term(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    term(&ctx, id).await?;
    sqlx::query!("DELETE FROM encyclopedia_terms WHERE id = ?", id).execute(&ctx.app.db).await?;
    go(HOME)
}
