//! Advertising: the banners themselves, what the site tells advertisers, and the pages of each client.
use crate::{
    auth::{self, random_text, token_hash}, ctx::{Ctx, Fields, read_cookie}, db::now, error::{AppError, Result}, i18n::{filters, t},
    members::{self, Activity, clean_html, letter}, statistics::{self, percent}, text::{month_name, php_date}, web,
};
use askama::Template;
use axum::{
    Router, extract::{FromRequestParts, Path}, http::{StatusCode, header, request::Parts}, response::IntoResponse, routing::{get, post},
};
use chrono::Datelike;

pub const MODULE: &str = "Advertising";
/// Position of the banner above every page, and of the Advertising block.
pub const PAGE_TOP: i64 = 0;
pub const BLOCK: i64 = 1;
const COOKIE: &str = "rustnuke_client";
const SESSION_LIFE: i64 = 3600;
pub const UNITS: [(i64, &str); 5] = [(0, "Impressions"), (1, "Clicks"), (2, "Days"), (3, "Months"), (4, "Years")];

pub fn router() -> Router {
    Router::new()
        .route("/advertising", get(async |v: Visitor| { let html = v.main()?; v.ctx.html(&t("Advertising"), &html).await }))
        .route("/advertising/stats", get(stats))
        .route("/advertising/terms", get(terms))
        .route("/advertising/plans", get(async |v: Visitor| { let list = plans(&v.ctx).await?.into_iter().filter(|p| p.active).collect(); v.page(Plans { list }).await }))
        .route("/advertising/client", get(client).post(login))
        .route("/advertising/logout", get(logout))
        .route("/advertising/banner/{id}", get(view))
        .route("/advertising/banner/{id}/report", post(report))
        .route("/ads/{id}", get(click))
}

// ---- banners

pub struct Banner {
    pub id: i64, pub client_id: i64, pub position: i64, pub name: String, pub code: Option<String>, pub image_url: String, pub width: i64, pub height: i64,
    pub click_url: String, pub alt: String, pub purchased: i64, pub made: i64, pub clicks: i64, pub active: bool, pub created_at: i64,
}
impl Banner {
    pub fn percent(&self) -> String { percent(self.clicks, self.made) }
    pub fn total(&self) -> String { if self.purchased == 0 { t("Unlimited") } else { self.purchased.to_string() } }
    pub fn left(&self) -> String { if self.purchased == 0 { t("Unlimited") } else { (self.purchased - self.made).max(0).to_string() } }
    pub fn kind(&self) -> String { t(if self.code.is_some() { "Code" } else { "Image" }) }
    pub fn date(&self) -> String { crate::text::short_date(self.created_at, "%Y-%m-%d @ %H:%M:%S") }
    pub fn is_of(&self, client: &i64) -> bool { self.client_id == *client }
    pub fn is_at(&self, position: &i64) -> bool { self.position == *position }
}
/// `banners!("WHERE …", arguments)`
macro_rules! banners {
    ($rest:literal $(, $arg:expr)*) => {
        sqlx::query_as!($crate::advertising::Banner,
            "SELECT id, client_id, position, name, code, image_url, width, height, click_url, alt, purchased, made, clicks, active, created_at FROM banners " + $rest $(, $arg)*)
    };
}
pub(crate) use banners;

#[derive(Template)]
#[template(path = "advertising/image.html")]
struct Image<'a> { b: &'a Banner }

