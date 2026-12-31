//! Everything known about the request being answered: site, visitor, rights.
use crate::{App, advertising, auth, blocks::{self, Shown}, db::now, error::{AppError, Result}, members::{self, Activity}, settings::Settings, statistics, visits};
use askama::Template;
use axum::{
    extract::{ConnectInfo, FromRequest, FromRequestParts, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header, request::Parts},
    middleware::Next,
    response::{Html, IntoResponse, Redirect, Response},
};
use std::{net::SocketAddr, sync::Arc, time::Instant};

#[derive(Clone, Debug)]
pub struct User {
    pub id: i64,
    pub username: String,
    pub points: i64,
    pub custom_box: Option<String>,
    pub karma: i64,
    /// Wants to see public messages.
    pub broadcast: bool,
}

#[derive(Clone, Debug)]
pub struct Admin {
    pub is_super: bool,
    pub is_owner: bool,
    pub modules: Vec<String>,
}
impl Admin {
    pub fn manages(&self, module: &str) -> bool { self.is_super || self.modules.iter().any(|m| m == module) }
}

#[derive(Clone)]
pub struct Ctx {
    pub app: App,
    pub settings: Arc<Settings>,
    pub user: Option<User>,
    /// Set only while the administration is unlocked (password entered again).
    pub admin: Option<Admin>,
    pub subscriber: bool,
    pub ip: String,
    pub token: Option<String>,
    pub path: String,
    /// Browser and system, for the statistics.
    agent: (&'static str, &'static str),
    secure: bool,
    started: Instant,
}

#[derive(Template)]
#[template(path = "layout.html")]
struct Layout<'a> {
    site: &'a Settings,
    title: &'a str,
    left: Vec<Shown>,
    right: Vec<Shown>,
    up: Vec<Shown>,
    down: Vec<Shown>,
    body: &'a str,
    seconds: String,
    broadcast: Option<Broadcast>,
    banner: Option<String>,
}
struct Broadcast { from: String, text: String, member: bool }
use crate::i18n::filters;

impl Ctx {
    async fn render(&self, title: &str, body: &str, home: bool) -> Result {
        members::award(self, Activity::PageView).await?;
        statistics::count(&self.app, self.agent).await?;
        let mut b = blocks::for_page(self, home).await?;
        let mut take = |place: &str| b.extract_if(.., |b| b.position == place).collect::<Vec<_>>();
        let layout = Layout {
            site: &self.settings, title, body,
            left: take("left"), right: take("right"), up: take("up"), down: take("down"),
            seconds: format!("{:.3}", self.started.elapsed().as_secs_f64()),
            broadcast: self.broadcast().await?, banner: advertising::banner(self, advertising::PAGE_TOP).await?,
        };
        Ok(Html(layout.render()?).into_response())
    }
    /// The next public message of the last 10 minutes this visitor has not seen yet.
    async fn broadcast(&self) -> Result<Option<Broadcast>> {
        if !self.settings.broadcast_msg || self.user.as_ref().is_some_and(|u| !u.broadcast) { return Ok(None) }
        let (visitor, since) = (self.visitor(), now() - 600);
        let next = sqlx::query!(
            "SELECT b.id, b.message, u.username FROM broadcasts b JOIN users u ON u.id = b.user_id
             WHERE b.created_at > ? AND b.id > COALESCE((SELECT broadcast_seen FROM online WHERE visitor = ?), 0) ORDER BY b.id LIMIT 1", since, visitor
        ).fetch_optional(&self.app.db).await?;
        let Some(next) = next else { return Ok(None) };
        sqlx::query!("UPDATE online SET broadcast_seen = ? WHERE visitor = ?", next.id, visitor).execute(&self.app.db).await?;
        Ok(Some(Broadcast { from: next.username, text: next.message, member: self.user.is_some() }))
    }
    /// Key in the `online` table.
    pub fn visitor(&self) -> String { self.user.as_ref().map_or_else(|| self.ip.clone(), |u| u.id.to_string()) }

    /// An ordinary page: left blocks only.
    pub async fn page(&self, title: &str, body: impl Template) -> Result { self.render(title, &body.render()?, false).await }
    /// The same for a body that is already HTML.
    pub async fn html(&self, title: &str, body: &str) -> Result { self.render(title, body, false).await }
    /// The homepage and pages laid out like it: blocks on all sides.
    pub async fn home(&self, title: &str, body: &str) -> Result { self.render(title, body, true).await }

    /// Is the administration open, with the right to manage this module?
    pub fn manages(&self, module: &str) -> bool { self.admin.as_ref().is_some_and(|a| a.manages(module)) }

