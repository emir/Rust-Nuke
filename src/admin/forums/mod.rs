//! Administration of the forums: overview, configuration and members. The rest is in the files next to this one.
mod access;
mod lists;
mod manage;

use super::{go, need};
use crate::{
    ctx::{AdminCtx, Ctx, Fields}, db::now, error::Result, forums::{self, Board, bbcode::HTML_TAGS}, i18n::{filters, t}, members::{self, avatar_url, cut},
    settings::Settings, web,
};
use askama::Template;
use axum::{Router, extract::{Path, Query}, routing::get};
use std::collections::HashMap;

const MODULE: &str = forums::MODULE;
type Q = Query<HashMap<String, String>>;

pub fn router() -> Router {
    Router::new()
        .route("/forums", get(index))
        .route("/forums/config", get(config).post(save_config))
        .route("/forums/massemail", get(compose).post(send))
        .route("/forums/avatars", get(avatars))
        .route("/forums/users", get(users))
        .route("/forums/users/{id}", get(user).post(save_user))
        .merge(access::router())
        .merge(lists::router())
        .merge(manage::router())
}

// ---- what all these pages share

#[derive(Template)]
#[template(path = "admin/forums/frame.html")]
struct Frame<'a> { title: &'a str, intro: &'a str, body: String }
async fn page(ctx: &Ctx, title: &str, intro: &str, body: impl Template) -> Result {
    ctx.page(&t(title), Frame { title, intro, body: body.render()? }).await
}

#[derive(Template)]
#[template(path = "admin/forums/message.html")]
struct Message<'a> { head: &'a str, text: String, back: &'a str, name: &'a str }
/// "Information": what has been done, with a way back.
async fn done(ctx: &Ctx, title: &str, text: &str, (back, name): (&str, &str)) -> Result {
    page(ctx, title, "", Message { head: "Information", text: t(text), back, name }).await
}
async fn problem(ctx: &Ctx, title: &str, text: &str, (back, name): (&str, &str)) -> Result {
    page(ctx, title, "", Message { head: "Error", text: t(text), back, name }).await
}

/// A button "up:3" says what to do and with which one.
fn button(form: &Fields) -> (&str, i64) {
    let (what, id) = form.get("op").split_once(':').unwrap_or((form.get("op"), ""));
    (what, id.parse().unwrap_or(0))
}

