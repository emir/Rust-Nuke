//! Comments waiting for approval, deleting comments, and members marked with a karma.
use super::{go, need};
use crate::{
    comments::Item, ctx::{AdminCtx, Ctx, SuperCtx}, error::Result, i18n::{filters, t}, members::{Activity, KARMA, award_to, clean_html}, news, web,
};
use askama::Template;
use axum::{Router, extract::Path, routing::{get, post}};

pub fn router() -> Router {
    Router::new()
        .route("/moderation", get(async |s: SuperCtx| page(s.0, Show::Nothing).await))
        .route("/moderation/users", get(async |s: SuperCtx| page(s.0, Show::Users).await))
        .route("/moderation/news", get(async |s: SuperCtx| page(s.0, Show::Comments("News")).await))
        .route("/moderation/surveys", get(async |s: SuperCtx| page(s.0, Show::Comments("Surveys")).await))
        .route("/moderation/reviews", get(async |s: SuperCtx| page(s.0, Show::Reviews).await))
        .route("/moderation/reviews/{id}/approve", post(approve_review))
        .route("/moderation/reviews/{id}/delete", post(delete_review))
        .route("/moderation/comments/{id}", get(view))
        .route("/moderation/comments/{id}/approve", post(approve))
        .route("/moderation/comments/{id}/delete", get(ask_delete).post(delete))
}

struct Comment { id: i64, story_id: Option<i64>, poll_id: Option<i64>, parent_id: Option<i64>, user_id: Option<i64>, name: String, subject: String, body: String, approved: bool }
impl Comment {
    fn item(&self) -> Item { Item::from_keys(self.story_id, self.poll_id) }
    fn html(&self) -> String { clean_html(&self.body) }
}

async fn waiting(ctx: &Ctx) -> Result<Vec<Comment>> {
    Ok(sqlx::query_as!(Comment,
        r#"SELECT c.id, story_id, poll_id, parent_id, user_id, COALESCE(u.username, c.name) AS "name!", subject, body, approved
           FROM comments c LEFT JOIN users u ON u.id = c.user_id WHERE NOT approved ORDER BY c.id"#
    ).fetch_all(&ctx.app.db).await?)
}
async fn find(ctx: &Ctx, id: i64) -> Result<Comment> {
    let found = sqlx::query_as!(Comment,
        r#"SELECT c.id, story_id, poll_id, parent_id, user_id, COALESCE(u.username, c.name) AS "name!", subject, body, approved
           FROM comments c LEFT JOIN users u ON u.id = c.user_id WHERE c.id = ?"#, id
    ).fetch_optional(&ctx.app.db).await?;
    match found { Some(c) => Ok(c), None => Err(web::not_found(ctx).await?.into()) }
}

struct Marked { karma: usize, label: &'static str, users: Vec<String> }

#[derive(Template)]
#[template(path = "admin/moderation.html")]
struct Page { news: usize, surveys: usize, reviews: usize, count: usize, lists: Vec<Marked>, comments: Option<(&'static str, Vec<Comment>)>, one: Option<View>, on_reviews: Option<Vec<OnReview>> }
/// A waiting comment on a review.
struct OnReview { id: i64, review_id: i64, title: String, name: String, user_id: Option<i64>, body: String }
impl OnReview { fn html(&self) -> String { clean_html(&self.body) } }
struct View { c: Comment, story: Option<news::Story>, survey: Option<String>, parent: Option<Comment> }
enum Show { Nothing, Users, Reviews, Comments(&'static str), One(Box<View>) }

async fn page(ctx: Ctx, show: Show) -> Result {
    let marked = sqlx::query!("SELECT username, karma FROM users WHERE karma > 0 ORDER BY username").fetch_all(&ctx.app.db).await?;
    let mut waiting = waiting(&ctx).await?;
    let on_reviews = sqlx::query_as!(OnReview,
        r#"SELECT c.id, review_id, r.title, COALESCE(u.username, c.name) AS "name!: String", c.user_id, c.body
           FROM review_comments c JOIN reviews r ON r.id = c.review_id LEFT JOIN users u ON u.id = c.user_id WHERE NOT c.approved ORDER BY c.id"#
    ).fetch_all(&ctx.app.db).await?;
    let count = |module| waiting.iter().filter(|c| c.item().module() == module).count();
    let mut page = Page { news: count("News"), surveys: count("Surveys"), reviews: on_reviews.len(), count: marked.len(), lists: vec![], comments: None, one: None, on_reviews: None };
    match show {
        Show::Nothing => {}
        Show::Reviews => page.on_reviews = Some(on_reviews),
        Show::Users => page.lists = (1..=3).map(|k| Marked {
            karma: k, label: KARMA[k].0, users: marked.iter().filter(|m| m.karma == k as i64).map(|m| m.username.clone()).collect(),
        }).collect(),
        Show::Comments(module) => {
            waiting.retain(|c| c.item().module() == module);
            page.comments = Some((if module == "News" { "News Comments" } else { "Surveys Comments" }, waiting));
        }
        Show::One(v) => page.one = Some(*v),
    }
    ctx.page(&t("Moderation"), page).await
}

async fn view(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>) -> Result {
    let c = find(&ctx, id).await?;
    if c.approved { return web::not_found(&ctx).await }
    let story = match c.story_id { Some(id) => news::find(&ctx, id).await?, None => None };
    let survey = sqlx::query_scalar!("SELECT title FROM polls WHERE id = ?", c.poll_id).fetch_optional(&ctx.app.db).await?;
    let parent = match c.parent_id { Some(id) => Some(find(&ctx, id).await?), None => None };
    page(ctx, Show::One(Box::new(View { c, story, survey, parent }))).await
}

fn list(c: &Comment) -> &'static str { if c.item().module() == "News" { "/admin/moderation/news" } else { "/admin/moderation/surveys" } }

/// Publishes a waiting comment; the member gets the points now.
async fn approve(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>) -> Result {
    let c = find(&ctx, id).await?;
    let changed = sqlx::query!("UPDATE comments SET approved = 1 WHERE id = ? AND NOT approved", id).execute(&ctx.app.db).await?.rows_affected() > 0;
    if let (true, Some(user)) = (changed, c.user_id) { award_to(&ctx.app, user, c.item().activity()).await? }
    go(list(&c))
}

async fn approve_review(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>) -> Result {
    let user = sqlx::query_scalar!("UPDATE review_comments SET approved = 1 WHERE id = ? AND NOT approved RETURNING user_id", id).fetch_optional(&ctx.app.db).await?.flatten();
    if let Some(user) = user { award_to(&ctx.app, user, Activity::ReviewComment).await? }
    go("/admin/moderation/reviews")
}
async fn delete_review(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>) -> Result {
    sqlx::query!("DELETE FROM review_comments WHERE id = ? AND NOT approved", id).execute(&ctx.app.db).await?;
    go("/admin/moderation/reviews")
}

#[derive(Template)]
#[template(path = "admin/comment_delete.html")]
struct AskDelete { back: String }
async fn ask_delete(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    let c = find(&ctx, id).await?;
    need(&ctx, c.item().module()).await?;
    ctx.page(&t("Delete Comments"), AskDelete { back: c.item().page() }).await
}
/// The answers go with it.
async fn delete(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    let c = find(&ctx, id).await?;
    need(&ctx, c.item().module()).await?;
    sqlx::query!("DELETE FROM comments WHERE id = ?", id).execute(&ctx.app.db).await?;
    if c.approved { go(&c.item().page()) } else if ctx.admin.as_ref().is_some_and(|a| a.is_super) { go(list(&c)) } else { go("/admin") }
}
