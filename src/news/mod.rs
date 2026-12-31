//! News: the story itself, the lists of stories and the feeds.
pub mod archive;
mod article;
pub mod submit;
pub mod topics;

use crate::{ctx::Ctx, db::now, error::Result, i18n::{filters, t}, members::{Member, clean_html}, text, web};
use askama::Template;
use axum::{Router, extract::{Path, Query}, http::{StatusCode, header}, response::IntoResponse, routing::{get, post}};
use std::collections::HashMap;

pub fn router() -> Router {
    Router::new()
        .route("/news", get(async |ctx: Ctx| { web::enter(&ctx, MODULE).await?; ctx.home(&t("News"), &index(&ctx).await?).await }))
        .route("/news/topic/{id}", get(topic))
        .route("/news/category/{id}", get(category))
        .route("/news/{id}", get(article::show))
        .route("/news/{id}/print", get(article::print))
        .route("/news/{id}/friend", get(article::friend).post(article::send))
        .route("/news/{id}/rate", post(article::rate))
        .route("/topics", get(topics::page))
        .route("/topics/{id}/image", get(topics::image))
        .route("/stories-archive", get(archive::page))
        .route("/stories-archive/all", get(archive::all))
        .route("/stories-archive/{year}/{month}", get(archive::month))
        .route("/submit-news", get(submit::page).post(submit::send))
        .route("/backend.xml", get(feed))
        .route("/ultramode.txt", get(ultramode))
}

pub const MODULE: &str = "News";

pub struct Story {
    pub id: i64,
    pub topic_id: i64,
    pub topic: String,
    pub image: String,
    pub category_id: Option<i64>,
    pub category: Option<String>,
    pub admin_id: Option<i64>,
    pub admin: String,
    pub author_id: Option<i64>,
    pub author: String,
    pub title: String,
    pub intro: String,
    pub body: String,
    pub notes: String,
    pub on_home: bool,
    pub comments_open: bool,
    pub live: bool,
    pub published_at: i64,
    pub reads: i64,
    pub comments: i64,
    pub votes: i64,
    pub score: Option<f64>,
}

/// `stories!("WHERE …", arguments)`: every query for stories reads the same columns.
macro_rules! stories {
    ($rest:literal $(, $arg:expr)*) => {
        sqlx::query_as!($crate::news::Story,
            r#"SELECT s.id, topic_id, t.title AS topic, t.image, category_id, c.title AS "category?", admin_id, admin, author_id, author, s.title, intro, body, notes,
                 on_home, comments_open, live, published_at, reads,
                 (SELECT COUNT(*) FROM comments m WHERE m.story_id = s.id AND m.approved) AS "comments!: i64",
                 (SELECT COUNT(*) FROM story_votes v WHERE v.story_id = s.id) AS "votes!: i64",
                 (SELECT AVG(score) FROM story_votes v WHERE v.story_id = s.id) AS "score?: f64"
               FROM stories s JOIN topics t ON t.id = s.topic_id LEFT JOIN categories c ON c.id = s.category_id "# + $rest $(, $arg)*)
    };
}
pub(crate) use stories;

impl Story {
    pub fn when(&self) -> String { text::long_date(self.published_at) }
    pub fn date(&self) -> String { text::short_date(self.published_at, "%Y-%m-%d") }
    pub fn date_and_time(&self) -> String { text::short_date(self.published_at, "%Y-%m-%d %H:%M:%S") }
    pub fn image_url(&self) -> String { topics::image_url(self.topic_id, &self.image) }
    pub fn author_name(&self, anonymous: &str) -> String { if self.author.is_empty() { anonymous.into() } else { self.author.clone() } }
    pub fn average(&self) -> String { text::average(self.score) }
    /// The number of the picture with this many stars.
    pub fn stars(&self) -> i64 { self.score.unwrap_or(0.0).round() as i64 }
    fn intro_html(&self) -> String { clean_html(&self.intro) }
    fn notes_html(&self) -> String { clean_html(&self.notes) }
    /// Introduction, main text and notes.
    pub fn whole_text(&self) -> String {
        let mut html = self.intro_html();
        if !self.body.is_empty() { html = html + "<br><br>" + &clean_html(&self.body) }
        if !self.notes.is_empty() { html = format!("{html}<br><br><b>{}</b> <i>{}</i>", t("Note:"), self.notes_html()) }
        html
    }
    /// Written by the administrator who published it.
    fn own(&self) -> bool { self.author == self.admin }
    fn bytes(&self) -> usize { self.intro.len() + self.body.len() }
}

/// A published story.
pub async fn find(ctx: &Ctx, id: i64) -> Result<Option<Story>> {
    Ok(stories!("WHERE s.id = ? AND live", id).fetch_optional(&ctx.app.db).await?)
}

/// How many stories a page shows; members may choose.
pub async fn page_size(ctx: &Ctx) -> Result<i64> {
    if ctx.settings.user_news && let Some(u) = &ctx.user && let Some(m) = Member::load(&ctx.app.db, u.id).await? { return Ok(m.news_num.max(1)) }
    Ok(ctx.settings.story_home)
}

#[derive(Template)]
#[template(path = "news/list.html")]
struct List<'a> { stories: Vec<Story>, anonymous: &'a str, comments: bool, icons: bool, in_category: bool }
impl<'a> List<'a> {
    fn new(ctx: &'a Ctx, stories: Vec<Story>, in_category: bool) -> Self {
        Self { stories, anonymous: &ctx.settings.anonymous, comments: ctx.settings.article_comm, icons: ctx.user.is_some(), in_category }
    }
}

