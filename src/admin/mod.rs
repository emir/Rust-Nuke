//! Administration: entry, menu and rights. Each panel has its own file.
mod advertising;
mod authors;
mod blocks;
mod catalog;
mod categories;
mod content;
mod encyclopedia;
mod faq;
mod forums;
mod groups;
mod messages;
mod moderation;
mod modules;
mod preferences;
mod reviews;
mod stories;
mod submissions;
mod surveys;
mod topics;
mod users;

use crate::{
    App, auth, blocks::{Online, new_members, online}, ctx::{AdminCtx, Ctx, Fields}, db, error::Result, i18n::{filters, t},
    members::{account_problem, clean_url}, modules as registry, web::{self, Notice, SignIn},
};
use askama::Template;
use axum::{Router, extract::Path, http::StatusCode, response::{IntoResponse, Redirect, Response}, routing::get};

pub fn router() -> Router {
    Router::new()
        .route("/", get(menu))
        .route("/login", get(async || Redirect::to("/admin")).post(login))
        .route("/logout", get(logout))
        .route("/first", axum::routing::post(create_first))
        .merge(advertising::router())
        .merge(authors::router())
        .merge(blocks::router())
        .merge(catalog::router())
        .merge(categories::router())
        .merge(content::router())
        .merge(encyclopedia::router())
        .merge(faq::router())
        .merge(forums::router())
        .merge(groups::router())
        .merge(messages::router())
        .merge(moderation::router())
        .merge(modules::router())
        .merge(preferences::router())
        .merge(reviews::router())
        .merge(stories::router())
        .merge(submissions::router())
        .merge(surveys::router())
        .merge(topics::router())
        .merge(users::router())
        .route("/{panel}", get(later))
}

/// Site-wide panels, for Super Users: address, icon, label.
const PANELS: &[(&str, &str, &str)] = &[
    ("backup", "backup", "Backup DB"), ("blocks", "blocks", "Blocks"), ("authors", "authors", "Edit Admins"),
    ("groups", "groups", "Users Groups"), ("referers", "referers", "HTTP Referers"), ("ipban", "ipban", "IP Ban"),
    ("messages", "messages", "Messages"), ("moderation", "moderation", "Moderation"), ("modules", "modules", "Modules"),
    ("newsletter", "newsletter", "Newsletter"), ("optimize", "optimize", "Optimize DB"), ("preferences", "preferences", "Preferences"),
    ("submissions", "submissions", "Submissions"),
];

struct Icon { path: &'static str, icon: &'static str, label: &'static str }

#[derive(Template)]
#[template(path = "admin/menu.html")]
struct Menu<'a> {
    site: &'a str, graphic: bool, is_super: bool, panels: Vec<Vec<Icon>>, modules: Vec<Vec<Icon>>,
    home: &'a str, online: Online, today: i64, yesterday: i64, news: Option<stories::Overview>, polls: bool, poll: Option<(i64, String)>,
}

fn rows(icons: impl Iterator<Item = Icon>) -> Vec<Vec<Icon>> {
    let mut rows: Vec<Vec<Icon>> = vec![vec![]];
    for icon in icons.chain([Icon { path: "logout", icon: "logout", label: "Logout / Exit" }]) {
        if rows.last().is_some_and(|r| r.len() == 6) { rows.push(vec![]) }
        rows.last_mut().expect("never empty").push(icon);
    }
    rows
}

async fn menu(AdminCtx(ctx, admin): AdminCtx) -> Result {
    let (today, yesterday) = new_members(&ctx).await?;
    let polls = admin.manages("Surveys");
    let poll = if polls { crate::surveys::all(&ctx).await?.into_iter().find(|p| p.story_id.is_none()).map(|p| (p.id, p.title)) } else { None };
    let page = Menu {
        site: &ctx.settings.site_name, graphic: ctx.settings.admin_graphic, is_super: admin.is_super,
        panels: rows(PANELS.iter().map(|&(path, icon, label)| Icon { path, icon, label })),
        modules: rows(registry::ALL.iter().filter(|m| admin.manages(m.name) && (admin.is_super || m.name != advertising::MODULE)).filter_map(|m| {
            m.panel.map(|(icon, label)| Icon { path: m.path, icon, label })
        })),
        home: &ctx.settings.home_module, online: online(&ctx).await?, today, yesterday,
        news: if admin.manages("News") { Some(stories::overview(&ctx).await?) } else { None }, polls, poll,
    };
    ctx.page(&t("Administration"), page).await
}

/// Panels of later stages. Rights are checked already.
async fn later(AdminCtx(ctx, admin): AdminCtx, Path(path): Path<String>) -> Result {
    let label = if let Some((_, _, label)) = PANELS.iter().find(|p| p.0 == path) {
        if !admin.is_super { return denied(&ctx, None).await }
        *label
    } else if let Some((m, (_, label))) = registry::by_path(&path).and_then(|m| Some((m, m.panel?))) {
        if !admin.manages(m.name) { return denied(&ctx, Some(m.title)).await }
        label
    } else {
        return web::not_found(&ctx).await;
    };
    ctx.page(&t(label), Notice { title: &t(label), text: t("This panel has not been built yet."), back: "/admin" }).await
}

