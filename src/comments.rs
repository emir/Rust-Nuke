//! One comment system for every module: reading, writing, moderating.
use crate::{
    ctx::{Ctx, Fields}, db::{self, now}, error::Result, i18n::{filters, t}, members::{self, Activity, Member, clean_html, cut},
    text::{self, ALLOWED, FORMATS}, web::{self, Notice},
};
use askama::Template;
use axum::{Router, extract::{Path, Query}, http::StatusCode, response::{IntoResponse, Redirect}, routing::{get, post}};
use std::collections::HashMap;

/// What can be commented on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item { Story(i64), Poll(i64) }
impl Item {
    pub fn from_keys(story: Option<i64>, poll: Option<i64>) -> Self { story.map_or(Self::Poll(poll.unwrap_or(0)), Self::Story) }
    fn keys(self) -> (Option<i64>, Option<i64>) { match self { Self::Story(id) => (Some(id), None), Self::Poll(id) => (None, Some(id)) } }
    pub fn module(self) -> &'static str { match self { Self::Story(_) => "News", Self::Poll(_) => "Surveys" } }
    fn base(self) -> String { match self { Self::Story(id) => format!("/news/{id}"), Self::Poll(id) => format!("/surveys/{id}") } }
    /// The page that shows the comments.
    pub fn page(self) -> String { match self { Self::Story(id) => format!("/news/{id}"), Self::Poll(id) => format!("/surveys/{id}/results") } }
    pub fn activity(self) -> Activity { match self { Self::Story(_) => Activity::NewsComment, Self::Poll(_) => Activity::PollComment } }
}

pub fn router() -> Router {
    fn routes(prefix: &str, item: fn(i64) -> Item) -> Router {
        Router::new()
            .route(&format!("{prefix}/{{id}}/comments/{{cid}}"), get(async move |c: Ctx, Path((id, cid)): Path<(i64, i64)>, q: Query<_>| one(c, item(id), cid, q.0).await))
            .route(&format!("{prefix}/{{id}}/reply"), get(async move |c: Ctx, Path(id): Path<i64>, q: Query<Vec<(String, String)>>| write(c, item(id), q.0).await)
                .post(async move |c: Ctx, Path(id): Path<i64>, f: Fields| send(c, item(id), f).await))
            .route(&format!("{prefix}/{{id}}/moderate"), post(async move |c: Ctx, Path(id): Path<i64>, f: Fields| moderate(c, item(id), f).await))
    }
    routes("/news", Item::Story).merge(routes("/surveys", Item::Poll))
}

pub const REASONS: [&str; 11] =
    ["As Is", "Offtopic", "Flamebait", "Troll", "Redundant", "Insighful", "Interesting", "Informative", "Funny", "Overrated", "Underrated"];

#[derive(Clone, Debug)]
pub struct Comment {
    pub id: i64,
    pub parent_id: Option<i64>,
    pub user_id: Option<i64>,
    pub name: String,
    pub email: String,
    pub url: String,
    pub karma: i64,
    pub ip: String,
    pub subject: String,
    pub body: String,
    pub score: i64,
    pub reason: i64,
    pub created_at: i64,
}
impl Comment {
    pub fn when(&self) -> String { text::long_date(self.created_at) }
    pub fn title(&self) -> String { if self.subject.is_empty() { format!("[{}]", t("No Subject")) } else { self.subject.clone() } }
    pub fn html(&self) -> String { clean_html(&self.body) }
    fn reason_name(&self) -> &'static str { REASONS.get(self.reason as usize).copied().unwrap_or("") }
}

/// Everything approved, oldest first.
async fn load(ctx: &Ctx, item: Item) -> Result<Vec<Comment>> {
    let (story, poll) = item.keys();
    Ok(sqlx::query_as!(Comment,
        r#"SELECT c.id, parent_id, user_id, COALESCE(u.username, c.name) AS "name!", COALESCE(u.url, '') AS "url!", COALESCE(u.karma, 0) AS "karma!: i64",
             CASE WHEN COALESCE(u.fake_email, '') <> '' THEN u.fake_email WHEN u.show_email THEN u.email ELSE '' END AS "email!: String",
             ip, subject, body, score, reason, c.created_at
           FROM comments c LEFT JOIN users u ON u.id = c.user_id
           WHERE approved AND story_id IS ? AND poll_id IS ? ORDER BY c.created_at, c.id"#, story, poll
    ).fetch_all(&ctx.app.db).await?)
}