pub async fn index(ctx: &Ctx) -> Result<String> {
    let max = page_size(ctx).await?;
    let stories = stories!("WHERE live AND (on_home OR category_id IS NULL) ORDER BY published_at DESC, s.id DESC LIMIT ?", max).fetch_all(&ctx.app.db).await?;
    Ok(List::new(ctx, stories, false).render()?)
}

#[derive(Template)]
#[template(path = "news/topic.html")]
struct TopicHead<'a> { site: &'a str, topic: Option<(i64, String)> }

async fn topic(ctx: Ctx, Path(id): Path<i64>) -> Result {
    web::enter(&ctx, MODULE).await?;
    let topic = sqlx::query_scalar!("SELECT title FROM topics WHERE id = ?", id).fetch_optional(&ctx.app.db).await?.map(|title| (id, title));
    let (known, max) = (topic.is_some(), page_size(&ctx).await?);
    let head = TopicHead { site: &ctx.settings.site_name, topic }.render()?;
    let stories = stories!("WHERE live AND topic_id = ? ORDER BY published_at DESC, s.id DESC LIMIT ?", id, max).fetch_all(&ctx.app.db).await?;
    let page = ctx.home(&t("News"), &(head + &List::new(&ctx, stories, false).render()?)).await?;
    Ok(if known { page } else { (StatusCode::NOT_FOUND, page).into_response() })
}

async fn category(ctx: Ctx, Path(id): Path<i64>) -> Result {
    web::enter(&ctx, MODULE).await?;
    let Some(title) = sqlx::query_scalar!("SELECT title FROM categories WHERE id = ?", id).fetch_optional(&ctx.app.db).await? else { return web::not_found(&ctx).await };
    let max = page_size(&ctx).await?;
    let stories = stories!("WHERE live AND category_id = ? ORDER BY published_at DESC, s.id DESC LIMIT ?", id, max).fetch_all(&ctx.app.db).await?;
    ctx.home(&title, &List::new(&ctx, stories, true).render()?).await
}

// ---- feeds, for programs

#[derive(Template)]
#[template(path = "news/feed.xml")]
struct Feed<'a> { title: &'a str, description: &'a str, language: &'a str, url: &'a str, stories: Vec<Story> }
impl Story {
    fn rfc2822(&self) -> String { text::short_date(self.published_at, "%a, %d %b %Y %H:%M:%S +0000") }
}

/// Only what every visitor may read goes out.
async fn public(ctx: &Ctx) -> Result<bool> {
    Ok(sqlx::query_scalar!(r#"SELECT EXISTS (SELECT 1 FROM modules WHERE name = 'News' AND active AND audience = 'all') AS "e!: bool""#).fetch_one(&ctx.app.db).await?)
}

/// The ten newest headlines as RSS; `?category=` narrows it down.
async fn feed(ctx: Ctx, Query(q): Query<HashMap<String, String>>) -> Result {
    if !public(&ctx).await? { return web::not_found(&ctx).await }
    let category = q.get("category").and_then(|c| c.parse::<i64>().ok());
    let stories = stories!("WHERE live AND (?1 IS NULL OR category_id = ?1) ORDER BY published_at DESC, s.id DESC LIMIT 10", category).fetch_all(&ctx.app.db).await?;
    let site = &ctx.settings;
    let feed = Feed { title: &site.site_name, description: &site.backend_title, language: &site.backend_language, url: site.site_url.trim_end_matches('/'), stories };
    Ok(([(header::CONTENT_TYPE, "application/rss+xml; charset=utf-8")], feed.render()?).into_response())
}

/// The old plain text list of headlines.
async fn ultramode(ctx: Ctx) -> Result {
    if !ctx.settings.ultramode || !public(&ctx).await? { return web::not_found(&ctx).await }
    let mut out = String::from("General purpose self-explanatory file with news headlines\n");
    for s in stories!("WHERE live ORDER BY published_at DESC, s.id DESC LIMIT 10").fetch_all(&ctx.app.db).await? {
        let time = text::short_date(s.published_at, "%Y-%m-%d %H:%M:%S");
        out += &format!("%%\n{}\n/news/{}\n{time}\n{}\n{}\n{}\n{}\n", s.title, s.id, s.admin, s.topic, s.comments, s.image_url());
    }
    Ok(([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], out).into_response())
}

/// Background work: stories whose time has come.
pub async fn publish_due(app: &crate::App) -> sqlx::Result<()> {
    let now = now();
    sqlx::query!("UPDATE stories SET live = 1 WHERE NOT live AND published_at <= ?", now).execute(&app.db).await?;
    Ok(())
}

/// Stories a member wrote, newest first.
pub async fn by_member(ctx: &Ctx, id: i64) -> Result<Vec<(String, String)>> {
    Ok(stories!("WHERE live AND author_id = ? ORDER BY published_at DESC, s.id DESC LIMIT 10", id).fetch_all(&ctx.app.db).await?
        .into_iter().map(|s| (format!("/news/{}", s.id), s.title)).collect())
}
