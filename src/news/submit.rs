//! Submit News: visitors send stories, administrators publish them.
use super::topics;
use crate::{
    ctx::{Ctx, Fields}, db::now, error::Result, i18n::{filters, t}, members::{clean_html, cut}, text::{self, ALLOWED, FORMATS}, web::{self, Notice},
};
use askama::Template;

const MODULE: &str = "Submit_News";

#[derive(Template)]
#[template(path = "news/submit.html")]
struct Form<'a> {
    user: Option<&'a str>, anonymous: &'a str, preview: Option<Preview>, topics: Vec<(i64, String)>, title: &'a str, topic: i64, intro: &'a str, body: &'a str,
    format: &'a str, formats: &'static [(&'static str, &'static str)], allowed: &'static str,
}
struct Preview { image: Option<String>, intro: String, body: String }

async fn render(ctx: &Ctx, form: &Fields, preview: bool) -> Result<String> {
    let topic = form.int("topic");
    let format = if form.get("posttype").is_empty() { "plaintext" } else { form.get("posttype") };
    let html = |name| clean_html(&text::prepare(&ctx.settings, form.get(name), format));
    let preview = if preview {
        let image = sqlx::query_scalar!("SELECT image FROM topics WHERE id = ?", topic).fetch_optional(&ctx.app.db).await?;
        Some(Preview { image: image.map(|i| topics::image_url(topic, &i)), intro: html("story"), body: html("storyext") })
    } else { None };
    Ok(Form {
        user: ctx.user.as_ref().map(|u| u.username.as_str()), anonymous: &ctx.settings.anonymous, preview, topics: topics::names(ctx).await?,
        title: form.get("subject"), topic, intro: form.get("story"), body: form.get("storyext"), format, formats: FORMATS, allowed: ALLOWED,
    }.render()?)
}

pub async fn form(ctx: &Ctx) -> Result<String> { render(ctx, &Fields::from(vec![]), false).await }

pub async fn page(ctx: Ctx) -> Result {
    web::enter(&ctx, MODULE).await?;
    ctx.html(&t("Submit News"), &form(&ctx).await?).await
}

#[derive(Template)]
#[template(path = "news/submitted.html")]
struct Submitted { waiting: i64 }

pub async fn send(ctx: Ctx, form: Fields) -> Result {
    web::enter(&ctx, MODULE).await?;
    if form.get("op") != "ok" { return ctx.html(&t("News Submission Preview"), &render(&ctx, &form, true).await?).await }
    let site = &ctx.settings;
    let title = cut(&text::censor(site, form.get("subject")), 80);
    let read = |name| text::prepare(site, form.get(name), form.get("posttype"));
    let (intro, body, topic) = (read("story"), read("storyext"), form.int("topic"));
    if title.is_empty() || intro.is_empty() {
        return ctx.page(&t("Submit News"), Notice { title: &t("Submit News"), text: t("You must complete all compulsory fields"), back: "/submit-news" }).await;
    }
    if !form.has_trap() {
        if let Some(page) = web::too_many_posts(&ctx, "/submit-news").await? { return Ok(page) }
        let (user, name, now) = (ctx.user.as_ref().map(|u| u.id), ctx.user.as_ref().map_or("", |u| u.username.as_str()), now());
        sqlx::query!(
            "INSERT INTO submissions (user_id, name, topic_id, title, intro, body, created_at) VALUES (?, ?, (SELECT id FROM topics WHERE id = ?), ?, ?, ?, ?)",
            user, name, topic, title, intro, body, now
        ).execute(&ctx.app.db).await?;
        if site.notify {
            let name = if name.is_empty() { &site.anonymous } else { name };
            let text = format!("{}\n\n\n{}\n{title}\n\n\n{intro}\n\n{body}\n\n{name}", site.notify_message, "=".repeat(56));
            ctx.app.mail(&site.notify_email, site.notify_subject.clone(), text);
        }
    }
    let waiting = sqlx::query_scalar!(r#"SELECT COUNT(*) AS "n!: i64" FROM submissions"#).fetch_one(&ctx.app.db).await?;
    ctx.page(&t("Submit News"), Submitted { waiting }).await
}
