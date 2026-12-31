//! One story: reading, printing, rating, telling a friend.
use super::{MODULE, Story, find};
use crate::{
    blocks::{self, Shown}, comments::{self, Item}, ctx::{Ctx, Fields}, db::{self, now}, error::Result, i18n::{filters, t},
    members::{self, Activity, Member, cut, valid_email}, surveys, web::{self, Notice},
};
use askama::Template;
use axum::{extract::{Path, Query}, http::StatusCode, response::{Html, IntoResponse}};
use std::collections::HashMap;

async fn open(ctx: &Ctx, id: i64) -> Result<Story> {
    web::enter(ctx, MODULE).await?;
    match find(ctx, id).await? { Some(s) => Ok(s), None => Err(web::not_found(ctx).await?.into()) }
}

struct Topic { id: i64, title: String, image: String }
impl Topic { fn image_url(&self) -> String { super::topics::image_url(self.id, &self.image) } }

#[derive(Template)]
#[template(path = "news/article.html")]
struct Article<'a> { s: &'a Story, anonymous: &'a str, boxes: Vec<Shown>, topics: Vec<Topic> }
#[derive(Template)]
#[template(path = "news/related.html")]
struct Related<'a> { s: &'a Story, links: Vec<(String, String)>, most_read: Option<(i64, String)> }
#[derive(Template)]
#[template(path = "news/rating.html")]
struct Rating<'a> { s: &'a Story }
#[derive(Template)]
#[template(path = "news/options.html")]
struct Options { id: i64, member: bool, admin: bool }

pub async fn show(ctx: Ctx, Path(id): Path<i64>, Query(q): Query<HashMap<String, String>>) -> Result {
    let mut s = open(&ctx, id).await?;
    let db = &ctx.app.db;
    sqlx::query!("UPDATE stories SET reads = reads + 1 WHERE id = ?", id).execute(db).await?;
    s.reads += 1;

    let links = sqlx::query!("SELECT name, url FROM topic_links WHERE topic_id = ? ORDER BY id", s.topic_id).fetch_all(db).await?;
    let most_read = sqlx::query!("SELECT id, title FROM stories WHERE live AND topic_id = ? ORDER BY reads DESC, id DESC LIMIT 1", s.topic_id).fetch_optional(db).await?;
    let poll = sqlx::query_scalar!("SELECT id FROM polls WHERE story_id = ?", id).fetch_optional(db).await?;
    let poll = match poll { Some(p) => surveys::booth(&ctx, p, true).await?, None => None };
    let related = Related { s: &s, links: links.into_iter().map(|l| (l.name, l.url)).collect(), most_read: most_read.map(|m| (m.id, m.title)) };
    let options = Options { id, member: ctx.user.is_some(), admin: ctx.manages(MODULE) };
    let boxes = [
        ("Article's Poll", poll), ("Login", blocks::login_box(&ctx).await?), ("Related Links", Some(related.render()?)),
        ("Article Rating", Some(Rating { s: &s }.render()?)), ("Options", Some(options.render()?)),
    ].into_iter().filter(|b| b.1.is_some()).map(|(title, html)| Shown { title: t(title), position: String::new(), class: "p-px", html }).collect();
    let topics = sqlx::query_as!(Topic, "SELECT id, title, image FROM topics JOIN story_topics ON topic_id = id WHERE story_id = ? ORDER BY title", id).fetch_all(db).await?;

    let mut body = Article { s: &s, anonymous: &ctx.settings.anonymous, boxes, topics }.render()?;
    if ctx.settings.article_comm && s.comments_open {
        body += &comments::show(&ctx, Item::Story(id), &s.title, &q).await?;
    } else {
        body += &Closed.render()?;
    }
    ctx.html(&s.title, &body).await
}
#[derive(Template)]
#[template(source = r#"<section class="table-box">
<p class="text-center">{{ "Sorry, Comments are not available for this article."|t }}</p>
</section>"#, ext = "html")]
struct Closed;

#[derive(Template)]
#[template(path = "news/print.html")]
struct Print<'a> { s: Story, site: &'a str, url: &'a str }

pub async fn print(ctx: Ctx, Path(id): Path<i64>) -> Result {
    let s = open(&ctx, id).await?;
    Ok(Html(Print { s, site: &ctx.settings.site_name, url: ctx.settings.site_url.trim_end_matches('/') }.render()?).into_response())
}

// ---- rating

