//! Reviews of products, with comments and scores. Anybody can write one, an administrator publishes it.
use crate::{
    ctx::{AdminCtx, Ctx, Fields}, db::now, error::Result, i18n::{filters, t}, members::{Activity, Member, award, clean_html, clean_url, cut, valid_email}, text::{self, ALLOWED}, web::{self, Notice},
};
use askama::Template;
use axum::{Router, extract::{Path, Query}, http::{StatusCode, header}, response::IntoResponse, routing::{get, post}};
use std::collections::HashMap;

pub const MODULE: &str = "Reviews";
pub fn router() -> Router {
    Router::new()
        .route("/reviews", get(async |ctx: Ctx| { web::enter(&ctx, MODULE).await?; ctx.html(&t("Reviews"), &home(&ctx).await?).await }))
        .route("/reviews/letter/{letter}", get(letter))
        .route("/reviews/write", get(write).post(send))
        .route("/reviews/{id}", get(show))
        .route("/reviews/{id}/cover", get(cover))
        .route("/reviews/{id}/comment", get(comment).post(send_comment))
        .route("/reviews/comments/{id}/delete", post(delete_comment))
}

#[derive(Default)]
pub struct Review {
    pub id: i64, pub title: String, pub body: String, pub reviewer: String, pub email: String, pub score: i64, pub url: String, pub url_title: String,
    pub hits: i64, pub approved: bool, pub created_at: i64, pub cover: Option<i64>,
}
impl Review {
    pub fn added(&self) -> String { text::php_date(self.created_at, "F jS Y", 0) }
    pub fn date(&self) -> String { text::short_date(self.created_at, "%Y-%m-%d") }
    pub fn html(&self) -> String { clean_html(&self.body) }
    pub fn cover_url(&self) -> Option<String> { self.cover.map(|time| format!("/reviews/{}/cover?{time}", self.id)) }

    /// The fields of a form. Mistakes are found by `problems`.
    pub fn read(ctx: &Ctx, form: &Fields) -> Self {
        let get = |name, max| cut(&text::censor(&ctx.settings, form.get(name)), max);
        Self {
            title: get("title", 150), body: text::prepare(&ctx.settings, form.get("text"), ""), reviewer: get("reviewer", 40), email: cut(form.get("email"), 80), score: form.int("score"),
            url: clean_url(form.get("url")).into(), url_title: get("url_title", 50), ..Self::default()
        }
    }
    pub fn problems(&self) -> Vec<String> {
        let mut found = vec![];
        if self.title.is_empty() { found.push(t("Invalid Title... Can't be blank")) }
        if self.body.is_empty() { found.push(t("Invalid Review Text... Can't be blank")) }
        if !(1..=10).contains(&self.score) { found.push(t("Invalid Score... Must be between 1 and 10")) }
        if self.reviewer.is_empty() || self.email.is_empty() { found.push(t("You must enter both your name and your email")) }
        else if !valid_email(&self.email) { found.push(t("Invalid email (eg: you@hotmail.com)")) }
        if self.url.is_empty() != self.url_title.is_empty() { found.push(t("You must enter BOTH a link title and a related link or leave both blank")) }
        found
    }
}

/// `reviews!("WHERE …", arguments)`: every query for reviews reads the same columns.
macro_rules! reviews {
    ($rest:literal $(, $arg:expr)*) => {
        sqlx::query_as!($crate::reviews::Review,
            r#"SELECT r.id, title, body, reviewer, email, score, url, url_title, hits, approved, created_at, c.changed_at AS "cover?"
               FROM reviews r LEFT JOIN review_covers c ON c.review_id = r.id "# + $rest $(, $arg)*)
    };
}
pub(crate) use reviews;

async fn find(ctx: &Ctx, id: i64) -> Result<Review> {
    web::enter(ctx, MODULE).await?;
    match reviews!("WHERE approved AND r.id = ?", id).fetch_optional(&ctx.app.db).await? { Some(r) => Ok(r), None => Err(web::not_found(ctx).await?.into()) }
}

// ---- lists

#[derive(Template)]
#[template(path = "reviews/index.html")]
struct Index<'a> { title: &'a str, html: String, rows: [Vec<char>; 2], both: Vec<(usize, Review, Review)>, total: i64 }
pub async fn home(ctx: &Ctx) -> Result<String> {
    let db = &ctx.app.db;
    let popular = reviews!("WHERE approved ORDER BY hits DESC, r.id DESC LIMIT 10").fetch_all(db).await?;
    let recent = reviews!("WHERE approved ORDER BY created_at DESC, r.id DESC LIMIT 10").fetch_all(db).await?;
    let total = sqlx::query_scalar!("SELECT COUNT(*) FROM reviews WHERE approved").fetch_one(db).await?;
    let both = popular.into_iter().zip(recent).enumerate().map(|(n, (p, r))| (n + 1, p, r)).collect();
    Ok(Index { title: &ctx.settings.reviews_title, html: clean_html(&ctx.settings.reviews_text), rows: text::letters(19), both, total }.render()?)
}