#[derive(Template)]
#[template(path = "admin/denied.html")]
struct Denied<'a> { module: Option<&'a str> }

pub async fn denied(ctx: &Ctx, module: Option<&str>) -> Result {
    let page = ctx.page(&t("Administration"), Denied { module }).await?;
    Ok((StatusCode::FORBIDDEN, page).into_response())
}

#[derive(Template)]
#[template(path = "admin/login.html")]
struct Login { error: Option<String>, name: String }
#[derive(Template)]
#[template(path = "admin/first.html")]
struct First<'a> { site: &'a str, error: Option<String>, form: [String; 3] }

async fn no_admins(app: &App) -> Result<bool> {
    Ok(!sqlx::query_scalar!(r#"SELECT EXISTS (SELECT 1 FROM admins) AS "e!: bool""#).fetch_one(&app.db).await?)
}

/// What a visitor without an unlocked administration gets: the sign-in form, or the very first setup.
pub async fn gate(ctx: &Ctx) -> Result {
    let title = t("Administration");
    let page = if no_admins(&ctx.app).await? {
        ctx.page(&title, First { site: &ctx.settings.site_name, error: None, form: Default::default() }).await?
    } else {
        let name = ctx.user.as_ref().map(|u| u.username.clone()).unwrap_or_default();
        ctx.page(&title, Login { error: None, name }).await?
    };
    Ok((StatusCode::UNAUTHORIZED, page).into_response())
}

async fn login(ctx: Ctx, form: Fields) -> Result {
    let error = match web::sign_in(&ctx, form.get("aid"), form.raw("pwd"), true).await? {
        SignIn::Done(r) => return Ok(r),
        SignIn::Wrong => "Login Incorrect! Please Try Again...",
        SignIn::Blocked => "Too many failed attempts. Please try again in 15 minutes.",
    };
    let page = ctx.page(&t("Administration"), Login { error: Some(t(error)), name: form.get("aid").into() }).await?;
    Ok((StatusCode::UNAUTHORIZED, page).into_response())
}

/// Leaves the administration; the member stays signed in.
async fn logout(ctx: Ctx) -> Result {
    if let Some(token) = &ctx.token {
        let hash = auth::token_hash(token);
        sqlx::query!("UPDATE sessions SET admin_seen = NULL WHERE token_hash = ?", hash).execute(&ctx.app.db).await?;
    }
    let mut ctx = ctx;
    ctx.admin = None;
    ctx.page(&t("Administration"), LoggedOut).await
}
#[derive(Template)]
#[template(source = r#"<section class="table-box">
<h1 class="title text-center">{{ "You are now logged out!"|t }}</h1>
</section>"#, ext = "html")]
struct LoggedOut;

async fn create_first(ctx: Ctx, form: Fields) -> Result {
    let (name, email, url) = (form.get("name"), form.get("email"), clean_url(form.get("url")));
    let password = form.raw("pwd");
    if !no_admins(&ctx.app).await? { return gate(&ctx).await }
    if let Some(error) = account_problem(&ctx, name, email, &password) {
        let page = First { site: &ctx.settings.site_name, error: Some(error), form: [name.into(), url.into(), email.into()] };
        return ctx.page(&t("Administration"), page).await;
    }
    let hash = auth::hash_password(password).await?;
    let mut tx = db::write(&ctx.app.db).await?;
    // Two people may have sent the form; only the first one becomes Super User.
    if sqlx::query_scalar!(r#"SELECT COUNT(*) AS "n!: i64" FROM admins"#).fetch_one(&mut *tx).await? > 0 { drop(tx); return gate(&ctx).await }
    let now = db::now();
    let id = sqlx::query!(
        "INSERT INTO users (username, email, url, password_hash, created_at) VALUES (?, ?, ?, ?, ?)", name, email, url, hash, now
    ).execute(&mut *tx).await?.last_insert_rowid();
    sqlx::query!("INSERT INTO admins (user_id, is_super, is_owner) VALUES (?, 1, 1)", id).execute(&mut *tx).await?;
    tx.commit().await?;
    let token = auth::start_session(&ctx.app.db, id, true, ctx.token.as_deref()).await?;
    Ok(ctx.with_session("/admin", Some(&token)))
}

/// Panels of a module are for its administrators.
async fn need(ctx: &Ctx, module: &str) -> Result<()> {
    if ctx.manages(module) { return Ok(()) }
    Err(denied(ctx, registry::by_name(module).map(|m| m.title)).await?.into())
}

fn go(to: &str) -> Result<Response> { Ok(Redirect::to(to).into_response()) }

/// "Are you sure?": Yes is sent to the address of the page itself.
#[derive(Template)]
#[template(path = "admin/confirm.html")]
struct Confirm<'a> { head: &'a str, title: String, text: String, no: &'a str, yes_first: bool }

async fn incomplete(ctx: &Ctx, title: &str, back: &str) -> Result {
    let title = t(title);
    ctx.page(&title, Notice { title: &title, text: t("You must complete all compulsory fields"), back }).await
}
