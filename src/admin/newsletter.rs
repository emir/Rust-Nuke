//! Newsletter to subscribed members, or a mail to everybody.
use crate::{ctx::{Ctx, Fields, SuperCtx}, error::Result, i18n::{filters, t}, members::cut};
use askama::Template;
use axum::{Router, routing::{get, post}};

const LINE: &str = "=========================================================";

pub fn router() -> Router {
    Router::new().route("/newsletter", get(write).post(check)).route("/newsletter/send", post(send))
}

async fn receivers(ctx: &Ctx, all: bool) -> Result<Vec<String>> {
    Ok(sqlx::query_scalar!("SELECT email FROM users WHERE newsletter OR ? ORDER BY id", all).fetch_all(&ctx.app.db).await?)
}

#[derive(Template)]
#[template(path = "admin/newsletter/write.html")]
struct Write<'a> { site: &'a str, subscribed: usize, all: usize }
async fn write(SuperCtx(ctx): SuperCtx) -> Result {
    let (subscribed, all) = (receivers(&ctx, false).await?.len(), receivers(&ctx, true).await?.len());
    ctx.page(&t("Newsletter"), Write { site: &ctx.settings.site_name, subscribed, all }).await
}

#[derive(Template)]
#[template(path = "admin/newsletter/check.html")]
struct Check<'a> { site: &'a str, all: bool, count: usize, subject: &'a str, content: &'a str, empty: bool }
struct Input { all: bool, subject: String, content: String }
fn read(form: &Fields) -> Input {
    Input { all: form.get("type") == "massmail", subject: cut(&form.get("subject").replace(['\r', '\n'], " "), 200), content: form.get("content").replace("\r\n", "\n") }
}
/// The text once more, before it goes out.
async fn review(ctx: &Ctx, i: &Input, empty: bool) -> Result {
    let count = receivers(ctx, i.all).await?.len();
    ctx.page(&t("Newsletter"), Check { site: &ctx.settings.site_name, all: i.all, count, subject: &i.subject, content: &i.content, empty }).await
}
async fn check(SuperCtx(ctx): SuperCtx, form: Fields) -> Result { review(&ctx, &read(&form), false).await }

#[derive(Template)]
#[template(path = "admin/newsletter/sent.html")]
struct Sent { all: bool, head: &'static str }
async fn send(SuperCtx(ctx): SuperCtx, form: Fields) -> Result {
    let i = read(&form);
    if i.subject.is_empty() || i.content.is_empty() { return review(&ctx, &i, true).await }
    let s = &ctx.settings;
    let site = &s.site_name;
    let (subject, text) = if i.all {
        let end = t("You're receiving this email because you're a registered user of {site}. We hope that this email didn't disturb you and in some manner contributes to improve our services.").replace("{site}", site);
        (format!("[{site}]: {}", i.subject), format!("{}: {site}\n\n\n{}\n\n\n- {site} {}\n\n\n{LINE}\n{end}", t("From"), i.content, t("Staff")))
    } else {
        let end = t("You're receiving this Newsletter because you selected to receive it from your user page at {site}.\nYou can unsubscribe from this service at the following address:\n\n{url}\n\nSelect \"No\" from the option to Receive Newsletter by Email and save your changes. If you need more assistance please contact the {site} administrator.")
            .replace("{url}", &format!("{}/your-account/edit", s.site_url.trim_end_matches('/'))).replace("{site}", site);
        (format!("[{site} {}]: {}", t("Newsletter"), i.subject), format!("{site} {}\n\n\n{}\n\n- {site} {}\n\n\n{LINE}\n{end}", t("Newsletter"), i.content, t("Staff")))
    };
    ctx.app.mail_all(receivers(&ctx, i.all).await?.into_iter().map(|to| (to, text.clone())).collect(), subject);
    ctx.page(&t("Newsletter"), Sent { all: i.all, head: if i.all { "Massive Email" } else { "Newsletter" } }).await
}
