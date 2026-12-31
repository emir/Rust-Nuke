//! Public pages and the router.
use crate::{
    App, admin, auth, ctx::{self, Ctx, Fields}, db::now, error::Result, i18n::{filters, t},
    modules::{self, Access, Audience},
};
use askama::Template;
use axum::{
    Router,
    extract::Path,
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header},
    middleware,
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
};
use rust_embed::RustEmbed;
use tower_http::{compression::CompressionLayer, set_header::SetResponseHeaderLayer};

pub fn router(app: App) -> Router {
    let fixed = |name: &'static str, value| SetResponseHeaderLayer::if_not_present(HeaderName::from_static(name), HeaderValue::from_static(value));
    Router::new()
        .route("/", get(home))
        .route("/login", post(login))
        .route("/logout", get(logout))
        .merge(crate::account::router()).merge(crate::advertising::router()).merge(crate::avantgo::router()).merge(crate::feedback::router())
        .merge(crate::search::router()).merge(crate::statistics::router()).merge(crate::top::router())
        .merge(crate::catalog::router()).merge(crate::content::router()).merge(crate::encyclopedia::router())
        .merge(crate::faq::router()).merge(crate::journal::router()).merge(crate::reviews::router())
        .merge(crate::comments::router())
        .merge(crate::forums::router())
        .merge(crate::news::router())
        .merge(crate::private_messages::router())
        .merge(crate::surveys::router())
        .nest("/admin", admin::router())
        .fallback(async |ctx: Ctx| not_found(&ctx).await)
        .layer(middleware::from_fn_with_state(app, ctx::middleware))
        .route("/static/{*path}", get(asset))
        .layer(CompressionLayer::new())
        .layer(fixed("x-content-type-options", "nosniff"))
        .layer(fixed("x-frame-options", "SAMEORIGIN"))
        // Pages differ from visitor to visitor: nobody but the browser keeps them.
        .layer(fixed("cache-control", "private, no-cache"))
        .layer(fixed("content-security-policy", "base-uri 'self'; frame-ancestors 'self'; object-src 'none'"))
        .layer(fixed("referrer-policy", "strict-origin-when-cross-origin"))
}

#[derive(RustEmbed)]
#[folder = "static/"]
pub struct Assets;

async fn asset(Path(path): Path<String>, headers: HeaderMap) -> Response {
    let Some(file) = Assets::get(&path) else { return StatusCode::NOT_FOUND.into_response() };
    let tag: String = file.metadata.sha256_hash()[..12].iter().map(|b| format!("{b:02x}")).collect();
    let tag = format!("\"{tag}\"");
    let cache = [(header::ETAG, tag.clone()), (header::CACHE_CONTROL, "public, max-age=3600".into())];
    if headers.get(header::IF_NONE_MATCH).is_some_and(|v| v.as_bytes() == tag.as_bytes()) {
        return (StatusCode::NOT_MODIFIED, cache).into_response();
    }
    let kind = match path.rsplit('.').next().unwrap_or("") {
        "css" => "text/css; charset=utf-8", "js" => "text/javascript; charset=utf-8", "gif" => "image/gif",
        "png" => "image/png", "jpg" => "image/jpeg", "svg" => "image/svg+xml", _ => "application/octet-stream",
    };
    (cache, [(header::CONTENT_TYPE, kind)], file.data).into_response()
}

/// A page with nothing but a text in the middle.
#[derive(Template)]
#[template(path = "notice.html")]
pub struct Notice<'a> { pub title: &'a str, pub text: String, pub back: &'a str }

pub async fn not_found(ctx: &Ctx) -> Result {
    let page = ctx.page(&t("Error"), Notice { title: "", text: t("Sorry, this page doesn't exist..."), back: "/" }).await?;
    Ok((StatusCode::NOT_FOUND, page).into_response())
}