// ---- reading

#[derive(Clone)]
struct View { mode: String, order: i64, threshold: i64, hide_scores: bool, max: i64 }
const MODES: &[(&str, &str)] = &[("nocomments", "No Comments"), ("nested", "Nested"), ("flat", "Flat"), ("thread", "Thread")];
const ORDERS: &[(i64, &str)] = &[(0, "Oldest First"), (1, "Newest First"), (2, "Highest Scores First")];
const THRESHOLDS: &[(i64, &str)] = &[(-1, "-1"), (0, "0"), (1, "1"), (2, "2"), (3, "3"), (4, "4"), (5, "5")];

/// The member's own settings, unless the address asks for something else.
async fn view(ctx: &Ctx, q: &HashMap<String, String>) -> Result<View> {
    let mut v = View { mode: "thread".into(), order: 0, threshold: 0, hide_scores: false, max: ctx.settings.comment_limit };
    if let Some(u) = &ctx.user && let Some(m) = Member::load(&ctx.app.db, u.id).await? {
        v = View { mode: m.comment_mode, order: m.comment_order, threshold: m.threshold, hide_scores: m.hide_scores, max: if m.comment_max > 0 { m.comment_max } else { v.max } };
    }
    if let Some(mode) = q.get("mode") && MODES.iter().any(|m| m.0 == mode) { v.mode = mode.clone() }
    let number = |name: &str, list: &[(i64, &str)]| q.get(name).and_then(|n| n.parse().ok()).filter(|n| list.iter().any(|o| o.0 == *n));
    if let Some(n) = number("order", ORDERS) { v.order = n }
    if let Some(n) = number("thold", THRESHOLDS) { v.threshold = n }
    Ok(v)
}

fn may_post(ctx: &Ctx) -> bool { ctx.user.is_some() || ctx.settings.anon_post }
fn may_moderate(ctx: &Ctx, item: Item) -> bool {
    match ctx.settings.moderate { 1 => ctx.manages(item.module()), 2 => ctx.user.is_some(), _ => false }
}

