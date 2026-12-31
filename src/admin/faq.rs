//! FAQ: categories with questions and answers.
use super::{Confirm, go, incomplete, need};
use crate::{ctx::{AdminCtx, Ctx, Fields}, error::Result, faq::{Category, Question, categories, find}, i18n::{filters, t}, members::cut, web};
use askama::Template;
use axum::{Router, extract::Path, routing::get};

const MODULE: &str = "FAQ";
const TITLE: &str = "FAQ Administration";
const HOME: &str = "/admin/faq";

pub fn router() -> Router {
    Router::new()
        .route("/faq", get(list).post(add))
        .route("/faq/{id}", get(questions).post(add_question))
        .route("/faq/{id}/edit", get(edit).post(save))
        .route("/faq/{id}/delete", get(ask_delete).post(delete))
        .route("/faq/questions/{id}", get(edit_question).post(save_question))
        .route("/faq/questions/{id}/delete", get(ask_delete_question).post(delete_question))
}

#[derive(Template)]
#[template(path = "admin/faq/list.html")]
struct List { categories: Vec<Category> }
async fn list(AdminCtx(ctx, _): AdminCtx) -> Result {
    need(&ctx, MODULE).await?;
    ctx.page(&t(TITLE), List { categories: categories(&ctx).await? }).await
}
async fn add(AdminCtx(ctx, _): AdminCtx, form: Fields) -> Result {
    need(&ctx, MODULE).await?;
    let title = cut(form.get("categories"), 255);
    if title.is_empty() { return incomplete(&ctx, TITLE, HOME).await }
    sqlx::query!("INSERT INTO faq_categories (title) VALUES (?)", title).execute(&ctx.app.db).await?;
    go(HOME)
}

#[derive(Template)]
#[template(path = "admin/faq/edit.html")]
struct Edit { c: Category }
async fn edit(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    need(&ctx, MODULE).await?;
    ctx.page(&t(TITLE), Edit { c: find(&ctx, id).await?.0 }).await
}
async fn save(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>, form: Fields) -> Result {
    need(&ctx, MODULE).await?;
    let title = cut(form.get("categories"), 255);
    if title.is_empty() { return incomplete(&ctx, TITLE, &format!("{HOME}/{id}/edit")).await }
    sqlx::query!("UPDATE faq_categories SET title = ? WHERE id = ?", title, id).execute(&ctx.app.db).await?;
    go(HOME)
}
async fn ask_delete(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    need(&ctx, MODULE).await?;
    find(&ctx, id).await?;
    ctx.page(&t(TITLE), Confirm { head: TITLE, title: t("WARNING: Are you sure you want to delete this Faq and all its content?"), text: String::new(), no: HOME, yes_first: true }).await
}
async fn delete(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    need(&ctx, MODULE).await?;
    sqlx::query!("DELETE FROM faq_categories WHERE id = ?", id).execute(&ctx.app.db).await?;
    go(HOME)
}

#[derive(Template)]
#[template(path = "admin/faq/questions.html")]
struct Questions { questions: Vec<Question> }
async fn questions(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    need(&ctx, MODULE).await?;
    ctx.page(&t(TITLE), Questions { questions: find(&ctx, id).await?.1 }).await
}
async fn add_question(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>, form: Fields) -> Result {
    need(&ctx, MODULE).await?;
    find(&ctx, id).await?;
    let (question, answer, back) = (cut(form.get("question"), 255), form.get("answer"), format!("{HOME}/{id}"));
    if question.is_empty() || answer.is_empty() { return incomplete(&ctx, TITLE, &back).await }
    sqlx::query!("INSERT INTO faq_questions (category_id, question, answer) VALUES (?, ?, ?)", id, question, answer).execute(&ctx.app.db).await?;
    go(&back)
}

/// The question and the page of its category.
async fn one(ctx: &Ctx, id: i64) -> Result<(Question, String)> {
    need(ctx, MODULE).await?;
    match sqlx::query!("SELECT category_id, question, answer FROM faq_questions WHERE id = ?", id).fetch_optional(&ctx.app.db).await? {
        Some(q) => Ok((Question { id, question: q.question, answer: q.answer }, format!("{HOME}/{}", q.category_id))),
        None => Err(web::not_found(ctx).await?.into()),
    }
}
#[derive(Template)]
#[template(path = "admin/faq/question.html")]
struct EditQuestion { q: Question, back: String }
async fn edit_question(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    let (q, back) = one(&ctx, id).await?;
    ctx.page(&t(TITLE), EditQuestion { q, back }).await
}
async fn save_question(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>, form: Fields) -> Result {
    let (_, back) = one(&ctx, id).await?;
    let (question, answer) = (cut(form.get("question"), 255), form.get("answer"));
    if question.is_empty() || answer.is_empty() { return incomplete(&ctx, TITLE, &format!("{HOME}/questions/{id}")).await }
    sqlx::query!("UPDATE faq_questions SET question = ?, answer = ? WHERE id = ?", question, answer, id).execute(&ctx.app.db).await?;
    go(&back)
}
async fn ask_delete_question(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    let (_, back) = one(&ctx, id).await?;
    ctx.page(&t(TITLE), Confirm { head: TITLE, title: t("WARNING: Are you sure you want to delete this Question?"), text: String::new(), no: &back, yes_first: true }).await
}
async fn delete_question(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    let (_, back) = one(&ctx, id).await?;
    sqlx::query!("DELETE FROM faq_questions WHERE id = ?", id).execute(&ctx.app.db).await?;
    go(&back)
}