/// Columns of the list: key and name.
const COLUMNS: &[(&str, &str)] = &[("title", "Product Title"), ("reviewer", "Reviewer:"), ("score", "Score:"), ("hits", "Hits")];
#[derive(Template)]
#[template(path = "reviews/list.html")]
struct List<'a> { site: &'a str, letter: char, list: Vec<Review>, columns: &'static [(&'static str, &'static str)] }
async fn letter(ctx: Ctx, Path(letter): Path<char>, Query(q): Query<HashMap<String, String>>) -> Result {
    web::enter(&ctx, MODULE).await?;
    let first = letter.to_string();
    let mut list = reviews!("WHERE approved AND substr(title, 1, 1) = ? COLLATE NOCASE ORDER BY title COLLATE NOCASE, r.id", first).fetch_all(&ctx.app.db).await?;
    match q.get("sort").map_or("", |s| s.as_str()) {
        "reviewer" => list.sort_by_cached_key(|r| r.reviewer.to_lowercase()),
        "score" => list.sort_by_key(|r| r.score),
        "hits" => list.sort_by_key(|r| r.hits),
        _ => {}
    }
    if q.get("order").is_some_and(|o| o == "desc") { list.reverse() }
    ctx.page(&t("Reviews"), List { site: &ctx.settings.site_name, letter: letter.to_ascii_uppercase(), list, columns: COLUMNS }).await
}

// ---- one review

struct Comment { id: i64, name: String, known: bool, body: String, score: i64, created_at: i64 }
impl Comment {
    fn when(&self) -> String { text::short_date(self.created_at, "%Y-%m-%d %H:%M:%S") }
    fn html(&self) -> String { clean_html(&self.body) }
}
#[derive(Template)]
#[template(path = "reviews/show.html")]
struct Show<'a> { r: &'a Review, html: String, page: i64, pages: i64, admin: bool, comments: Vec<Comment>, anonymous: &'a str }

async fn show(ctx: Ctx, Path(id): Path<i64>, Query(q): Query<HashMap<String, String>>) -> Result {
    let mut r = find(&ctx, id).await?;
    let body = std::mem::take(&mut r.body);
    let (part, page, pages) = text::page_of(&body, q.get("page").and_then(|n| n.parse().ok()).unwrap_or(1));
    let mut comments = vec![];
    if page == 1 {
        sqlx::query!("UPDATE reviews SET hits = hits + 1 WHERE id = ?", id).execute(&ctx.app.db).await?;
        r.hits += 1;
        comments = sqlx::query_as!(Comment,
            r#"SELECT c.id, COALESCE(u.username, c.name) AS "name!: String", u.id IS NOT NULL AS "known!: bool", body, score, c.created_at
               FROM review_comments c LEFT JOIN users u ON u.id = c.user_id WHERE approved AND review_id = ? ORDER BY c.created_at DESC, c.id DESC"#, id
        ).fetch_all(&ctx.app.db).await?;
    }
    ctx.page(&r.title, Show { r: &r, html: clean_html(part), page, pages, admin: ctx.manages(MODULE), comments, anonymous: &ctx.settings.anonymous }).await
}

async fn cover(ctx: Ctx, Path(id): Path<i64>) -> Result {
    let Some(i) = sqlx::query!("SELECT mime, image FROM review_covers WHERE review_id = ?", id).fetch_optional(&ctx.app.db).await? else { return web::not_found(&ctx).await };
    Ok(([(header::CONTENT_TYPE, i.mime), (header::CACHE_CONTROL, "public, max-age=86400".into())], i.image).into_response())
}

// ---- writing a review

#[derive(Template)]
#[template(path = "reviews/write.html")]
struct Write<'a> { site: &'a str, r: Review, admin: bool }
/// Used here and when an administrator changes a review.
#[derive(Template)]
#[template(path = "reviews/preview.html")]
pub struct Preview { pub r: Review, pub problems: Vec<String>, pub admin: bool, pub change: bool, pub date: String }
#[derive(Template)]
#[template(path = "reviews/thanks.html")]
pub struct Thanks { pub name: Option<String>, pub live: bool }

