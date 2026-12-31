//! Your Account: signing in, the personal page, public profiles.
mod profile;
mod register;
pub use profile::image_type;

use crate::{
    blocks::{Feed, read_public_feed}, ctx::{Ctx, Fields}, db::now, error::{AppError, Result}, i18n::{filters, t},
    members::{self, Activity, KARMA, Member}, web::{self, Notice},
};
use askama::Template;
use axum::{Router, extract::{DefaultBodyLimit, Path, Query}, http::StatusCode, response::{IntoResponse, Redirect, Response}, routing::{get, post}};
use std::collections::HashMap;

pub fn router() -> Router {
    Router::new()
        .route("/your-account", get(home))
        .route("/your-account/user/{name}", get(userinfo))
        .route("/your-account/broadcast", post(broadcast))
        .route("/your-account/new", get(register::form).post(register::confirm))
        .route("/your-account/finish", post(register::finish))
        .route("/your-account/activate/{token}", get(register::activate))
        .route("/your-account/lost-password", get(register::lost_form).post(register::lost))
        .route("/your-account/edit", get(profile::edit).post(profile::save))
        .route("/your-account/edit/home", get(profile::edit_home).post(profile::save_home))
        .route("/your-account/edit/comments", get(profile::edit_comments).post(profile::save_comments))
        .route("/your-account/theme", get(profile::theme))
        .route("/your-account/avatars", get(profile::gallery).post(profile::choose_avatar))
        .route("/your-account/avatar", post(profile::upload_avatar).layer(DefaultBodyLimit::max(profile::AVATAR_BYTES + 4096)))
        .route("/avatar/{id}", get(profile::avatar))
}

pub const MODULE: &str = "Your_Account";

/// A signed-in member with their whole profile. Others get the sign-in form.
async fn member(ctx: &Ctx) -> Result<Member> {
    web::enter(ctx, MODULE).await?;
    if let Some(user) = &ctx.user && let Some(m) = Member::load(&ctx.app.db, user.id).await? { return Ok(m) }
    let page = login_page(ctx, &t("User Registration/Login")).await?;
    Err(AppError::from((StatusCode::UNAUTHORIZED, page).into_response()))
}

#[derive(Template)]
#[template(path = "account/login.html")]
struct Login<'a> { title: &'a str }
pub async fn login_page(ctx: &Ctx, title: &str) -> Result { ctx.page(&t("Your Account"), Login { title }).await }

fn go(to: &str) -> Result { Ok(Redirect::to(to).into_response()) }

/// A page with a title and a short text; the text may contain our own markup.
async fn notice(ctx: &Ctx, title: &str, text: String, back: &str) -> Result { ctx.page(title, Notice { title, text, back }).await }

/// The profile itself, on the personal page and on the public one.
#[derive(Template)]
#[template(path = "account/info.html")]
struct Info<'a> { m: &'a Member, site: &'a str, mine: bool, online: bool, admin: bool, ban: bool, karma: &'static [(&'static str, &'static str)] }

async fn info(ctx: &Ctx, m: &Member, mine: bool) -> Result<String> {
    let since = now() - 3600;
    let online = mine || !m.hide_online && sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM online WHERE user_id = ? AND last_seen > ?) AS "e!: bool""#, m.id, since
    ).fetch_one(&ctx.app.db).await?;
    let admin = !mine && ctx.admin.as_ref().is_some_and(|a| a.manages(MODULE));
    Ok(Info { m, site: &ctx.settings.site_name, mine, online, admin, ban: ctx.admin.as_ref().is_some_and(|a| a.is_super), karma: &KARMA }.render()?)
}

/// The last ten comments and stories.
#[derive(Template)]
#[template(path = "account/written.html")]
struct Written<'a> { username: &'a str, comments: Vec<(String, String)>, stories: Vec<(String, String)> }
async fn written(ctx: &Ctx, m: &Member) -> Result<String> {
    let (comments, stories) = (crate::comments::by_member(ctx, m.id).await?, crate::news::by_member(ctx, m.id).await?);
    Ok(Written { username: &m.username, comments, stories }.render()?)
}