#[derive(Template)]
#[template(path = "comments/bar.html")]
struct Bar<'a> {
    title: &'a str, page: String, base: String, story: Option<i64>, count: usize, member: bool, may_post: bool, v: &'a View,
    modes: &'static [(&'static str, &'static str)], orders: &'static [(i64, &'static str)], thresholds: &'static [(i64, &'static str)],
}
#[derive(Template)]
#[template(path = "comments/comment.html")]
struct Full<'a> {
    c: &'a Comment, base: String, page: String, anonymous: &'a str, html: String, cut: bool, score: bool, admin: bool, may_post: bool,
    parent: Option<i64>, root: bool, moderate: bool, reasons: &'static [&'static str],
}
#[derive(Template)]
#[template(path = "comments/link.html")]
struct Link<'a> { c: &'a Comment, base: String, anonymous: &'a str }
#[derive(Template)]
#[template(path = "comments/moderate.html")]
struct Moderation { action: String, body: String }

struct Page<'a> { ctx: &'a Ctx, item: Item, title: &'a str, all: Vec<Comment>, v: View }

impl Page<'_> {
    fn bar(&self) -> Result<String> {
        let story = match self.item { Item::Story(id) => Some(id), _ => None };
        Ok(Bar {
            title: self.title, page: self.item.page(), base: self.item.base(), story, count: self.all.len(), member: self.ctx.user.is_some(),
            may_post: may_post(self.ctx), v: &self.v, modes: MODES, orders: ORDERS, thresholds: THRESHOLDS,
        }.render()?)
    }
    /// `whole`: on its own page, uncut and with links to where it belongs.
    fn full(&self, c: &Comment, whole: bool) -> Result<String> {
        let ctx = self.ctx;
        let shorten = !whole && c.body.chars().count() as i64 > self.v.max;
        let html = if shorten { clean_html(&cut(&c.body, self.v.max as usize)) } else { c.html() };
        let admin = ctx.manages(self.item.module());
        let own = ctx.user.as_ref().is_some_and(|u| Some(u.id) == c.user_id);
        Ok(Full {
            c, base: self.item.base(), page: self.item.page(), anonymous: &ctx.settings.anonymous, html, cut: shorten, score: !self.v.hide_scores, admin,
            may_post: may_post(ctx), parent: c.parent_id.filter(|_| whole), root: whole, moderate: may_moderate(ctx, self.item) && (admin || !own), reasons: &REASONS,
        }.render()?)
    }
    /// All answers below a comment with their depth, in reading order. No recursion: threads can be very long.
    fn replies(&self, id: i64) -> Vec<(usize, &Comment)> {
        let mut children: HashMap<i64, Vec<&Comment>> = HashMap::new();
        for c in self.all.iter().rev().filter(|c| c.score >= self.v.threshold) {
            if let Some(parent) = c.parent_id { children.entry(parent).or_default().push(c) }
        }
        let below = |id, depth| children.get(&id).into_iter().flatten().map(move |c| (depth, *c)).collect::<Vec<_>>();
        let (mut found, mut open) = (vec![], below(id, 1));
        while let Some((depth, c)) = open.pop() {
            found.push((depth, c));
            open.extend(below(c.id, depth + 1));
        }
        found
    }
    /// A comment and what was answered to it, as one box.
    fn thread(&self, c: &Comment, whole: bool) -> Result<String> {
        const DEEPEST: usize = 20; // deeper answers are not indented any further
        let mut out = String::from("<section class=\"table-box\">\n") + &self.full(c, whole)?;
        let replies = self.replies(c.id);
        if self.v.mode == "flat" {
            if !replies.is_empty() { out += "<hr class=\"my-2 border-[#888]\">\n" }
            for (_, r) in replies { out += &self.full(r, false)? }
        } else {
            let nested = self.v.mode == "nested";
            let (open, close) = if nested { ("<div class=\"pl-6 sm:pl-10\">", "</div>\n") } else { ("<ul class=\"list-disc pl-8\">", "</li></ul>\n") };
            let mut level = 0;
            for (depth, r) in replies {
                let depth = depth.min(DEEPEST);
                if depth > level { out += open } else {
                    out += &close.repeat(level - depth);
                    if !nested { out += "</li>" }
                }
                level = depth;
                out += &if nested { self.full(r, false)? } else { Link { c: r, base: self.item.base(), anonymous: &self.ctx.settings.anonymous }.render()? };
            }
            out += &close.repeat(level);
        }
        Ok(out + "</section>\n")
    }
    fn with_moderation(&self, body: String) -> Result<String> {
        if body.is_empty() || !may_moderate(self.ctx, self.item) { return Ok(body) }
        Ok(Moderation { action: format!("{}/moderate", self.item.base()), body }.render()?)
    }
}

/// The comments below a story or a survey.
pub async fn show(ctx: &Ctx, item: Item, title: &str, q: &HashMap<String, String>) -> Result<String> {
    let page = Page { ctx, item, title, all: load(ctx, item).await?, v: view(ctx, q).await? };
    let bar = page.bar()?;
    if page.v.mode == "nocomments" { return Ok(bar) }
    let mut top: Vec<&Comment> = page.all.iter().filter(|c| c.parent_id.is_none() && c.score >= page.v.threshold).collect();
    match page.v.order { 1 => top.reverse(), 2 => top.sort_by_key(|c| -c.score), _ => {} }
    let mut body = String::new();
    for c in top { body += &page.thread(c, false)? }
    Ok(bar + &page.with_moderation(body)?)
}

async fn one(ctx: Ctx, item: Item, id: i64, q: HashMap<String, String>) -> Result {
    let subject = subject(&ctx, item).await?;
    let page = Page { ctx: &ctx, item, title: &subject.title, all: load(&ctx, item).await?, v: view(&ctx, &q).await? };
    let Some(c) = page.all.iter().find(|c| c.id == id) else { return web::not_found(&ctx).await };
    let body = page.bar()? + &page.with_moderation(page.thread(c, true)?)?;
    ctx.html(&c.title(), &body).await
}

// ---- writing

struct Subject { title: String, open: bool, by: String, when: String, html: String }

