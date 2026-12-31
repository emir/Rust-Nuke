//! Writing to the site: Feedback. Telling others about it: Recommend Us.
use crate::{ctx::{Ctx, Fields}, error::Result, i18n::{filters, t}, members::{self, Activity, Member, cut, valid_email}, web};
use askama::Template;
use axum::{Router, routing::get};

const FEEDBACK: &str = "Feedback";
const RECOMMEND: &str = "Recommend_Us";
const BUSY: &str = "Too many attempts. Please try again later.";

pub fn router() -> Router {
    Router::new()
        .route("/feedback", get(async |ctx: Ctx| { web::enter(&ctx, FEEDBACK).await?; ctx.html(&t("Feedback"), &home(&ctx).await?).await }).post(send))
        .route("/recommend-us", get(async |ctx: Ctx| { web::enter(&ctx, RECOMMEND).await?; ctx.html(&t("Recommend Us"), &recommend(&ctx).await?).await }).post(send_reference))
}

/// Name and address of the member, for the form.
async fn me(ctx: &Ctx) -> Result<(String, String)> {
    let Some(u) = &ctx.user else { return Ok(Default::default()) };
    Ok(Member::load(&ctx.app.db, u.id).await?.map(|m| (if m.name.is_empty() { m.username } else { m.name }, m.email)).unwrap_or_default())
}
/// One line, as it goes into a mail.
fn line(form: &Fields, name: &str) -> String { cut(form.get(name), 60).replace(['\r', '\n'], " ") }

#[derive(Template)]
#[template(path = "feedback/form.html")]
struct Form<'a> { site: &'a str, errors: Vec<&'static str>, name: String, email: String, message: String }
#[derive(Template)]
#[template(path = "feedback/sent.html")]
struct Sent;

pub async fn home(ctx: &Ctx) -> Result<String> {
    let (name, email) = me(ctx).await?;
    Ok(Form { site: &ctx.settings.site_name, errors: vec![], name, email, message: String::new() }.render()?)
}
async fn send(ctx: Ctx, form: Fields) -> Result {
    web::enter(&ctx, FEEDBACK).await?;
    let (name, email, message) = (line(&form, "sender_name"), cut(form.get("sender_email"), 255), cut(form.get("message"), 10_000));
    let mut errors = vec![];
    if name.is_empty() { errors.push("ERROR: Please enter your name!") }
    if email.is_empty() { errors.push("ERROR: Please enter your e-mail address!") } else if !valid_email(&email) { errors.push("ERROR: Invalid Email") }
    if message.is_empty() { errors.push("ERROR: Please enter a message!") }
    if errors.is_empty() && !form.has_trap() {
        if ctx.app.mail_limiter.blocked(&ctx.ip) { errors.push(BUSY) } else {
            ctx.app.mail_limiter.hit(&ctx.ip);
            let site = &ctx.settings.site_name;
            let text = format!("{site}\n\n{}: {name}\n{}: {email}\n{}: {message}\n", t("Sender Name"), t("Sender Email"), t("Message"));
            ctx.app.mail(&ctx.settings.admin_email, format!("{site} {}", t("Feedback")), text);
        }
    }
    if !errors.is_empty() { return ctx.page(&t("Feedback"), Form { site: &ctx.settings.site_name, errors, name, email, message }).await }
    ctx.page(&t("Feedback"), Sent).await
}

#[derive(Template)]
#[template(path = "recommend/form.html")]
struct Recommend { name: String, email: String }
#[derive(Template)]
#[template(path = "recommend/error.html")]
struct Problem<'a> { site: &'a str, text: &'static str }
#[derive(Template)]
#[template(path = "recommend/sent.html")]
struct Recommended { friend: String }

pub async fn recommend(ctx: &Ctx) -> Result<String> {
    let (name, email) = me(ctx).await?;
    Ok(Recommend { name, email }.render()?)
}
async fn send_reference(ctx: Ctx, form: Fields) -> Result {
    web::enter(&ctx, RECOMMEND).await?;
    let (name, email, friend, to) = (line(&form, "yname"), form.get("ymail"), line(&form, "fname"), form.get("fmail"));
    let limiter = &ctx.app.mail_limiter;
    let problem = if [&name, email, &friend, to].iter().any(|f| f.is_empty()) { Some("One or more required fields are empty.") }
        else if !valid_email(email) || !valid_email(to) { Some("Invalid Email") } else if limiter.blocked(&ctx.ip) { Some(BUSY) } else { None };
    if let Some(text) = problem { return ctx.page(&t("Recommend Us"), Problem { site: &ctx.settings.site_name, text }).await }
    if !form.has_trap() {
        limiter.hit(&ctx.ip);
        let s = &ctx.settings;
        let text = format!(
            "{} {friend}:\n\n{} {name} {} {} {}\n\n\n{} {}\n{}\n{} {}\n", t("Hello"), t("Your Friend"), t("considered our site"), s.site_name, t("interesting and wanted to send it to you."),
            t("Site Name:"), s.site_name, s.slogan, t("Site URL:"), s.site_url
        );
        ctx.app.mail(to, format!("{} {}", t("Interesting Site:"), s.site_name), text);
        members::award(&ctx, Activity::Recommend).await?;
    }
    ctx.page(&t("Recommend Us"), Recommended { friend }).await
}