#[derive(Template)]
#[template(path = "account/home.html")]
struct Home<'a> {
    m: &'a Member, site: &'a str, info: String, lists: String, headlines: bool, broadcast: bool, sites: Vec<(i64, String)>,
    chosen: i64, url: &'a str, feed: Option<Feed>, asked: bool,
}

async fn home(ctx: Ctx, Query(q): Query<HashMap<String, String>>) -> Result {
    web::enter(&ctx, MODULE).await?;
    if ctx.user.is_none() { return login_page(&ctx, &t("User Registration/Login")).await }
    let m = member(&ctx).await?;
    let list = sqlx::query!("SELECT id, name, url FROM headlines ORDER BY name COLLATE NOCASE").fetch_all(&ctx.app.db).await?;
    let get = |name: &str| q.get(name).map_or("", |v| v.trim());
    let chosen = get("hid").parse().unwrap_or(0);
    let typed = Some(get("url")).filter(|u| !matches!(*u, "" | "http://" | "https://"));
    let headlines = ctx.settings.my_headlines;
    let known = list.iter().find(|h| h.id == chosen);
    let (mut feed, mut asked) = (None, false);
    if headlines && let Some(url) = known.map(|h| h.url.as_str()).or(typed) {
        asked = true;
        let key = m.id.to_string();
        if !ctx.app.feed_limiter.blocked(&key) {
            ctx.app.feed_limiter.hit(&key);
            // Sites on the administrator's list are trusted, addresses typed by members are not.
            let answer = if known.is_some() { crate::blocks::read_feed(&ctx.app.http, url).await } else { read_public_feed(&ctx.app.public_http, url).await };
            feed = answer.inspect_err(|e| tracing::debug!("feed {url}: {e}")).ok();
        }
    }
    let page = Home {
        info: info(&ctx, &m, true).await?, lists: written(&ctx, &m).await?, m: &m, site: &ctx.settings.site_name, headlines, broadcast: ctx.settings.broadcast_msg,
        sites: list.iter().map(|h| (h.id, h.name.clone())).collect(), chosen, url: typed.unwrap_or("http://"), feed, asked,
    };
    ctx.page(&t("Your Account"), page).await
}

#[derive(Template)]
#[template(path = "account/userinfo.html")]
struct UserInfo<'a> { username: &'a str, info: Option<String>, journal: bool, lists: String }

async fn userinfo(ctx: Ctx, Path(name): Path<String>) -> Result {
    web::enter(&ctx, MODULE).await?;
    let title = t("Personal Information");
    let Some(m) = Member::find(&ctx.app.db, &name).await? else {
        let page = ctx.page(&title, UserInfo { username: &name, info: None, journal: false, lists: String::new() }).await?;
        return Ok((StatusCode::NOT_FOUND, page).into_response());
    };
    let info = info(&ctx, &m, false).await?;
    let journal = ctx.user.as_ref().is_none_or(|u| u.id != m.id) && crate::journal::has_entries(&ctx, m.id).await?;
    ctx.page(&title, UserInfo { username: &m.username, info: Some(info), journal, lists: written(&ctx, &m).await? }).await
}

/// A public message to everybody online. One per member in 10 minutes.
async fn broadcast(ctx: Ctx, form: Fields) -> Result {
    let m = member(&ctx).await?;
    if !ctx.settings.broadcast_msg || m.karma >= 2 { return go("/your-account") }
    let (text, now) = (members::cut(form.get("the_message"), 255), now());
    let since = now - 600;
    let sent = !text.is_empty() && sqlx::query!(
        "INSERT INTO broadcasts (user_id, message, created_at)
         SELECT ?1, ?2, ?3 WHERE NOT EXISTS (SELECT 1 FROM broadcasts WHERE user_id = ?1 AND created_at > ?4)", m.id, text, now, since
    ).execute(&ctx.app.db).await?.rows_affected() > 0;
    if sent { members::award(&ctx, Activity::Broadcast).await? }
    let text = if sent { t("Your Broadcast Message has been sent.") } else {
        t("ERROR: Your Broadcast Message is empty or you already sent a message recently. To publish another message you need to wait about 10 minutes.")
    };
    notice(&ctx, &t("Broadcast Public Message"), text, "/your-account").await
}

fn too_many() -> String { t("Too many attempts. Please try again later.") }
fn status(code: StatusCode, page: Response) -> Response { (code, page).into_response() }