    /// The session cookie; `None` clears it.
    pub fn cookie(&self, token: Option<&str>) -> HeaderValue { self.named_cookie(auth::COOKIE, token, auth::SESSION_LIFE) }
    pub fn named_cookie(&self, name: &str, token: Option<&str>, life: i64) -> HeaderValue {
        let life = if token.is_some() { life } else { 0 };
        let cookie = format!("{name}={}; Path=/; Max-Age={life}; HttpOnly; SameSite=Lax{}", token.unwrap_or(""), if self.secure { "; Secure" } else { "" });
        HeaderValue::from_str(&cookie).expect("cookie is ASCII")
    }
    pub fn with_session(&self, to: &str, token: Option<&str>) -> Response {
        ([(header::SET_COOKIE, self.cookie(token))], Redirect::to(to)).into_response()
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Ctx {
    type Rejection = AppError;
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self> {
        Ok(parts.extensions.get::<Ctx>().cloned().expect("context middleware runs on every route"))
    }
}

pub fn read_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(';')).filter_map(|c| c.trim().split_once('='))
        .find(|(n, _)| *n == name).map(|(_, v)| v.to_owned()).filter(|v| !v.is_empty())
}

/// Browsers say where a form was sent from; forms on other sites are refused.
fn same_origin(headers: &HeaderMap) -> bool {
    let get = |name| headers.get(name).and_then(|v: &HeaderValue| v.to_str().ok());
    if let Some(site) = get("sec-fetch-site") { return matches!(site, "same-origin" | "none") }
    match get("origin") {
        Some(origin) => origin.split_once("://").map(|(_, host)| host) == get("host"),
        None => true, // not a browser
    }
}

pub async fn middleware(State(app): State<App>, mut req: Request, next: Next) -> Result {
    let started = Instant::now();
    let headers = req.headers();
    if !matches!(*req.method(), Method::GET | Method::HEAD) && !same_origin(headers) && !crate::catalog::is_outside_vote(req.uri().path()) {
        return Ok((StatusCode::FORBIDDEN, "This form was sent from another site.").into_response());
    }
    let get = |name| headers.get(name).and_then(|v: &HeaderValue| v.to_str().ok());
    let proxy = app.config.trust_proxy;
    // The last address is the one our own proxy added; earlier ones can be made up by the visitor.
    let forwarded = get("x-forwarded-for").and_then(|v| v.rsplit(',').next()).map(|v| v.trim().to_owned());
    let ip = forwarded.filter(|_| proxy)
        .or_else(|| req.extensions().get::<ConnectInfo<SocketAddr>>().map(|c| c.0.ip().to_string()))
        .unwrap_or_else(|| "unknown".into());
    if let Some(page) = visits::refuse(&app, &ip).await? { return Ok(page) }
    if let (&Method::GET, Some(from)) = (req.method(), get("referer")) { visits::remember(&app, from, get("host").unwrap_or("")).await? }
    let secure = proxy && get("x-forwarded-proto") == Some("https");
    let (token, agent) = (read_cookie(headers, auth::COOKIE), statistics::agent(get("user-agent").unwrap_or("")));

    let settings = app.settings();
    let mut ctx = Ctx {
        app: app.clone(), user: None, admin: None, subscriber: false, ip, token, secure, started, agent,
        path: req.uri().path().to_owned(), settings: settings.clone(),
    };
    load_visitor(&mut ctx).await?;
    req.extensions_mut().insert(ctx);
    Ok(crate::i18n::LANG.scope(settings.language.clone(), next.run(req)).await)
}