#[derive(Template)]
#[template(path = "messages.html")]
struct Messages { messages: Vec<Message>, admin: bool }
struct Message { id: i64, title: String, content: String, audience: &'static str, left: String }

async fn messages(ctx: &Ctx) -> Result<String> {
    let now = now();
    let rows = sqlx::query!(
        "SELECT id, title, content, audience, created_at, lifetime FROM messages
         WHERE active AND (lifetime = 0 OR created_at + lifetime > ?) ORDER BY id", now
    ).fetch_all(&ctx.app.db).await?;
    let messages = rows.into_iter().filter_map(|m| {
        let audience = Audience::parse(&m.audience);
        audience.allows(ctx).then(|| Message {
            id: m.id, title: m.title, content: m.content, audience: audience.label(),
            left: if m.lifetime == 0 { t("Unlimited") } else { time_left(m.created_at + m.lifetime - now) },
        })
    }).collect();
    Ok(Messages { messages, admin: ctx.admin.as_ref().is_some_and(|a| a.is_super) }.render()?)
}

/// "Expires in" text, as hours below two days.
pub fn time_left(seconds: i64) -> String {
    let hours = (seconds.max(0) + 3599) / 3600;
    if hours < 48 { t("Expires in {n} hours").replace("{n}", &hours.to_string()) }
    else { t("Expires in {n} days").replace("{n}", &((hours + 23) / 24).to_string()) }
}

#[derive(Template)]
#[template(path = "home_missing.html")]
struct HomeMissing { admin: bool }

async fn home(ctx: Ctx) -> Result {
    let mut body = messages(&ctx).await?;
    let name = &ctx.settings.home_module;
    if modules::by_name(name).is_none() || modules::access(&ctx, name).await? != Access::Granted {
        body += &HomeMissing { admin: ctx.admin.is_some() }.render()?;
    }
    body += &match name.as_str() {
        "Advertising" => crate::advertising::home(&ctx).await?,
        "AvantGo" => return go("/avantgo"),
        "Content" => crate::content::home(&ctx).await?,
        "Downloads" => crate::catalog::lists::main(&ctx, crate::catalog::Kind::Downloads).await?,
        "Encyclopedia" => crate::encyclopedia::home(&ctx).await?,
        "FAQ" => crate::faq::home(&ctx).await?,
        "Feedback" => crate::feedback::home(&ctx).await?,
        "Forums" => crate::forums::home(&ctx).await?,
        "Journal" => crate::journal::home(&ctx).await?,
        "Members_List" => crate::forums::memberlist::home(&ctx).await?,
        "News" => crate::news::index(&ctx).await?,
        "Recommend_Us" => crate::feedback::recommend(&ctx).await?,
        "Reviews" => crate::reviews::home(&ctx).await?,
        "Search" => crate::search::home(&ctx).await?,
        "Statistics" => crate::statistics::home(&ctx).await?,
        "Stories_Archive" => crate::news::archive::months(&ctx).await?,
        "Submit_News" => crate::news::submit::form(&ctx).await?,
        "Surveys" => crate::surveys::list(&ctx).await?,
        "Top" => crate::top::home(&ctx).await?,
        "Topics" => crate::news::topics::list(&ctx).await?,
        "Web_Links" => crate::catalog::lists::main(&ctx, crate::catalog::Kind::Links).await?,
        _ => String::new(),
    };
    ctx.home(&t("Home"), &body).await
}

#[derive(Template)]
#[template(path = "access_denied.html")]
struct AccessDenied<'a> { site: &'a str, audience: Audience, group: Option<String> }

/// Opens a module, or explains why this visitor may not. Every module page starts here.
pub async fn enter(ctx: &Ctx, name: &str) -> Result<()> {
    match modules::access(ctx, name).await? {
        Access::Granted => Ok(()),
        Access::Inactive => {
            let page = ctx.page(&t("Error"), Notice { title: "", text: t("Sorry, this Module isn't active!"), back: "/" }).await?;
            Err((StatusCode::NOT_FOUND, page).into_response().into())
        }
        Access::Denied { audience, group } => {
            let page = ctx.page(&t("Access Denied"), AccessDenied { site: &ctx.settings.site_name, audience, group }).await?;
            Err((StatusCode::FORBIDDEN, page).into_response().into())
        }
    }
}