async fn find_user(ctx: &Ctx, name: &str) -> Result<Option<i64>> {
    Ok(sqlx::query_scalar!(r#"SELECT id AS "id!" FROM users WHERE username = ?"#, name).fetch_optional(&ctx.app.db).await?)
}

// ---- overview

struct Seen { id: Option<i64>, name: String, login: String, seen: String, url: String, place: String, ip: String }
#[derive(Template)]
#[template(path = "admin/forums/index.html")]
struct Index { stats: Vec<[(&'static str, String); 2]>, seen: Vec<Seen> }

async fn index(AdminCtx(ctx, _): AdminCtx) -> Result {
    need(&ctx, MODULE).await?;
    let b = Board::load(ctx, "index", None).await?;
    let s = sqlx::query!(
        r#"SELECT (SELECT COUNT(*) FROM forum_posts) AS "posts!: i64", (SELECT COUNT(*) FROM forum_topics WHERE moved_to IS NULL) AS "topics!: i64",
             (SELECT COUNT(*) FROM users) AS "users!: i64", (SELECT MIN(created_at) FROM users) AS "started!: i64",
             (SELECT COALESCE(SUM(length(image)), 0) FROM avatars) AS "avatars!: i64",
             (SELECT page_count * page_size FROM pragma_page_count(), pragma_page_size()) AS "size!: i64""#
    ).fetch_one(b.db()).await?;
    let days = ((now() - s.started) as f64 / 86400.0).max(1.0);
    let per_day = |n: i64| format!("{:.2}", n as f64 / days);
    let size = |bytes: i64| if bytes >= 1 << 20 { format!("{:.2} MB", bytes as f64 / 1048576.0) } else { format!("{:.2} KB", bytes as f64 / 1024.0) };
    let stats = vec![
        [("Number of posts:", s.posts.to_string()), ("Posts per day:", per_day(s.posts))],
        [("Number of topics:", s.topics.to_string()), ("Topics per day:", per_day(s.topics))],
        [("Number of users:", s.users.to_string()), ("Users per day:", per_day(s.users))],
        [("Board started:", b.date(s.started)), ("Avatar directory size:", size(s.avatars))],
        [("Database size:", size(s.size)), ("Gzip compression:", t("ON"))],
    ];
    let since = now() - forums::ONLINE;
    let rows = sqlx::query!(
        r#"SELECT o.forum_seen, o.forum_from, o.forum_place, o.forum_id, o.forum_ip, u.id AS "id?", COALESCE(u.username, '') AS "name!: String"
           FROM online o LEFT JOIN users u ON u.id = o.user_id WHERE o.forum_seen > ? ORDER BY u.id IS NULL, o.forum_seen DESC LIMIT 200"#, since
    ).fetch_all(b.db()).await?;
    let seen = rows.into_iter().map(|r| {
        let (url, place) = forums::people::place(&b, &r.forum_place, b.forums.iter().find(|f| Some(f.id) == r.forum_id));
        Seen { id: r.id, name: r.name, login: b.time(r.forum_from), seen: b.time(r.forum_seen), url, place, ip: r.forum_ip }
    }).collect();
    page(&b.ctx, "Welcome to the Forums",
        "This screen will give you a quick overview of all the various statistics of your board. The links on this screen will allow you to control every aspect of your forum experience, each screen will have instructions on how to use the tools.",
        Index { stats, seen }).await
}

// ---- configuration

#[derive(Template)]
#[template(path = "admin/forums/config.html")]
struct Config<'a> { s: &'a Settings, zones: Vec<(i64, String)> }
const CONFIG: (&str, &str) = ("/admin/forums/config", "General Configuration");

async fn config(AdminCtx(ctx, _): AdminCtx) -> Result {
    need(&ctx, MODULE).await?;
    let hour = |z: i64| if z == 0 { t("GMT") } else { format!("{} {} {} {}", t("GMT"), if z < 0 { '-' } else { '+' }, z.abs(), t(if z.abs() == 1 { "Hour" } else { "Hours" })) };
    page(&ctx, CONFIG.1, "The form below will allow you to customize all the general board options. For User and Forum configurations use the related links on the forum administration index.",
        Config { s: &ctx.settings, zones: (-12..=12).map(|z| (z, hour(z))).collect() }).await
}

/// The settings on this page and what they may be. Texts and switches have no limits.
const NUMBERS: [(&str, i64, i64); 9] = [
    ("forum_flood", 0, 9999), ("forum_topics", 1, 200), ("forum_posts", 1, 100), ("forum_hot", 1, 9999), ("forum_zone", -12, 12), ("forum_poll_options", 2, 50),
    ("pm_inbox", 1, 9999), ("pm_sentbox", 1, 9999), ("pm_savebox", 1, 9999),
];
const SWITCHES: [&str; 8] = ["forum_closed", "forum_email", "forum_prune", "pm_on", "forum_html", "forum_bbcode", "forum_smilies", "forum_signatures"];

async fn save_config(AdminCtx(ctx, _): AdminCtx, form: Fields) -> Result {
    need(&ctx, MODULE).await?;
    ctx.app.change_settings(|s| {
        for (key, min, max) in NUMBERS {
            if form.get(key).parse().is_ok_and(|n: i64| (min..=max).contains(&n)) { s.set(key, form.get(key)) }
        }
        for key in SWITCHES { if form.has(key) { s.set(key, form.get(key)) } }
        if !form.get("forum_date").is_empty() { s.forum_date = cut(form.get("forum_date"), 60) }
        if form.has("forum_html_tags") {
            let tags: Vec<_> = form.get("forum_html_tags").split(',').map(|t| t.trim().to_lowercase()).filter(|t| HTML_TAGS.contains(&t.as_str())).collect();
            s.forum_html_tags = tags.join(",");
        }
    }).await?;
    done(&ctx, CONFIG.1, "Forum Configuration Updated Successfully", CONFIG).await
}

// ---- mass email

#[derive(Template)]
#[template(path = "admin/forums/massemail.html")]
struct Compose { groups: Vec<(i64, String)> }
const EMAIL: (&str, &str) = ("/admin/forums/massemail", "Mass Email");

async fn compose(AdminCtx(ctx, _): AdminCtx) -> Result {
    need(&ctx, MODULE).await?;
    let mut groups = vec![(0, t("All Users"))];
    groups.extend(access::groups(&ctx).await?);
    page(&ctx, "Email", "Here you can email a message to either all of your users, or all users of a specific group. Everybody gets a mail of their own, so nobody sees the addresses of the others. The mails are sent in the background; with many users this can take a while.",
        Compose { groups }).await
}
async fn send(AdminCtx(ctx, _): AdminCtx, form: Fields) -> Result {
    need(&ctx, MODULE).await?;
    let (group, subject, message) = (form.int("g"), cut(&form.get("subject").replace(['\r', '\n'], " "), 100), form.get("message"));
    if subject.is_empty() || message.is_empty() { return problem(&ctx, "Email", "You must enter a subject and a message.", EMAIL).await }
    let people = sqlx::query!(
        "SELECT username, email FROM users WHERE ?1 = 0 OR id IN (SELECT user_id FROM usergroup_members WHERE group_id = ?1 AND NOT pending) ORDER BY id", group
    ).fetch_all(&ctx.app.db).await?;
    if people.is_empty() { return problem(&ctx, "Email", "This group has no members.", EMAIL).await }
    let letters = people.into_iter().map(|p| (p.email, members::letter(&ctx.app, &p.username, message))).collect();
    ctx.app.mail_all(letters, subject);
    done(&ctx, "Email", "Your message has been sent", EMAIL).await
}

// ---- avatars members uploaded

struct Avatar { id: i64, name: String, url: String, kind: String, bytes: i64 }
#[derive(Template)]
#[template(path = "admin/forums/avatars.html")]
struct Avatars { all: Vec<Avatar> }
async fn avatars(AdminCtx(ctx, _): AdminCtx) -> Result {
    need(&ctx, MODULE).await?;
    let rows = sqlx::query!(r#"SELECT u.id, u.username, u.avatar, a.mime, length(a.image) AS "bytes!: i64" FROM avatars a JOIN users u ON u.id = a.user_id ORDER BY u.username"#)
        .fetch_all(&ctx.app.db).await?;
    let all = rows.into_iter().map(|a| Avatar { url: avatar_url(a.id, &a.avatar), id: a.id, name: a.username, kind: a.mime, bytes: a.bytes }).collect();
    page(&ctx, "Avatar Management", "The table below shows all currently stored uploaded avatars. These are only the avatars which were selected to be uploaded by users, this will not show avatars currently in the gallery. An avatar disappears together with its user, or when the user chooses another one.",
        Avatars { all }).await
}

// ---- members

const USERS: (&str, &str) = ("/admin/forums/users", "User Administration");
const USERS_INTRO: &str = "Here you can change your user's information and certain specific options. To modify the users permissions please use the user and group permissions system.";

#[derive(Template)]
#[template(path = "admin/forums/find_user.html")]
struct FindUser<'a> { action: &'a str, head: &'a str }
async fn users(AdminCtx(ctx, _): AdminCtx, Query(q): Q) -> Result {
    need(&ctx, MODULE).await?;
    let Some(name) = q.get("username") else { return page(&ctx, USERS.1, USERS_INTRO, FindUser { action: USERS.0, head: "Select a User" }).await };
    match find_user(&ctx, name.trim()).await? {
        Some(id) => go(&format!("/admin/forums/users/{id}")),
        None => problem(&ctx, USERS.1, "Sorry, but that user does not exist", USERS).await,
    }
}

struct Person { id: i64, username: String, rank_id: Option<i64>, allow_pm: bool }
#[derive(Template)]
#[template(path = "admin/forums/user.html")]
struct EditUser { u: Person, ranks: Vec<(i64, String)> }
async fn special_ranks(ctx: &Ctx) -> Result<Vec<(i64, String)>> {
    Ok(forums::ranks(&ctx.app.db).await?.into_iter().filter(|r| r.special).map(|r| (r.id, r.title)).collect())
}
async fn user(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    need(&ctx, MODULE).await?;
    let Some(u) = sqlx::query_as!(Person, "SELECT id, username, rank_id, allow_pm FROM users WHERE id = ?", id).fetch_optional(&ctx.app.db).await? else { return web::not_found(&ctx).await };
    let mut ranks = vec![(0, t("No special rank assigned"))];
    ranks.extend(special_ranks(&ctx).await?);
    page(&ctx, USERS.1, USERS_INTRO, EditUser { u, ranks }).await
}
async fn save_user(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>, form: Fields) -> Result {
    need(&ctx, MODULE).await?;
    let rank = special_ranks(&ctx).await?.into_iter().map(|r| r.0).find(|r| *r == form.int("rank"));
    let pm = form.yes("allow_pm");
    sqlx::query!("UPDATE users SET rank_id = ?, allow_pm = ? WHERE id = ?", rank, pm, id).execute(&ctx.app.db).await?;
    done(&ctx, USERS.1, "User's profile was successfully updated.", USERS).await
}