/// A random banner of a position. Subscribers see none; what administrators see is not counted.
pub async fn banner(ctx: &Ctx, position: i64) -> Result<Option<String>> {
    if ctx.subscriber { return Ok(None) }
    let db = &ctx.app.db;
    let Some(mut b) = banners!("WHERE position = ? AND active ORDER BY random() LIMIT 1", position).fetch_optional(db).await? else { return Ok(None) };
    if ctx.admin.is_none() {
        let seen = sqlx::query!("UPDATE banners SET made = made + 1, active = purchased = 0 OR made + 1 < purchased WHERE id = ? AND active RETURNING made, clicks, active", b.id).fetch_optional(db).await?;
        // Somebody else may have got the last impression in the meantime.
        let Some(seen) = seen else { return Ok(None) };
        (b.made, b.clicks) = (seen.made, seen.clicks);
        if !seen.active { finished(ctx, &b).await? }
    }
    Ok(Some(match &b.code { Some(code) => code.clone(), None => Image { b: &b }.render()? }))
}
/// The last impression was shown: tells the client how it went.
async fn finished(ctx: &Ctx, b: &Banner) -> Result<()> {
    let Some(c) = client_by_id(ctx, b.client_id).await? else { return Ok(()) };
    if c.email.is_empty() { return Ok(()) }
    let s = &ctx.settings;
    let mut text = format!(
        "{}\n\n{}\n\n{} {}\n{} {}\n", t("This is an automated email to let you know that your banner advertising in our site has been completed."),
        t("The results of your campaign are as follows:"), t("Total Impression Made:"), b.made, t("Clicks Received:"), b.clicks
    );
    if b.code.is_none() { text += &format!("{} {}\n{} {}\n{} {}\n", t("Image URL:"), b.image_url, t("Click URL:"), b.click_url, t("Alternate Text:"), b.alt) }
    text += &format!("\n{}\n\n{}", t("Hope you liked our service. We'll look forward to having you as an advertising customer again soon."), t("Thanks for your Support"));
    ctx.app.mail(&c.email, format!("{}: {}", s.site_name, t("Banners Ads Finished")), letter(&ctx.app, &c.contact, &text));
    Ok(())
}
/// Puts banners where an HTML block says `ads(2);`.
pub async fn fill(ctx: &Ctx, html: &str) -> Result<String> {
    static MARK: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"\bads\((\d{1,6})\);").expect("fixed"));
    let (mut out, mut last) = (String::new(), 0);
    for m in MARK.captures_iter(html) {
        let place = m.get(0).expect("the match");
        out += &html[last..place.start()];
        out += &banner(ctx, m[1].parse().unwrap_or(-1)).await?.unwrap_or_default();
        last = place.end();
    }
    Ok(out + &html[last..])
}

async fn click(ctx: Ctx, Path(id): Path<i64>) -> Result {
    let url = sqlx::query_scalar!("SELECT click_url FROM banners WHERE id = ? AND code IS NULL AND click_url <> ''", id).fetch_optional(&ctx.app.db).await?;
    let Some(url) = url else { return web::not_found(&ctx).await };
    if ctx.admin.is_none() {
        sqlx::query!("UPDATE banners SET clicks = clicks + 1 WHERE id = ? AND active", id).execute(&ctx.app.db).await?;
        members::award(&ctx, Activity::Banner).await?;
    }
    web::go_away(&url)
}

// ---- pages for everybody

pub struct Client { pub id: i64, pub name: String, pub contact: String, pub email: String, pub login: String, pub info: String }
pub async fn client_by_id(ctx: &Ctx, id: i64) -> Result<Option<Client>> {
    Ok(sqlx::query_as!(Client, "SELECT id, name, contact, email, login, info FROM ad_clients WHERE id = ?", id).fetch_optional(&ctx.app.db).await?)
}

/// Somebody on the advertising pages; clients have accounts of their own.
struct Visitor { ctx: Ctx, client: Option<Client>, token: Option<String> }
impl<S: Send + Sync> FromRequestParts<S> for Visitor {
    type Rejection = AppError;
    async fn from_request_parts(parts: &mut Parts, s: &S) -> Result<Self> {
        let ctx = Ctx::from_request_parts(parts, s).await?;
        web::enter(&ctx, MODULE).await?;
        let token = read_cookie(&parts.headers, COOKIE);
        Ok(Self { client: signed_in(&ctx, token.as_deref()).await?, ctx, token })
    }
}
async fn signed_in(ctx: &Ctx, token: Option<&str>) -> Result<Option<Client>> {
    let Some(token) = token else { return Ok(None) };
    let (hash, now) = (token_hash(token), now());
    let id = sqlx::query_scalar!("SELECT client_id FROM ad_sessions WHERE token_hash = ? AND expires_at > ?", hash, now).fetch_optional(&ctx.app.db).await?;
    match id { Some(id) => client_by_id(ctx, id).await, None => Ok(None) }
}

#[derive(Template)]
#[template(path = "advertising/frame.html")]
struct Frame<'a> { site: &'a str, title: &'a str, client: bool, home: bool, body: String }
#[derive(Template)]
#[template(path = "advertising/main.html")]
struct Main;
#[derive(Template)]
#[template(path = "advertising/plans.html")]
struct Plans { list: Vec<Plan> }