async fn form(ctx: &Ctx, r: Review) -> Result {
    ctx.page(&t("Write a Review"), Write { site: &ctx.settings.site_name, r, admin: ctx.manages(MODULE) }).await
}
async fn write(ctx: Ctx) -> Result {
    web::enter(&ctx, MODULE).await?;
    let mut r = Review { score: 10, ..Review::default() };
    if let Some(u) = &ctx.user && let Some(m) = Member::load(&ctx.app.db, u.id).await? {
        r.reviewer = cut(if m.name.is_empty() { &m.username } else { &m.name }, 40);
        r.email = m.email;
    }
    form(&ctx, r).await
}
async fn send(ctx: Ctx, fields: Fields) -> Result {
    web::enter(&ctx, MODULE).await?;
    let (mut r, admin) = (Review::read(&ctx, &fields), ctx.manages(MODULE));
    if fields.get("op") == "no" { return form(&ctx, r).await }
    let problems = r.problems();
    if fields.get("op") != "ok" || !problems.is_empty() {
        r.created_at = now();
        let date = r.date();
        return ctx.page(&t("Reviews"), Preview { r, problems, admin, change: false, date }).await;
    }
    if !fields.has_trap() {
        if let Some(page) = web::too_many_posts(&ctx, "/reviews").await? { return Ok(page) }
        let (hits, now) = (admin as i64, now());
        sqlx::query!(
            "INSERT INTO reviews (title, body, reviewer, email, score, url, url_title, hits, approved, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            r.title, r.body, r.reviewer, r.email, r.score, r.url, r.url_title, hits, admin, now
        ).execute(&ctx.app.db).await?;
    }
    ctx.page(&t("Reviews"), Thanks { name: Some(r.reviewer), live: admin }).await
}

// ---- comments

#[derive(Template)]
#[template(path = "reviews/comment.html")]
struct CommentForm<'a> { r: &'a Review, user: Option<&'a str>, anonymous: &'a str, anon_post: bool, allowed: &'static str }

/// The review, if the visitor may write a comment.
async fn commentable(ctx: &Ctx, id: i64) -> Result<Review> {
    let r = find(ctx, id).await?;
    if ctx.user.is_some() || ctx.settings.anon_post { return Ok(r) }
    let page = ctx.page(&t("Comment Post"), crate::comments::NotAllowed { back: format!("/reviews/{id}") }).await?;
    Err((StatusCode::FORBIDDEN, page).into_response().into())
}
async fn comment(ctx: Ctx, Path(id): Path<i64>) -> Result {
    let r = commentable(&ctx, id).await?;
    ctx.page(&r.title, CommentForm { r: &r, user: ctx.user.as_ref().map(|u| u.username.as_str()), anonymous: &ctx.settings.anonymous, anon_post: ctx.settings.anon_post, allowed: ALLOWED }).await
}
async fn send_comment(ctx: Ctx, Path(id): Path<i64>, form: Fields) -> Result {
    commentable(&ctx, id).await?;
    let (back, body, score) = (format!("/reviews/{id}"), text::prepare(&ctx.settings, form.get("comments"), ""), form.int("score"));
    if body.is_empty() || !(1..=10).contains(&score) {
        return ctx.page(&t("Error"), Notice { title: &t("Error saving your comment..."), text: t("You must complete all compulsory fields"), back: &format!("{back}/comment") }).await;
    }
    let karma = ctx.user.as_ref().map_or(0, |u| u.karma);
    // As with all comments, neither programs nor members with devil karma are told.
    if form.has_trap() || karma == 3 { return web::go(&back) }
    if let Some(page) = web::too_many_posts(&ctx, &back).await? { return Ok(page) }
    let writer = ctx.user.as_ref().filter(|_| !(form.has("xanonpost") && ctx.settings.anon_post));
    let (user_id, name, approved, now) = (writer.map(|u| u.id), writer.map_or("", |u| u.username.as_str()), karma < 2, now());
    sqlx::query!(
        "INSERT INTO review_comments (review_id, user_id, name, ip, body, score, approved, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)", id, user_id, name, ctx.ip, body, score, approved, now
    ).execute(&ctx.app.db).await?;
    if !approved { return crate::comments::pending(&ctx, &back).await }
    if writer.is_some() { award(&ctx, Activity::ReviewComment).await? }
    web::go(&back)
}
async fn delete_comment(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    if !ctx.manages(MODULE) { return web::not_found(&ctx).await }
    let Some(review) = sqlx::query_scalar!("SELECT review_id FROM review_comments WHERE id = ?", id).fetch_optional(&ctx.app.db).await? else { return web::not_found(&ctx).await };
    sqlx::query!("DELETE FROM review_comments WHERE id = ?", id).execute(&ctx.app.db).await?;
    web::go(&format!("/reviews/{review}"))
}