/// Opens the module and finds the thing that is being discussed.
async fn subject(ctx: &Ctx, item: Item) -> Result<Subject> {
    web::enter(ctx, item.module()).await?;
    let found = match item {
        Item::Story(id) => crate::news::find(ctx, id).await?.map(|s| Subject {
            open: s.comments_open && ctx.settings.article_comm, by: s.author_name(&ctx.settings.anonymous), when: s.when(), html: s.whole_text(), title: s.title,
        }),
        Item::Poll(id) => sqlx::query_scalar!("SELECT title FROM polls WHERE id = ?", id).fetch_optional(&ctx.app.db).await?
            .map(|title| Subject { title, open: ctx.settings.poll_comm, by: String::new(), when: String::new(), html: String::new() }),
    };
    match found {
        Some(s) if s.open => Ok(s),
        Some(_) => {
            let page = ctx.page(&t("Comments"), Notice { title: "", text: t("Sorry, Comments are not available for this article."), back: &item.page() }).await?;
            Err((StatusCode::FORBIDDEN, page).into_response().into())
        }
        None => Err(web::not_found(ctx).await?.into()),
    }
}

#[derive(Template)]
#[template(path = "comments/reply.html")]
struct Reply<'a> {
    survey: bool, preview: Option<String>, s: &'a Subject, to: Option<&'a Comment>, action: String, back: String, user: Option<&'a str>, anonymous: &'a str,
    anon_post: bool, title: String, text: &'a str, hidden: bool, format: &'a str, formats: &'static [(&'static str, &'static str)], allowed: &'static str,
}

async fn reply_page(ctx: &Ctx, item: Item, s: &Subject, to: Option<&Comment>, form: &Fields, preview: bool) -> Result {
    let survey = matches!(item, Item::Poll(_));
    let format = if form.get("posttype").is_empty() { "plaintext" } else { form.get("posttype") };
    let title = if preview { cut(form.get("subject"), 85) } else {
        let about = to.map_or(&s.title, |c| &c.subject);
        cut(&if about.starts_with("Re: ") { about.clone() } else { format!("Re: {about}") }, 85)
    };
    let page = Reply {
        survey, preview: preview.then(|| clean_html(&text::prepare(&ctx.settings, form.get("comment"), format))), s, to,
        action: format!("{}/reply", item.base()), back: item.page(), user: ctx.user.as_ref().map(|u| u.username.as_str()), anonymous: &ctx.settings.anonymous,
        anon_post: ctx.settings.anon_post, title, text: form.get("comment"), hidden: form.has("xanonpost"), format, formats: FORMATS, allowed: ALLOWED,
    };
    ctx.page(&t(if survey { "Survey Comment Post" } else { "Comment Post" }), page).await
}

/// The comment being answered, if any. It has to belong to the same item.
async fn target(ctx: &Ctx, item: Item, id: i64) -> Result<Option<Comment>> {
    if id == 0 { return Ok(None) }
    match load(ctx, item).await?.into_iter().find(|c| c.id == id) {
        Some(c) => Ok(Some(c)),
        None => Err(web::not_found(ctx).await?.into()),
    }
}

#[derive(Template)]
#[template(path = "comments/not_allowed.html")]
pub struct NotAllowed { pub back: String }
async fn check_writer(ctx: &Ctx, item: Item) -> Result<()> {
    if may_post(ctx) { return Ok(()) }
    let page = ctx.page(&t("Comment Post"), NotAllowed { back: item.page() }).await?;
    Err((StatusCode::FORBIDDEN, page).into_response().into())
}

async fn write(ctx: Ctx, item: Item, q: Vec<(String, String)>) -> Result {
    let s = subject(&ctx, item).await?;
    check_writer(&ctx, item).await?;
    let form = Fields::from(q);
    let to = target(&ctx, item, form.int("to")).await?;
    reply_page(&ctx, item, &s, to.as_ref(), &form, false).await
}

/// Tells a member with bad karma that the comment has to be approved.
pub async fn pending(ctx: &Ctx, back: &str) -> Result {
    let text = t("Your comments has been submitted, but since you have been marked by the administrator of this site as an user with Bad Karma, your comment is subject to prior approval by our staff. Please don't submit your comment twice or your Karma may fall to the next level. Our staff reserves the right to approve or delete your comment at their sole discretion.");
    ctx.page(&t("Comments"), Notice { title: &t("Comment Submitted - Approval Pending"), text, back }).await
}