pub struct Plan { pub id: i64, pub name: String, pub description: String, pub quantity: String, pub unit: i64, pub price: String, pub buy_links: String, pub active: bool }
impl Plan {
    pub fn unit_name(&self) -> String { t(UNITS.iter().find(|u| u.0 == self.unit).map_or("", |u| u.1)) }
    fn html(&self) -> String { clean_html(&self.description) }
}
pub async fn plans(ctx: &Ctx) -> Result<Vec<Plan>> {
    Ok(sqlx::query_as!(Plan, "SELECT id, name, description, quantity, unit, price, buy_links, active FROM ad_plans ORDER BY id").fetch_all(&ctx.app.db).await?)
}

/// The heading each page has below the name of the site.
trait Titled: Template { const TITLE: &str; const HOME: bool = false; }
impl Titled for Main { const TITLE: &str = " Advertising"; }
impl Titled for Plans { const TITLE: &str = ": Plans and Prices"; }

fn framed<T: Titled>(ctx: &Ctx, client: bool, page: T) -> Result<String> {
    let (mark, title) = T::TITLE.split_once(' ').unwrap_or(("", T::TITLE));
    Ok(Frame { site: &format!("{}{mark}", ctx.settings.site_name), title, client, home: T::HOME, body: page.render()? }.render()?)
}
impl Visitor {
    fn main(&self) -> Result<String> { framed(&self.ctx, self.client.is_some(), Main) }
    async fn page<T: Titled>(&self, page: T) -> Result { self.ctx.html(&t("Advertising"), &framed(&self.ctx, self.client.is_some(), page)?).await }
    /// A short answer.
    async fn say(&self, status: StatusCode, text: &'static str, more: String) -> Result {
        Ok((status, self.page(Say { bold: true, text, more, back: if self.client.is_some() { "/advertising/client" } else { "/advertising" } }).await?).into_response())
    }
}
pub async fn home(ctx: &Ctx) -> Result<String> { framed(ctx, false, Main) }

