//! Frequently asked questions, in categories.
use crate::{ctx::Ctx, error::Result, i18n::{filters, t}, members::page_html, web};
use askama::Template;
use axum::{Router, extract::Path, routing::get};

const MODULE: &str = "FAQ";
pub fn router() -> Router { Router::new().route("/faq", get(async |ctx: Ctx| { web::enter(&ctx, MODULE).await?; ctx.html(&t("FAQ"), &home(&ctx).await?).await })).route("/faq/{id}", get(category)) }

pub struct Category { pub id: i64, pub title: String }
pub struct Question { pub id: i64, pub question: String, pub answer: String }
impl Question { pub fn html(&self) -> String { page_html(&self.answer) } }

pub async fn categories(ctx: &Ctx) -> Result<Vec<Category>> {
    Ok(sqlx::query_as!(Category, "SELECT id, title FROM faq_categories ORDER BY id").fetch_all(&ctx.app.db).await?)
}
/// A category with its questions.
pub async fn find(ctx: &Ctx, id: i64) -> Result<(Category, Vec<Question>)> {
    let Some(c) = categories(ctx).await?.into_iter().find(|c| c.id == id) else { return Err(web::not_found(ctx).await?.into()) };
    Ok((c, sqlx::query_as!(Question, "SELECT id, question, answer FROM faq_questions WHERE category_id = ? ORDER BY id", id).fetch_all(&ctx.app.db).await?))
}

#[derive(Template)]
#[template(path = "faq/index.html")]
struct Index { categories: Vec<Category> }
pub async fn home(ctx: &Ctx) -> Result<String> { Ok(Index { categories: categories(ctx).await? }.render()?) }

#[derive(Template)]
#[template(path = "faq/category.html")]
struct Page<'a> { site: &'a str, c: &'a Category, questions: Vec<Question> }
async fn category(ctx: Ctx, Path(id): Path<i64>) -> Result {
    web::enter(&ctx, MODULE).await?;
    let (c, questions) = find(&ctx, id).await?;
    ctx.page(&format!("{}: {}", t("FAQ"), c.title), Page { site: &ctx.settings.site_name, c: &c, questions }).await
}