#[derive(Template)]
#[template(path = "news/rated.html")]
struct Rated<'a> { site: &'a str, s: &'a Story, vote: Option<i64> }

pub async fn rate(ctx: Ctx, Path(id): Path<i64>, form: Fields) -> Result {
    let s = open(&ctx, id).await?;
    let title = t("Article Rating");
    let score = form.int("score");
    if !(1..=5).contains(&score) {
        let head = format!("{}: {title}", ctx.settings.site_name);
        return ctx.page(&title, Notice { title: &head, text: t("You didn't selected any score for the article!"), back: &format!("/news/{id}") }).await;
    }
    // Members vote once, guests once a day per address.
    let (user, now) = (ctx.user.as_ref().map(|u| u.id), now());
    let day = now - 86400;
    let mut tx = db::write(&ctx.app.db).await?;
    let first = sqlx::query!(
        "INSERT INTO story_votes (story_id, user_id, ip, score, created_at) SELECT ?1, ?2, ?3, ?4, ?5
         WHERE NOT EXISTS (SELECT 1 FROM story_votes WHERE story_id = ?1 AND CASE WHEN ?2 IS NULL THEN ip = ?3 AND created_at > ?6 ELSE user_id = ?2 END)",
        id, user, ctx.ip, score, now, day
    ).execute(&mut *tx).await?.rows_affected() > 0;
    tx.commit().await?;
    if first { members::award(&ctx, Activity::NewsVote).await? }
    ctx.page(&title, Rated { site: &ctx.settings.site_name, s: &s, vote: first.then_some(score) }).await
}

// ---- telling a friend

#[derive(Template)]
#[template(path = "news/friend.html")]
struct Friend<'a> { s: &'a Story, error: Option<String>, fields: [&'a str; 4] }
#[derive(Template)]
#[template(path = "news/friend_sent.html")]
struct FriendSent<'a> { s: &'a Story, friend: &'a str }

/// Only members can send mail from here.
async fn sender(ctx: &Ctx) -> Result<Member> {
    if let Some(u) = &ctx.user && let Some(m) = Member::load(&ctx.app.db, u.id).await? { return Ok(m) }
    let page = crate::account::login_page(ctx, &t("User Registration/Login")).await?;
    Err((StatusCode::UNAUTHORIZED, page).into_response().into())
}

pub async fn friend(ctx: Ctx, Path(id): Path<i64>) -> Result {
    let s = open(&ctx, id).await?;
    let m = sender(&ctx).await?;
    ctx.page(&t("Send this Story to a Friend"), Friend { s: &s, error: None, fields: [&m.username, &m.email, "", ""] }).await
}

pub async fn send(ctx: Ctx, Path(id): Path<i64>, form: Fields) -> Result {
    let s = open(&ctx, id).await?;
    sender(&ctx).await?;
    let line = |name| cut(form.get(name), 60).replace(['\r', '\n'], " ");
    let (name, mail, friend, to) = (line("yname"), form.get("ymail"), line("fname"), form.get("fmail"));
    let error = if name.is_empty() || friend.is_empty() { Some("You must complete all compulsory fields") }
        else if !valid_email(mail) || !valid_email(to) { Some("ERROR: Invalid Email") }
        else if ctx.app.mail_limiter.blocked(&ctx.ip) { Some("Too many attempts. Please try again later.") } else { None };
    if let Some(error) = error {
        return ctx.page(&t("Send this Story to a Friend"), Friend { s: &s, error: Some(t(error)), fields: [&name, mail, &friend, to] }).await;
    }
    ctx.app.mail_limiter.hit(&ctx.ip);
    let (site, url) = (&ctx.settings.site_name, ctx.settings.site_url.trim_end_matches('/'));
    let text = format!(
        "{} {friend}:\n\n{} {name} <{mail}> {}\n\n\n{}\n({} {})\n{} {}\n\nURL: {url}/news/{id}\n\n{} {site}\n{url}",
        t("Hello"), t("Your Friend"), t("considered the following article interesting and wanted to send it to you."), s.title,
        t("Date:"), s.when(), t("Topic:"), s.topic, t("You can read interesting articles at")
    );
    ctx.app.mail(to, format!("{} {site}", t("Interesting Article at")), text);
    members::award(&ctx, Activity::NewsFriend).await?;
    ctx.page(&t("Send this Story to a Friend"), FriendSent { s: &s, friend: &friend }).await
}