#[derive(Template)]
#[template(path = "advertising/stats.html")]
struct Stats { total: i64, averages: [i64; 4], users: i64 }
impl Titled for Stats { const TITLE: &str = ": General Statistics"; }
async fn stats(v: Visitor) -> Result {
    let users = sqlx::query_scalar!(r#"SELECT COUNT(*) AS "n!: i64" FROM users"#).fetch_one(&v.ctx.app.db).await?;
    v.page(Stats { total: statistics::total(&v.ctx).await?, averages: statistics::averages(&v.ctx).await?, users }).await
}

#[derive(Template)]
#[template(path = "advertising/terms.html")]
struct Terms { site: String, body: String, place: String }
impl Titled for Terms { const TITLE: &str = ": Terms and Conditions"; }
async fn terms(v: Visitor) -> Result {
    let r = sqlx::query!("SELECT body, country FROM ad_terms").fetch_one(&v.ctx.app.db).await?;
    let (site, today) = (v.ctx.settings.site_name.clone(), chrono::Utc::now());
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let body = r.body.replace("[sitename]", &esc(&site)).replace("[country]", &esc(&r.country));
    let place = format!("{}{}{} {}", r.country, if r.country.is_empty() { "" } else { ", " }, month_name(today.month()), today.year());
    v.page(Terms { site, body, place }).await
}

// ---- pages of a client

#[derive(Template)]
#[template(path = "advertising/login.html")]
struct Login;
impl Titled for Login { const TITLE: &str = ": Advertising System"; }
#[derive(Template)]
#[template(path = "advertising/say.html")]
struct Say { bold: bool, text: &'static str, more: String, back: &'static str }
impl Titled for Say { const TITLE: &str = ": Advertising System"; }
#[derive(Template)]
#[template(path = "advertising/home.html")]
struct Home { name: String, active: Vec<Banner>, inactive: Vec<Banner> }
impl Titled for Home { const TITLE: &str = " Advertising System"; const HOME: bool = true; }
#[derive(Template)]
#[template(path = "advertising/banner.html")]
struct View { b: Banner }
impl Titled for View { const TITLE: &str = " Advertising System"; }

async fn client(v: Visitor) -> Result {
    let Some(c) = &v.client else { return v.page(Login).await };
    let (active, inactive) = banners!("WHERE client_id = ? ORDER BY id", c.id).fetch_all(&v.ctx.app.db).await?.into_iter().partition(|b| b.active);
    v.page(Home { name: c.name.clone(), active, inactive }).await
}
async fn login(v: Visitor, form: Fields) -> Result {
    let (ctx, db, name) = (&v.ctx, &v.ctx.app.db, form.get("login"));
    let limiter = &ctx.app.limiter;
    if limiter.blocked(&ctx.ip) { return v.say(StatusCode::TOO_MANY_REQUESTS, "Too many failed attempts. Please try again in 15 minutes.", String::new()).await }
    let account = sqlx::query!(r#"SELECT id AS "id!", password_hash FROM ad_clients WHERE login = ?"#, name).fetch_optional(db).await?.map(|c| (c.id, c.password_hash));
    let Some(id) = auth::verify(account, form.raw("pass")).await? else {
        limiter.hit(&ctx.ip);
        return Ok((StatusCode::UNAUTHORIZED, v.page(Say { bold: false, text: "Login Incorrect!!!", more: String::new(), back: "/advertising/client" }).await?).into_response());
    };
    limiter.clear(&ctx.ip);
    let token = random_text(43)?;
    let (hash, now) = (token_hash(&token), now());
    let expires = now + SESSION_LIFE;
    sqlx::query!("DELETE FROM ad_sessions WHERE expires_at <= ?", now).execute(db).await?;
    sqlx::query!("INSERT INTO ad_sessions (token_hash, client_id, expires_at) VALUES (?, ?, ?)", hash, id, expires).execute(db).await?;
    Ok(([(header::SET_COOKIE, ctx.named_cookie(COOKIE, Some(&token), SESSION_LIFE))], web::go("/advertising/client")?).into_response())
}
async fn logout(v: Visitor) -> Result {
    if let Some(token) = &v.token {
        let hash = token_hash(token);
        sqlx::query!("DELETE FROM ad_sessions WHERE token_hash = ?", hash).execute(&v.ctx.app.db).await?;
    }
    Ok(([(header::SET_COOKIE, v.ctx.named_cookie(COOKIE, None, 0))], web::go("/advertising/client")?).into_response())
}

/// A banner of the client who is signed in.
async fn own<'a>(v: &'a Visitor, id: i64, refusal: &'static str) -> Result<(&'a Client, Banner)> {
    let Some(c) = &v.client else { return Err(web::go("/advertising/client")?.into()) };
    match banners!("WHERE id = ? AND client_id = ?", id, c.id).fetch_optional(&v.ctx.app.db).await? {
        Some(b) => Ok((c, b)),
        None => Err(v.say(StatusCode::NOT_FOUND, "Error:", t(refusal)).await?.into()),
    }
}
async fn view(v: Visitor, Path(id): Path<i64>) -> Result {
    let (_, b) = own(&v, id, "The banner you're trying to view isn't assigned to your account.").await?;
    v.page(View { b }).await
}
async fn report(v: Visitor, Path(id): Path<i64>) -> Result {
    let (c, b) = own(&v, id, "The selected function isn't allowed.").await?;
    if c.email.is_empty() {
        return v.say(StatusCode::OK, "Statistics for the selected Banner can't be send because there isn't an email associated with it. Please contact the Administrator", String::new()).await;
    }
    let (app, site) = (&v.ctx.app, &v.ctx.settings.site_name);
    if app.mail_limiter.blocked(&v.ctx.ip) { return v.say(StatusCode::TOO_MANY_REQUESTS, "Too many attempts. Please try again later.", String::new()).await }
    app.mail_limiter.hit(&v.ctx.ip);
    let clicks = if b.code.is_some() { ["N/A".into(), "N/A".into()] } else { [b.clicks.to_string(), format!("{}%", b.percent())] };
    let mut lines = vec![("Client Name", c.name.clone()), ("Banner ID", b.id.to_string()), ("Banner Name", b.name.clone())];
    if b.code.is_none() { lines.extend([("Banner Image", b.image_url.clone()), ("Banner URL", b.click_url.clone())]) }
    let [clicks, share] = clicks;
    lines.extend([("Impressions Purchased", b.total()), ("Impressions Made", b.made.to_string()), ("Impressions Left", b.left()), ("Clicks Received", clicks), ("Clicks Percent", share)]);
    let lines: String = lines.into_iter().map(|(label, value)| format!("{}: {value}\n", t(label))).collect();
    let text = format!("{} {site}:\n\n{lines}\n{}: {}\n", t("Following are the complete stats for your advertising investment at"), t("Report Generated on"), php_date(now(), "F jS Y, h:iA", 0));
    app.mail(&c.email, format!("{} {site}", t("Your Banner Statistics at")), text);
    v.say(StatusCode::OK, "Statistics for your Ad Banner has been sent by email at:", c.email.clone()).await
}
