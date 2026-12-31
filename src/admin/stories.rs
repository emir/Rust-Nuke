//! Stories: adding, programming for later, editing, deleting.
use super::{go, need};
use crate::{
    ctx::{AdminCtx, Ctx, Fields}, db::{self, Tx, now}, error::Result, i18n::{filters, t}, members::{Activity, award_to, clean_html, cut},
    news::{MODULE, Story, stories, topics}, text, web,
};
use askama::Template;
use axum::{Router, extract::{Path, Query}, http::StatusCode, response::IntoResponse, routing::get};
use chrono::{Datelike, NaiveDate, Timelike};
use std::collections::HashMap;

pub fn router() -> Router {
    Router::new()
        .route("/news", get(add_form).post(add))
        .route("/news/go", get(jump))
        .route("/news/{id}", get(edit).post(save))
        .route("/news/{id}/delete", get(ask_delete).post(delete))
}

// ---- the lists on the first page of the administration

pub struct Overview { pub programmed: Vec<Story>, pub last: Vec<Story>, pub waiting: i64 }
impl Story { pub fn moment(&self) -> String { text::short_date(self.published_at, "%Y-%m-%d@%H:%M:%S") } }

pub async fn overview(ctx: &Ctx) -> Result<Overview> {
    let db = &ctx.app.db;
    Ok(Overview {
        programmed: stories!("WHERE NOT live ORDER BY published_at, s.id").fetch_all(db).await?,
        last: stories!("WHERE live ORDER BY published_at DESC, s.id DESC LIMIT 20").fetch_all(db).await?,
        waiting: sqlx::query_scalar!(r#"SELECT COUNT(*) AS "n!: i64" FROM submissions"#).fetch_one(db).await?,
    })
}

async fn jump(AdminCtx(_, _): AdminCtx, Query(q): Query<HashMap<String, String>>) -> Result {
    let id: i64 = q.get("sid").and_then(|s| s.trim().parse().ok()).unwrap_or(0);
    go(&format!("/admin/news/{id}{}", if q.get("op").is_some_and(|o| o == "delete") { "/delete" } else { "" }))
}

// ---- the form, shared with submissions and surveys

pub struct Draft {
    pub title: String, pub topic: i64, pub associated: Vec<i64>, pub category: Option<i64>, pub on_home: bool, pub comments: bool,
    pub intro: String, pub body: String, pub notes: String, pub program: bool,
    pub year: i64, pub month: i64, pub day: i64, pub hour: i64, pub minute: i64,
    pub poll: PollDraft,
}
#[derive(Default)]
pub struct PollDraft { pub title: String, pub options: Vec<(i64, String)> }
impl PollDraft {
    pub fn read(form: &Fields) -> Self {
        let options = (1..=12).map(|n| (n, cut(form.get(&format!("option{n}")), 50))).collect();
        Self { title: cut(form.get("pollTitle"), 100), options }
    }
    pub fn problem(&self) -> Option<String> {
        let used = self.options.iter().filter(|o| !o.1.is_empty()).count();
        (self.title.is_empty() || used < 2).then(|| t("A poll needs a title and at least two options."))
    }
    pub async fn create(&self, tx: &mut Tx, story: Option<i64>) -> Result<i64> {
        let now = now();
        let id = sqlx::query!("INSERT INTO polls (title, story_id, created_at) VALUES (?, ?, ?)", self.title, story, now).execute(&mut **tx).await?.last_insert_rowid();
        self.save_options(tx, id).await?;
        Ok(id)
    }
    /// An option without text is removed, with its votes.
    pub async fn save_options(&self, tx: &mut Tx, id: i64) -> Result<()> {
        for (n, text) in &self.options {
            if text.is_empty() { sqlx::query!("DELETE FROM poll_options WHERE poll_id = ? AND number = ?", id, n).execute(&mut **tx).await?; }
            else {
                sqlx::query!("INSERT INTO poll_options (poll_id, number, text) VALUES (?, ?, ?) ON CONFLICT (poll_id, number) DO UPDATE SET text = excluded.text", id, n, text)
                    .execute(&mut **tx).await?;
            }
        }
        Ok(())
    }
}

impl Draft {
    pub fn empty() -> Self {
        let mut d = Self {
            title: String::new(), topic: 0, associated: vec![], category: None, on_home: true, comments: true, intro: String::new(), body: String::new(),
            notes: String::new(), program: false, year: 0, month: 0, day: 0, hour: 0, minute: 0, poll: PollDraft::read(&Fields::from(vec![])),
        };
        d.set_time(now());
        d
    }
    fn set_time(&mut self, time: i64) {
        let d = chrono::DateTime::from_timestamp(time, 0).unwrap_or_default();
        (self.year, self.month, self.day, self.hour, self.minute) = (d.year() as i64, d.month() as i64, d.day() as i64, d.hour() as i64, d.minute() as i64 / 5 * 5);
    }
    pub fn read(form: &Fields) -> Self {
        let long = |name| cut(form.get(name), 65_000).replace("\r\n", "\n");
        Self {
            title: cut(form.get("subject"), 80), topic: form.int("topic"), associated: form.all("assotop").filter_map(|a| a.parse().ok()).collect(),
            category: Some(form.int("catid")).filter(|c| *c != 0), on_home: form.yes("ihome"), comments: form.yes("acomm"),
            intro: long("hometext"), body: long("bodytext"), notes: long("notes"), program: form.yes("automated"),
            year: form.int("year"), month: form.int("month"), day: form.int("day"), hour: form.int("hour"), minute: form.int("min"), poll: PollDraft::read(form),
        }
    }
    fn time(&self) -> Option<i64> {
        let [month, day, hour, minute] = [self.month, self.day, self.hour, self.minute].map(|n| u32::try_from(n).unwrap_or(99));
        Some(NaiveDate::from_ymd_opt(i32::try_from(self.year).ok()?, month, day)?.and_hms_opt(hour, minute, 0)?.and_utc().timestamp())
    }
    /// What keeps the story from being published.
    pub async fn problem(&self, ctx: &Ctx) -> Result<Option<String>> {
        if self.title.is_empty() || self.intro.is_empty() { return Ok(Some(t("The title and the story text can't be empty."))) }
        let r = sqlx::query!(
            r#"SELECT EXISTS (SELECT 1 FROM topics WHERE id = ?1) AS "topic!: bool", ?2 IS NULL OR EXISTS (SELECT 1 FROM categories WHERE id = ?2) AS "category!: bool""#,
            self.topic, self.category
        ).fetch_one(&ctx.app.db).await?;
        if !r.topic { return Ok(Some(t("Please select a topic."))) }
        if !r.category { return Ok(Some(t("This category doesn't exist."))) }
        if self.program && self.time().is_none() { return Ok(Some(t("This date doesn't exist."))) }
        if self.wants_poll() && self.program { return Ok(Some(t("Programmed articles can't have an attached poll."))) }
        Ok(if self.wants_poll() { self.poll.problem() } else { None })
    }
    fn wants_poll(&self) -> bool { !self.poll.title.is_empty() || self.poll.options.iter().any(|o| !o.1.is_empty()) }

    /// Stores a checked story, now or for later. `author` is empty for guests.
    pub async fn publish(&self, ctx: &Ctx, tx: &mut Tx, author_id: Option<i64>, author: &str) -> Result<i64> {
        let user = ctx.user.as_ref().expect("administrators are signed in");
        let now = now();
        let time = self.time().filter(|_| self.program).unwrap_or(now);
        let live = time <= now;
        let id = sqlx::query!(
            "INSERT INTO stories (topic_id, category_id, admin_id, admin, author_id, author, title, intro, body, notes, on_home, comments_open, live, published_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            self.topic, self.category, user.id, user.username, author_id, author, self.title, self.intro, self.body, self.notes, self.on_home, self.comments, live, time
        ).execute(&mut **tx).await?.last_insert_rowid();
        self.associate(tx, id).await?;
        if self.wants_poll() { self.poll.create(tx, Some(id)).await?; }
        Ok(id)
    }
    async fn associate(&self, tx: &mut Tx, id: i64) -> Result<()> {
        sqlx::query!("DELETE FROM story_topics WHERE story_id = ?", id).execute(&mut **tx).await?;
        for topic in &self.associated {
            sqlx::query!("INSERT INTO story_topics (story_id, topic_id) SELECT ?, id FROM topics WHERE id = ? ON CONFLICT DO NOTHING", id, topic).execute(&mut **tx).await?;
        }
        Ok(())
    }
}

pub struct Sender { pub name: String, pub email: String }

#[derive(Template)]
#[template(path = "admin/story_form.html")]
struct Form {
    title: &'static str, heading: &'static str, d: Draft, error: Option<String>, preview: Option<(String, String)>, topics: Vec<(i64, String)>, categories: Vec<(i64, String)>,
    now: String, sender: Option<Sender>, submission: bool, editing: Option<i64>, program: bool, poll: bool, notes: bool,
}
#[derive(PartialEq, Clone, Copy)]
pub enum Purpose { Add, Submission, Edit(i64), EditProgrammed(i64) }

pub async fn form(ctx: &Ctx, purpose: Purpose, d: Draft, sender: Option<Sender>, error: Option<String>, preview: bool) -> Result {
    let preview = if preview {
        let image = sqlx::query_scalar!("SELECT image FROM topics WHERE id = ?", d.topic).fetch_optional(&ctx.app.db).await?;
        let mut html = clean_html(&d.intro);
        if !d.body.is_empty() { html = html + "<br><br>" + &clean_html(&d.body) }
        if !d.notes.is_empty() { html = format!("{html}<br><br><b>{}</b> <i>{}</i>", t("Note:"), clean_html(&d.notes)) }
        Some((topics::image_url(d.topic, image.as_deref().unwrap_or("AllTopics.gif")), html))
    } else { None };
    let (editing, programmed) = match purpose { Purpose::Edit(id) => (Some(id), false), Purpose::EditProgrammed(id) => (Some(id), true), _ => (None, false) };
    let submission = purpose == Purpose::Submission;
    let page = Form {
        title: if submission { "Stories Submissions Administration" } else { "Articles/Stories Administration" },
        heading: match purpose { Purpose::Add if preview.is_some() => "Preview Story", Purpose::Add => "Add New Article", Purpose::Submission => "", Purpose::Edit(_) => "Edit Article", _ => "Edit Automated Story" },
        d, error, preview, topics: topics::names(ctx).await?, categories: super::categories::names(ctx).await?, now: text::long_date(now()), sender, submission, editing,
        program: programmed || editing.is_none(), poll: editing.is_none(), notes: submission || editing.is_some(),
    };
    ctx.page(&t("Articles/Stories Administration"), page).await
}

async fn add_form(AdminCtx(ctx, _): AdminCtx) -> Result {
    need(&ctx, MODULE).await?;
    form(&ctx, Purpose::Add, Draft::empty(), None, None, false).await
}
async fn add(AdminCtx(ctx, _): AdminCtx, fields: Fields) -> Result {
    need(&ctx, MODULE).await?;
    let d = Draft::read(&fields);
    if fields.get("op") != "post" { return form(&ctx, Purpose::Add, d, None, None, true).await }
    if let Some(error) = d.problem(&ctx).await? { return form(&ctx, Purpose::Add, d, None, Some(error), true).await }
    let user = ctx.user.as_ref().expect("administrators are signed in");
    let mut tx = db::write(&ctx.app.db).await?;
    d.publish(&ctx, &mut tx, Some(user.id), &user.username).await?;
    tx.commit().await?;
    go("/admin")
}

/// Points for a member whose story was published.
pub async fn reward(ctx: &Ctx, author: Option<i64>) -> Result<()> {
    match author { Some(id) => award_to(&ctx.app, id, Activity::Story).await, None => Ok(()) }
}

/// Any story, live or not. News administrators only touch what they published; Super Users everything.
async fn own(ctx: &Ctx, id: i64) -> Result<Story> {
    need(ctx, MODULE).await?;
    let Some(s) = stories!("WHERE s.id = ?", id).fetch_optional(&ctx.app.db).await? else { return Err(web::not_found(ctx).await?.into()) };
    if ctx.admin.as_ref().is_some_and(|a| a.is_super) || s.admin_id == ctx.user.as_ref().map(|u| u.id) { return Ok(s) }
    let page = ctx.page(&t("Articles/Stories Administration"), NotYours).await?;
    Err((StatusCode::FORBIDDEN, page).into_response().into())
}
#[derive(Template)]
#[template(path = "admin/story_denied.html")]
struct NotYours;

fn purpose(s: &Story) -> Purpose { if s.live { Purpose::Edit(s.id) } else { Purpose::EditProgrammed(s.id) } }

async fn edit(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    let s = own(&ctx, id).await?;
    let purpose = purpose(&s);
    let mut d = Draft {
        title: s.title, topic: s.topic_id, category: s.category_id, on_home: s.on_home, comments: s.comments_open, intro: s.intro, body: s.body, notes: s.notes, program: !s.live,
        associated: sqlx::query_scalar!("SELECT topic_id FROM story_topics WHERE story_id = ?", id).fetch_all(&ctx.app.db).await?, ..Draft::empty()
    };
    if !s.live { d.set_time(s.published_at) }
    form(&ctx, purpose, d, None, None, true).await
}
async fn save(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>, fields: Fields) -> Result {
    let s = own(&ctx, id).await?;
    let mut d = Draft::read(&fields);
    (d.program, d.poll) = (!s.live, PollDraft::default());
    if let Some(error) = d.problem(&ctx).await? { return form(&ctx, purpose(&s), d, None, Some(error), true).await }
    let time = if s.live { s.published_at } else { d.time().unwrap_or(s.published_at) };
    let mut tx = db::write(&ctx.app.db).await?;
    sqlx::query!(
        "UPDATE stories SET topic_id = ?, category_id = ?, title = ?, intro = ?, body = ?, notes = ?, on_home = ?, comments_open = ?, published_at = ? WHERE id = ?",
        d.topic, d.category, d.title, d.intro, d.body, d.notes, d.on_home, d.comments, time, id
    ).execute(&mut *tx).await?;
    d.associate(&mut tx, id).await?;
    tx.commit().await?;
    go(&if s.live { format!("/news/{id}") } else { "/admin".into() })
}

#[derive(Template)]
#[template(path = "admin/story_delete.html")]
struct AskDelete { s: Story }
async fn ask_delete(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    ctx.page(&t("Articles/Stories Administration"), AskDelete { s: own(&ctx, id).await? }).await
}
async fn delete(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    own(&ctx, id).await?;
    sqlx::query!("DELETE FROM stories WHERE id = ?", id).execute(&ctx.app.db).await?;
    go("/admin")
}