async fn load_visitor(ctx: &mut Ctx) -> Result<()> {
    let (db, now) = (&ctx.app.db, now());
    if let Some(token) = &ctx.token {
        let (hash, oldest) = (auth::token_hash(token), now - auth::SESSION_LIFE);
        let row = sqlx::query!(
            r#"SELECT u.id, u.username, u.points, u.custom_box, u.custom_box_on, u.karma, u.broadcast, s.last_seen, s.admin_seen,
                      a.is_super AS "is_super?", a.is_owner AS "is_owner?",
                      EXISTS (SELECT 1 FROM subscriptions p WHERE p.user_id = u.id AND p.expires_at > ?) AS "subscriber!: bool"
               FROM sessions s JOIN users u ON u.id = s.user_id LEFT JOIN admins a ON a.user_id = u.id
               WHERE s.token_hash = ? AND s.last_seen > ?"#, now, hash, oldest
        ).fetch_optional(db).await?;
        if let Some(r) = row {
            let unlocked = r.admin_seen.is_some_and(|t| now - t < auth::ADMIN_IDLE);
            if let (true, Some(is_super), Some(is_owner)) = (unlocked, r.is_super, r.is_owner) {
                let modules = sqlx::query_scalar!("SELECT module FROM admin_modules WHERE user_id = ?", r.id).fetch_all(db).await?;
                ctx.admin = Some(Admin { is_super, is_owner, modules });
            }
            if now - r.last_seen > 60 {
                let admin_seen = ctx.admin.is_some().then_some(now);
                sqlx::query!("UPDATE sessions SET last_seen = ?, admin_seen = ? WHERE token_hash = ?", now, admin_seen, hash).execute(db).await?;
                sqlx::query!("UPDATE users SET last_ip = ? WHERE id = ?", ctx.ip, r.id).execute(db).await?;
            }
            ctx.subscriber = r.subscriber;
            ctx.user = Some(User { id: r.id, username: r.username, points: r.points, custom_box: r.custom_box_on.then_some(r.custom_box), karma: r.karma, broadcast: r.broadcast });
        }
    }
    let (visitor, user_id) = (ctx.visitor(), ctx.user.as_ref().map(|u| u.id));
    let stale = now - 30; // no need to write on every click
    sqlx::query!(
        "INSERT INTO online (visitor, user_id, last_seen) VALUES (?, ?, ?)
         ON CONFLICT (visitor) DO UPDATE SET last_seen = excluded.last_seen WHERE last_seen < ?", visitor, user_id, now, stale
    ).execute(db).await?;
    Ok(())
}

/// An administrator with the panel unlocked. Everyone else gets the sign-in form.
pub struct AdminCtx(pub Ctx, pub Admin);
/// A Super User: blocks, modules, messages, preferences, administrators.
pub struct SuperCtx(pub Ctx);

impl<S: Send + Sync> FromRequestParts<S> for AdminCtx {
    type Rejection = AppError;
    async fn from_request_parts(parts: &mut Parts, s: &S) -> Result<Self> {
        let ctx = Ctx::from_request_parts(parts, s).await?;
        match ctx.admin.clone() {
            Some(admin) => Ok(Self(ctx, admin)),
            None => Err(crate::admin::gate(&ctx).await?.into()),
        }
    }
}
impl<S: Send + Sync> FromRequestParts<S> for SuperCtx {
    type Rejection = AppError;
    async fn from_request_parts(parts: &mut Parts, s: &S) -> Result<Self> {
        let AdminCtx(ctx, admin) = AdminCtx::from_request_parts(parts, s).await?;
        if admin.is_super { Ok(Self(ctx)) } else { Err(crate::admin::denied(&ctx, None).await?.into()) }
    }
}

/// A submitted form. Repeated names (checkboxes) are kept.
pub struct Fields(Vec<(String, String)>);
impl Fields {
    /// First value, trimmed; missing fields read as empty.
    pub fn get(&self, name: &str) -> &str { self.0.iter().find(|(n, _)| n == name).map_or("", |(_, v)| v.trim()) }
    /// Exactly as typed, for passwords.
    pub fn raw(&self, name: &str) -> String { self.0.iter().find(|(n, _)| n == name).map_or(String::new(), |(_, v)| v.clone()) }
    pub fn all(&self, name: &str) -> impl Iterator<Item = &str> { self.0.iter().filter(move |(n, _)| n == name).map(|(_, v)| v.as_str()) }
    pub fn has(&self, name: &str) -> bool { self.0.iter().any(|(n, _)| n == name) }
    pub fn yes(&self, name: &str) -> bool { self.get(name) == "1" }
    pub fn int(&self, name: &str) -> i64 { self.get(name).parse().unwrap_or(0) }
    /// Filled in only by programs: people do not see the field (see `trap` in macros.html).
    pub fn has_trap(&self) -> bool { !self.get("website").is_empty() }
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> { self.0.iter().map(|(n, v)| (n.as_str(), v.trim())) }
}
impl From<Vec<(String, String)>> for Fields { fn from(fields: Vec<(String, String)>) -> Self { Self(fields) } }
impl<S: Send + Sync> FromRequest<S> for Fields {
    type Rejection = Response;
    async fn from_request(req: Request, s: &S) -> std::result::Result<Self, Response> {
        axum::Form::<Vec<(String, String)>>::from_request(req, s).await.map(|f| Self(f.0)).map_err(IntoResponse::into_response)
    }
}
