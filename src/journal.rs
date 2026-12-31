//! Journals of the members: public or private entries, with comments by other members.
use crate::{
    ctx::{Ctx, Fields}, db::now, error::Result, i18n::{filters, t}, members::{Activity, Member, award, clean_html, cut, valid_email}, text::{self, ALLOWED}, web,
};
use askama::Template;
use axum::{Router, extract::{Path, Query}, http::StatusCode, response::{IntoResponse, Response}, routing::{get, post}};
use std::collections::HashMap;

const MODULE: &str = "Journal";
/// Pictures in static/modules/Journal/images/moods.
const MOODS: &[&str] = &[
    "Angry", "Bah", "Cool", "Devilish", "Eek", "Entertained", "Frustrated", "Goofy", "Grrr", "Happy", "Ideas", "Kickback", "Mindless", "Normal", "Pissed", "Redfaced", "Scared", "Sick",
    "Uneasy", "Wink", "Wondering",
];

pub fn router() -> Router {
    Router::new()
        .route("/journal", get(async |ctx: Ctx| { web::enter(&ctx, MODULE).await?; ctx.html(&t("Users Journal"), &home(&ctx).await?).await }))
        .route("/journal/all", get(all))
        .route("/journal/search", get(search))
        .route("/journal/user/{name}", get(of_member))
        .route("/journal/mine", get(mine))
        .route("/journal/add", get(add).post(create))
        .route("/journal/{id}", get(view))
        .route("/journal/{id}/edit", get(edit).post(save))
        .route("/journal/{id}/delete", get(ask_delete).post(delete))
        .route("/journal/{id}/comment", get(comment).post(send_comment))
        .route("/journal/{id}/friend", get(friend).post(send))
        .route("/journal/comments/{id}/delete", post(delete_comment))
}

pub struct Entry { id: i64, user_id: i64, author: String, title: String, body: String, mood: String, public: bool, created_at: i64, updated_at: i64, comments: i64 }
impl Entry {
    fn date(&self) -> String { text::short_date(self.created_at, "%Y-%m-%d") }
    fn time(&self) -> String { text::short_date(self.created_at, "%H:%M:%S") }
    fn when(&self) -> String { stamp(self.created_at) }
    fn updated(&self) -> String { stamp(self.updated_at) }
    fn html(&self) -> String { clean_html(&self.body) }
    fn is_by(&self, user: &Option<i64>) -> bool { *user == Some(self.user_id) }
}
fn stamp(time: i64) -> String { text::short_date(time, "%Y-%m-%d @ %H:%M:%S") }

/// `entries!("WHERE …", arguments)`: every query for entries reads the same columns.
macro_rules! entries {
    ($rest:literal $(, $arg:expr)*) => {
        sqlx::query_as!(Entry,
            r#"SELECT e.id, e.user_id, u.username AS author, title, e.body, mood, public, e.created_at, e.updated_at,
                      (SELECT COUNT(*) FROM journal_comments c WHERE c.entry_id = e.id) AS "comments!: i64"
               FROM journal_entries e JOIN users u ON u.id = e.user_id "# + $rest $(, $arg)*)
    };
}

fn me(ctx: &Ctx) -> Option<i64> { ctx.user.as_ref().map(|u| u.id) }
/// The page of somebody without an account who tries to write.
async fn writer(ctx: &Ctx) -> Result<(i64, String)> {
    web::enter(ctx, MODULE).await?;
    if let Some(u) = &ctx.user { return Ok((u.id, u.username.clone())) }
    Err((StatusCode::FORBIDDEN, show(ctx, Say::Guest).await?).into_response().into())
}
/// An entry this visitor may read: private ones only belong to their author.
async fn find(ctx: &Ctx, id: i64) -> Result<Entry> {
    web::enter(ctx, MODULE).await?;
    let Some(e) = entries!("WHERE e.id = ?", id).fetch_optional(&ctx.app.db).await? else {
        return Err((StatusCode::NOT_FOUND, show(ctx, Say::Missing).await?).into_response().into());
    };
    if e.public || e.is_by(&me(ctx)) { return Ok(e) }
    Err((StatusCode::FORBIDDEN, show(ctx, Say::Private).await?).into_response().into())
}
/// An entry its author wants to change.
async fn own(ctx: &Ctx, id: i64) -> Result<Entry> {
    let (user, name) = writer(ctx).await?;
    let e = find(ctx, id).await?;
    if e.user_id == user { return Ok(e) }
    Err((StatusCode::FORBIDDEN, show(ctx, Say::NotYours(name)).await?).into_response().into())
}

/// The head all pages of the journal share.
#[derive(Template)]
#[template(path = "journal/frame.html")]
struct Frame<'a> { site: &'a str, member: bool, body: String }
fn frame(ctx: &Ctx, page: impl Template) -> Result<String> {
    Ok(Frame { site: &ctx.settings.site_name, member: ctx.user.is_some(), body: page.render()? }.render()?)
}
async fn show(ctx: &Ctx, page: impl Template) -> Result { ctx.html(&t("Users Journal"), &frame(ctx, page)?).await }