async fn send(ctx: Ctx, item: Item, form: Fields) -> Result {
    let s = subject(&ctx, item).await?;
    check_writer(&ctx, item).await?;
    let to = target(&ctx, item, form.int("to")).await?;
    if form.get("op") != "ok" { return reply_page(&ctx, item, &s, to.as_ref(), &form, true).await }

    let (title, body) = (cut(&text::censor(&ctx.settings, form.get("subject")), 85), text::prepare(&ctx.settings, form.get("comment"), form.get("posttype")));
    if title.is_empty() || body.is_empty() {
        let error = t("ERROR: The title or the main text of your comment are empty. Please go back and correct the problem, then try again.");
        return ctx.page(&t("Error"), Notice { title: &t("Error saving your comment..."), text: error, back: &format!("{}/reply?to={}", item.base(), form.int("to")) }).await;
    }
    let done = || Ok(Redirect::to(&item.page()).into_response());
    let karma = ctx.user.as_ref().map_or(0, |u| u.karma);
    // Neither programs nor members with devil karma are told that nothing was published.
    if form.has_trap() || karma == 3 { return done() }
    if let Some(page) = web::too_many_posts(&ctx, &item.page()).await? { return Ok(page) }

    let writer = ctx.user.as_ref().filter(|_| !(form.has("xanonpost") && ctx.settings.anon_post));
    let (user_id, name) = (writer.map(|u| u.id), writer.map_or("", |u| u.username.as_str()));
    let (approved, score, (story, poll), parent, now) = (karma < 2, writer.is_some() as i64, item.keys(), to.map(|c| c.id), now());
    let id = sqlx::query!(
        "INSERT INTO comments (story_id, poll_id, parent_id, user_id, name, ip, subject, body, score, approved, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        story, poll, parent, user_id, name, ctx.ip, title, body, score, approved, now
    ).execute(&ctx.app.db).await?.last_insert_rowid();
    if !approved { return pending(&ctx, &item.page()).await }
    if writer.is_some() { members::award(&ctx, item.activity()).await? }
    Ok(Redirect::to(&format!("{}#c{id}", item.page())).into_response())
}

// ---- moderating

async fn moderate(ctx: Ctx, item: Item, form: Fields) -> Result {
    subject(&ctx, item).await?;
    let done = Redirect::to(&item.page()).into_response();
    let (Some(user), true) = (&ctx.user, may_moderate(&ctx, item)) else { return Ok(done) };
    let (admin, (story, poll)) = (ctx.manages(item.module()), item.keys());
    let mut tx = db::write(&ctx.app.db).await?;
    for (name, value) in form.iter() {
        let (Some(Ok(id)), Ok(reason @ 1..=10)) = (name.strip_prefix("dkn").map(str::parse::<i64>), value.parse::<i64>()) else { continue };
        // Everybody judges a comment once, and nobody but an administrator their own.
        let first = sqlx::query!(
            "INSERT INTO comment_moderations (comment_id, user_id)
             SELECT id, ?1 FROM comments WHERE id = ?2 AND story_id IS ?3 AND poll_id IS ?4 AND approved AND (?5 OR user_id IS NOT ?1) ON CONFLICT DO NOTHING",
            user.id, id, story, poll, admin
        ).execute(&mut *tx).await?.rows_affected() > 0;
        if !first { continue }
        let change = if (5..=8).contains(&reason) || reason == 10 { 1 } else { -1 };
        let label = (reason < 9).then_some(reason); // Overrated and Underrated only change the score
        sqlx::query!("UPDATE comments SET score = MAX(-1, MIN(5, score + ?)), reason = COALESCE(?, reason) WHERE id = ?", change, label, id).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(done)
}

/// The last comments of a member: address and title.
pub async fn by_member(ctx: &Ctx, id: i64) -> Result<Vec<(String, String)>> {
    let rows = sqlx::query!(
        "SELECT c.id, c.story_id, c.poll_id, c.subject FROM comments c LEFT JOIN stories s ON s.id = c.story_id
         WHERE c.user_id = ? AND c.approved AND (c.story_id IS NULL OR s.live) ORDER BY c.id DESC LIMIT 10", id
    ).fetch_all(&ctx.app.db).await?;
    Ok(rows.into_iter().map(|r| (format!("{}/comments/{}", Item::from_keys(r.story_id, r.poll_id).base(), r.id), r.subject)).collect())
}