/// Counts a comment or story sent by this visitor; answers with a page once there are too many.
pub async fn too_many_posts(ctx: &Ctx, back: &str) -> Result<Option<Response>> {
    if ctx.app.post_limiter.allow(&ctx.ip) { return Ok(None) }
    let page = ctx.page(&t("Error"), Notice { title: "", text: t("Too many attempts. Please try again later."), back }).await?;
    Ok(Some((StatusCode::TOO_MANY_REQUESTS, page).into_response()))
}

async fn login(ctx: Ctx, form: Fields) -> Result {
    let error = match sign_in(&ctx, form.get("username"), form.raw("user_password"), false).await? {
        // Forms on other pages say where to go on. Only places on this site.
        SignIn::Done(r) => {
            let next = form.get("next");
            let here = next.starts_with('/') && !next[1..].starts_with(['/', '\\']) && !next.contains(|c: char| c.is_control() || !c.is_ascii());
            if !here { return Ok(r) }
            let cookies: Vec<_> = r.headers().get_all(header::SET_COOKIE).iter().cloned().map(|c| (header::SET_COOKIE, c)).collect();
            let mut answer = Redirect::to(next).into_response();
            answer.headers_mut().extend(cookies);
            return Ok(answer);
        }
        SignIn::Wrong => t("Login Incorrect! Please Try Again..."),
        SignIn::Blocked => t("Too many failed attempts. Please try again in 15 minutes."),
    };
    let page = crate::account::login_page(&ctx, &error).await?;
    Ok((StatusCode::UNAUTHORIZED, page).into_response())
}

pub enum SignIn { Done(Response), Wrong, Blocked }

/// One account for everything. `admin` also unlocks the administration, if the account has the right.
pub async fn sign_in(ctx: &Ctx, username: &str, password: String, admin: bool) -> Result<SignIn> {
    let app = &ctx.app;
    if !app.limiter.allow(&ctx.ip) { return Ok(SignIn::Blocked) }
    let mut id = auth::check_password(&app.db, username, password).await?;
    if let (Some(user), true) = (id, admin) {
        id = sqlx::query_scalar!("SELECT user_id FROM admins WHERE user_id = ?", user).fetch_optional(&app.db).await?;
    }
    let Some(id) = id else { return Ok(SignIn::Wrong) };
    app.limiter.forgive(&ctx.ip);
    sqlx::query!("UPDATE users SET last_ip = ? WHERE id = ?", ctx.ip, id).execute(&app.db).await?;
    let token = auth::start_session(&app.db, id, admin, ctx.token.as_deref()).await?;
    Ok(SignIn::Done(ctx.with_session(if admin { "/admin" } else { "/your-account" }, Some(&token))))
}

async fn logout(mut ctx: Ctx) -> Result {
    let Some(token) = ctx.token.take() else { return Ok(Redirect::to("/").into_response()) };
    auth::end_session(&ctx.app.db, &token).await?;
    (ctx.user, ctx.admin, ctx.subscriber) = (None, None, false);
    let page = ctx.page(&t("Logout"), LoggedOut).await?;
    Ok(([(header::SET_COOKIE, ctx.cookie(None))], page).into_response())
}
#[derive(Template)]
#[template(source = r#"<section class="table-box">
<p class="text-center"><span class="option">{{ "You are now logged out!"|t }}</span></p>
</section>"#, ext = "html")]
struct LoggedOut;

pub fn go(to: &str) -> Result { Ok(axum::response::Redirect::to(to).into_response()) }
/// Leaves the site. A header takes only ASCII, an address may have more.
pub fn go_away(url: &str) -> Result {
    go(&url.bytes().map(|b| if (33..127).contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect::<String>())
}

/// A nickname as part of an address in a header, where only ASCII is allowed.
pub fn path_part(text: &str) -> String {
    text.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}