/// Short answers.
#[derive(Template)]
#[template(path = "journal/say.html")]
enum Say { Guest, Missing, Private, NotYours(String), Added, Deleted, CommentSaved { id: i64 }, CommentDeleted { id: i64 }, Sent { id: i64 }, AskDelete }

// ---- directory

#[derive(Template)]
#[template(path = "journal/directory.html")]
struct Directory { title: &'static str, authors: Vec<String>, member: bool, page: i64, pages: i64 }
/// The members who wrote most recently.
pub async fn home(ctx: &Ctx) -> Result<String> {
    let authors = sqlx::query_scalar!(
        r#"SELECT u.username AS "username!" FROM journal_entries e JOIN users u ON u.id = e.user_id WHERE public GROUP BY u.id ORDER BY MAX(e.created_at) DESC, MAX(e.id) DESC LIMIT 20"#
    ).fetch_all(&ctx.app.db).await?;
    frame(ctx, Directory { title: "The last 20 active journals", authors, member: ctx.user.is_some(), page: 1, pages: 1 })
}
const PER_PAGE: i64 = 200;
async fn all(ctx: Ctx, Query(q): Query<HashMap<String, String>>) -> Result {
    web::enter(&ctx, MODULE).await?;
    let count = sqlx::query_scalar!("SELECT COUNT(DISTINCT user_id) FROM journal_entries WHERE public").fetch_one(&ctx.app.db).await?;
    let pages = (count + PER_PAGE - 1).max(PER_PAGE) / PER_PAGE;
    let page = q.get("page").and_then(|p| p.parse().ok()).unwrap_or(1).clamp(1, pages);
    let skip = (page - 1) * PER_PAGE;
    let authors = sqlx::query_scalar!(
        "SELECT username FROM users u WHERE EXISTS (SELECT 1 FROM journal_entries WHERE user_id = u.id AND public) ORDER BY username LIMIT ? OFFSET ?", PER_PAGE, skip
    ).fetch_all(&ctx.app.db).await?;
    show(&ctx, Directory { title: "Alphabetical Listing of Journal Authors", authors, member: ctx.user.is_some(), page, pages }).await
}

// ---- searching

const PLACES: &[(&str, &str)] = &[("aid", "Members"), ("title", "Title"), ("bodytext", "Body Text"), ("comment", "Comments")];
#[derive(Template)]
#[template(path = "journal/search.html")]
struct Search { places: &'static [(&'static str, &'static str)] }
#[derive(Template)]
#[template(path = "journal/results.html")]
struct Results { exact: bool, query: String, list: Vec<Entry>, me: Option<i64>, own: bool }

async fn results(ctx: &Ctx, exact: bool, query: String, list: Vec<Entry>) -> Result {
    let me = me(ctx);
    show(ctx, Results { exact, query, own: list.iter().any(|e| e.is_by(&me)), list, me }).await
}
async fn search(ctx: Ctx, Query(q): Query<HashMap<String, String>>) -> Result {
    web::enter(&ctx, MODULE).await?;
    let get = |name| q.get(name).map_or("", |v: &String| v.trim());
    let (query, place) = (cut(get("forwhat"), 150), get("bywhat"));
    if query.is_empty() || !PLACES.iter().any(|(key, _)| *key == place) { return show(&ctx, Search { places: PLACES }).await }
    let like = text::contains(&query);
    let list = entries!(
        r"WHERE public AND CASE ?1 WHEN 'aid' THEN u.username LIKE ?2 ESCAPE '\' WHEN 'title' THEN title LIKE ?2 ESCAPE '\' WHEN 'bodytext' THEN e.body LIKE ?2 ESCAPE '\'
          ELSE EXISTS (SELECT 1 FROM journal_comments c WHERE c.entry_id = e.id AND c.body LIKE ?2 ESCAPE '\') END ORDER BY e.created_at DESC, e.id DESC LIMIT 200", place, like
    ).fetch_all(&ctx.app.db).await?;
    results(&ctx, false, query, list).await
}
async fn of_member(ctx: Ctx, Path(name): Path<String>) -> Result {
    web::enter(&ctx, MODULE).await?;
    let list = entries!("WHERE public AND u.username = ? ORDER BY e.created_at DESC, e.id DESC", name).fetch_all(&ctx.app.db).await?;
    results(&ctx, true, cut(&name, 60), list).await
}
/// Has this member written something everybody may read?
pub async fn has_entries(ctx: &Ctx, user: i64) -> Result<bool> {
    if crate::modules::access(ctx, MODULE).await? != crate::modules::Access::Granted { return Ok(false) }
    Ok(sqlx::query_scalar!(r#"SELECT EXISTS (SELECT 1 FROM journal_entries WHERE user_id = ? AND public) AS "n!: bool""#, user).fetch_one(&ctx.app.db).await?)
}

// ---- the own journal

#[derive(Template)]
#[template(path = "journal/mine.html")]
struct Mine { name: String, list: Vec<Entry>, all: bool, updated: bool, public: usize }
async fn mine(ctx: Ctx, Query(q): Query<HashMap<String, String>>) -> Result {
    let (user, name) = writer(&ctx).await?;
    let all = q.contains_key("all");
    let max = if all { -1 } else { 20 };
    let list = entries!("WHERE e.user_id = ? ORDER BY e.created_at DESC, e.id DESC LIMIT ?", user, max).fetch_all(&ctx.app.db).await?;
    show(&ctx, Mine { name, public: list.iter().filter(|e| e.public).count(), list, all, updated: q.contains_key("updated") }).await
}

#[derive(Default)]
struct Draft { title: String, body: String, mood: String, public: bool }
impl Draft {
    fn read(ctx: &Ctx, form: &Fields) -> Self {
        Self {
            title: cut(&text::censor(&ctx.settings, form.get("title")), 80), body: text::prepare(&ctx.settings, form.get("bodytext"), ""),
            mood: MOODS.iter().find(|m| **m == form.get("mood")).map_or(String::new(), |m| m.to_string()), public: form.get("status") != "no",
        }
    }
    fn is_empty(&self) -> bool { self.title.is_empty() || self.body.is_empty() }
}
#[derive(Template)]
#[template(path = "journal/write.html")]
struct Write { d: Draft, change: bool, error: bool, moods: &'static [&'static str], allowed: &'static str }
async fn write(ctx: &Ctx, d: Draft, change: bool, error: bool) -> Result { show(ctx, Write { d, change, error, moods: MOODS, allowed: ALLOWED }).await }

async fn add(ctx: Ctx) -> Result {
    writer(&ctx).await?;
    write(&ctx, Draft { public: true, ..Draft::default() }, false, false).await
}
async fn create(ctx: Ctx, form: Fields) -> Result {
    let (user, _) = writer(&ctx).await?;
    let d = Draft::read(&ctx, &form);
    if d.is_empty() { return write(&ctx, d, false, true).await }
    if !form.has_trap() {
        if let Some(page) = web::too_many_posts(&ctx, "/journal/mine").await? { return Ok(page) }
        let now = now();
        sqlx::query!(
            "INSERT INTO journal_entries (user_id, title, body, mood, public, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)", user, d.title, d.body, d.mood, d.public, now
        ).execute(&ctx.app.db).await?;
        award(&ctx, Activity::Journal).await?;
    }
    show(&ctx, Say::Added).await
}
async fn edit(ctx: Ctx, Path(id): Path<i64>) -> Result {
    let e = own(&ctx, id).await?;
    write(&ctx, Draft { title: e.title, body: e.body, mood: e.mood, public: e.public }, true, false).await
}
async fn save(ctx: Ctx, Path(id): Path<i64>, form: Fields) -> Result {
    own(&ctx, id).await?;
    let d = Draft::read(&ctx, &form);
    if d.is_empty() { return write(&ctx, d, true, true).await }
    let now = now();
    sqlx::query!("UPDATE journal_entries SET title = ?, body = ?, mood = ?, public = ?, updated_at = ? WHERE id = ?", d.title, d.body, d.mood, d.public, now, id).execute(&ctx.app.db).await?;
    web::go("/journal/mine?updated=1")
}
async fn ask_delete(ctx: Ctx, Path(id): Path<i64>) -> Result {
    own(&ctx, id).await?;
    show(&ctx, Say::AskDelete).await
}
async fn delete(ctx: Ctx, Path(id): Path<i64>) -> Result {
    own(&ctx, id).await?;
    sqlx::query!("DELETE FROM journal_entries WHERE id = ?", id).execute(&ctx.app.db).await?;
    show(&ctx, Say::Deleted).await
}

// ---- one entry and its comments

struct Comment { id: i64, name: String, known: bool, body: String, created_at: i64 }
impl Comment {
    fn when(&self) -> String { stamp(self.created_at) }
    fn html(&self) -> String { clean_html(&self.body) }
}
#[derive(Template)]
#[template(path = "journal/view.html")]
struct View { e: Entry, comments: Vec<Comment>, member: bool, own: bool }
async fn view(ctx: Ctx, Path(id): Path<i64>) -> Result {
    let e = find(&ctx, id).await?;
    let comments = sqlx::query_as!(Comment,
        r#"SELECT c.id, COALESCE(u.username, c.name) AS "name!: String", u.id IS NOT NULL AS "known!: bool", body, c.created_at
           FROM journal_comments c LEFT JOIN users u ON u.id = c.user_id WHERE entry_id = ? ORDER BY c.id"#, id
    ).fetch_all(&ctx.app.db).await?;
    show(&ctx, View { own: e.is_by(&me(&ctx)), e, comments, member: ctx.user.is_some() }).await
}

#[derive(Template)]
#[template(path = "journal/comment.html")]
struct CommentForm;
async fn comment(ctx: Ctx, Path(id): Path<i64>) -> Result {
    writer(&ctx).await?;
    find(&ctx, id).await?;
    show(&ctx, CommentForm).await
}
async fn send_comment(ctx: Ctx, Path(id): Path<i64>, form: Fields) -> Result {
    let (user, name) = writer(&ctx).await?;
    find(&ctx, id).await?;
    let body = text::prepare(&ctx.settings, form.get("comment"), "");
    if body.is_empty() { return show(&ctx, CommentForm).await }
    // As with all comments, members with devil karma are not told that nothing was published.
    if !form.has_trap() && ctx.user.as_ref().is_some_and(|u| u.karma != 3) {
        if let Some(page) = web::too_many_posts(&ctx, &format!("/journal/{id}")).await? { return Ok(page) }
        let now = now();
        sqlx::query!("INSERT INTO journal_comments (entry_id, user_id, name, body, created_at) VALUES (?, ?, ?, ?, ?)", id, user, name, body, now).execute(&ctx.app.db).await?;
        award(&ctx, Activity::JournalComment).await?;
    }
    show(&ctx, Say::CommentSaved { id }).await
}
/// The author of the entry decides which comments stay.
async fn delete_comment(ctx: Ctx, Path(id): Path<i64>) -> Result {
    writer(&ctx).await?;
    let entry = sqlx::query_scalar!("SELECT entry_id FROM journal_comments WHERE id = ?", id).fetch_optional(&ctx.app.db).await?;
    let e = own(&ctx, entry.unwrap_or(0)).await?;
    sqlx::query!("DELETE FROM journal_comments WHERE id = ?", id).execute(&ctx.app.db).await?;
    show(&ctx, Say::CommentDeleted { id: e.id }).await
}

// ---- telling a friend

#[derive(Template)]
#[template(path = "journal/friend.html")]
struct Friend<'a> { title: &'a str, error: Option<String>, fields: [&'a str; 4] }
async fn friend(ctx: Ctx, Path(id): Path<i64>) -> Result {
    let e = find(&ctx, id).await?;
    let m = match me(&ctx) { Some(id) => Member::load(&ctx.app.db, id).await?, None => None };
    let (name, email) = m.as_ref().map_or(("", ""), |m| (if m.name.is_empty() { &m.username } else { &m.name }, &m.email));
    show(&ctx, Friend { title: &e.title, error: None, fields: [name, email, "", ""] }).await
}
async fn send(ctx: Ctx, Path(id): Path<i64>, form: Fields) -> Result<Response> {
    let e = find(&ctx, id).await?;
    let line = |name| cut(form.get(name), 60).replace(['\r', '\n'], " ");
    let (name, mail, friend, to) = (line("yname"), form.get("ymail"), line("fname"), form.get("fmail"));
    let error = if name.is_empty() || friend.is_empty() { Some("You must complete all compulsory fields") }
        else if !valid_email(mail) || !valid_email(to) { Some("ERROR: Invalid Email") }
        else if ctx.app.mail_limiter.blocked(&ctx.ip) { Some("Too many attempts. Please try again later.") } else { None };
    if let Some(error) = error { return show(&ctx, Friend { title: &e.title, error: Some(t(error)), fields: [&name, mail, &friend, to] }).await }
    if !form.has_trap() {
        ctx.app.mail_limiter.hit(&ctx.ip);
        let (site, url) = (&ctx.settings.site_name, ctx.settings.site_url.trim_end_matches('/'));
        let text = format!(
            "{} {friend}:\n\n{} {name} <{mail}> {}\n\n\n{}\nURL: {url}/journal/{id}\n\n\n{}\n\n---\n{site}\n{url}", t("Hello"), t("Your Friend"),
            t("considered the following Journal interesting and wanted to send it to you."), e.title, t("There are more Journals to read at our site.")
        );
        ctx.app.mail(to, format!("{} {site}", t("Interesting Journal at")), text);
    }
    show(&ctx, Say::Sent { id }).await
}
