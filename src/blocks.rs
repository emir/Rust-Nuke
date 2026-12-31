//! Side and center blocks: which ones a visitor sees, and what the built-in ones show.
use crate::{ctx::Ctx, db::now, error::Result, i18n::{self, filters, t}, modules::{self, Audience}};
use askama::Template;

/// Built-in blocks an administrator can place.
pub const FILES: &[(&str, &str)] =
    &[("languages", "Languages"), ("login", "Login"), ("modules", "Modules"), ("search", "Search"), ("user_info", "User Info"), ("online", "Who's Online")];

#[derive(Clone, Debug)]
pub struct Block {
    pub id: i64,
    pub kind: String,
    pub file: String,
    pub title: String,
    pub content: String,
    pub url: String,
    pub position: String,
    pub weight: i64,
    pub active: bool,
    pub audience: String,
    pub subscribers: bool,
    pub refresh: i64,
    pub expires_at: Option<i64>,
    pub expire_delete: bool,
}

/// A block ready to be put on the page. `html` is `None` when there is nothing to show.
pub struct Shown {
    pub title: String,
    pub position: String,
    pub class: &'static str,
    pub html: Option<String>,
}

pub async fn all(ctx: &Ctx) -> Result<Vec<Block>> {
    Ok(sqlx::query_as!(Block,
        r#"SELECT id, kind, file, title, content, url, position, weight, active, audience, subscribers, refresh, expires_at, expire_delete
           FROM blocks ORDER BY CASE position WHEN 'left' THEN 1 WHEN 'up' THEN 2 WHEN 'down' THEN 3 ELSE 4 END, weight, id"#
    ).fetch_all(&ctx.app.db).await?)
}

pub async fn find(ctx: &Ctx, id: i64) -> Result<Option<Block>> {
    Ok(all(ctx).await?.into_iter().find(|b| b.id == id))
}

pub async fn for_page(ctx: &Ctx, home: bool) -> Result<Vec<Shown>> {
    let mut shown = Vec::new();
    for b in all(ctx).await? {
        if !b.active || !(home || b.position == "left") || b.expires_at.is_some_and(|t| t <= now()) { continue }
        if !Audience::parse(&b.audience).allows(ctx) || (ctx.subscriber && !b.subscribers) { continue }
        let s = show(ctx, &b).await?;
        // Built-in blocks hide themselves when they have nothing to say; for others that is worth telling.
        if s.html.is_some() || !matches!(b.kind.as_str(), "system" | "file") { shown.push(s) }
    }
    Ok(shown)
}

#[derive(Template)]
#[template(path = "blocks/modules.html")]
struct ModulesBlock { menu: Vec<(String, String)>, admin: bool, hidden: Vec<(String, String)>, inactive: Vec<(String, String)> }
#[derive(Template)]
#[template(path = "blocks/admin.html")]
struct AdminBlock;
#[derive(Template)]
#[template(path = "blocks/online.html")]
struct OnlineBlock<'a> { guests: i64, members: i64, user: Option<&'a str>, anonymous: &'a str }
#[derive(Template)]
#[template(path = "blocks/languages.html")]
struct LanguagesBlock { languages: Vec<String>, current: String, flags: bool }
#[derive(Template)]
#[template(path = "blocks/login.html")]
struct LoginBlock;
#[derive(Template)]
#[template(path = "blocks/search.html")]
struct SearchBlock;
#[derive(Template)]
#[template(path = "blocks/user_info.html")]
struct UserInfoBlock<'a> { user: Option<&'a str>, anonymous: &'a str, latest: Option<String>, today: i64, yesterday: i64, overall: i64, online: Online, names: Vec<String> }

pub struct Online { pub guests: i64, pub members: i64 }

/// Visitors of the last hour.
pub async fn online(ctx: &Ctx) -> Result<Online> {
    let since = now() - 3600;
    let r = sqlx::query!(
        r#"SELECT COUNT(*) AS "total!: i64", COUNT(user_id) AS "members!: i64" FROM online WHERE last_seen > ?"#, since
    ).fetch_one(&ctx.app.db).await?;
    Ok(Online { guests: r.total - r.members, members: r.members })
}

/// Accounts created today and yesterday (UTC).
pub async fn new_members(ctx: &Ctx) -> Result<(i64, i64)> {
    let today = now() / 86400 * 86400;
    let yesterday = today - 86400;
    let r = sqlx::query!(
        r#"SELECT COUNT(CASE WHEN created_at >= ? THEN 1 END) AS "today!: i64",
                  COUNT(CASE WHEN created_at < ? THEN 1 END) AS "yesterday!: i64" FROM users WHERE created_at >= ?"#, today, today, yesterday
    ).fetch_one(&ctx.app.db).await?;
    Ok((r.today, r.yesterday))
}

async fn modules_block(ctx: &Ctx) -> Result<String> {
    let rows = sqlx::query!("SELECT name, title, active, audience, in_menu FROM modules ORDER BY title COLLATE NOCASE").fetch_all(&ctx.app.db).await?;
    let mut b = ModulesBlock { menu: vec![], admin: ctx.admin.is_some(), hidden: vec![], inactive: vec![] };
    for r in rows {
        let Some(m) = modules::by_name(&r.name) else { continue };
        if r.name == ctx.settings.home_module { continue } // the Home link stands for it
        let link = (format!("/{}", m.path), r.title);
        if !r.active { b.inactive.push(link) }
        else if !r.in_menu { b.hidden.push(link) }
        else if r.audience != "admins" || b.admin { b.menu.push(link) }
    }
    Ok(b.render()?)
}

pub async fn show(ctx: &Ctx, b: &Block) -> Result<Shown> {
    let mut title = t(&b.title);
    let user = ctx.user.as_ref().map(|u| u.username.as_str());
    let (mut class, mut html) = ("p-0.5 break-words", None);
    match (b.kind.as_str(), b.file.as_str()) {
        ("html" | "rss", _) => html = Some(b.content.clone()).filter(|c| !c.trim().is_empty()),
        (_, "modules") => { class = ""; html = Some(modules_block(ctx).await?) }
        (_, "admin") => { class = ""; html = Some(AdminBlock.render()?) }
        (_, "userbox") => if let Some(u) = &ctx.user {
            title = t("Menu for {name}").replace("{name}", &u.username);
            html = u.custom_box.clone().filter(|c| !c.is_empty());
        },
        (_, "online") => {
            class = "text-center p-1";
            let Online { guests, members } = online(ctx).await?;
            html = Some(OnlineBlock { guests, members, user, anonymous: &ctx.settings.anonymous }.render()?);
        }
        (_, "languages") => {
            class = "text-center p-1";
            let languages = i18n::languages();
            if ctx.settings.multilingual && languages.len() > 1 {
                html = Some(LanguagesBlock { languages, current: ctx.settings.language.clone(), flags: ctx.settings.use_flags }.render()?);
            }
        }
        (_, "login") => if user.is_none() { class = ""; html = Some(LoginBlock.render()?) },
        (_, "search") => html = Some(SearchBlock.render()?),
        (_, "user_info") => {
            let db = &ctx.app.db;
            let (today, yesterday) = new_members(ctx).await?;
            let latest = sqlx::query_scalar!("SELECT username FROM users ORDER BY id DESC LIMIT 1").fetch_optional(db).await?;
            let overall = sqlx::query_scalar!(r#"SELECT COUNT(*) AS "n!: i64" FROM users"#).fetch_one(db).await?;
            let since = now() - 3600;
            let names = sqlx::query_scalar!(
                "SELECT u.username FROM online o JOIN users u ON u.id = o.user_id WHERE o.last_seen > ? ORDER BY u.username LIMIT 50", since
            ).fetch_all(db).await?;
            let block = UserInfoBlock { user, anonymous: &ctx.settings.anonymous, latest, today, yesterday, overall, online: online(ctx).await?, names };
            html = Some(block.render()?);
        }
        _ => {}
    }
    Ok(Shown { title, position: b.position.clone(), class, html })
}

// ---- RSS blocks

#[derive(Template)]
#[template(path = "blocks/rss.html")]
struct RssBlock { items: Vec<(String, String)>, site: Option<String> }

/// Fetches a feed and turns it into block HTML. Every text is escaped; only http(s) links are kept.
pub async fn fetch_feed(http: &reqwest::Client, url: &str) -> std::result::Result<String, Box<dyn std::error::Error + Send + Sync>> {
    const MAX: usize = 2 << 20;
    if !web_url(url) { return Err("not an http(s) address".into()) }
    let mut answer = http.get(url).send().await?.error_for_status()?;
    let mut body = Vec::new();
    while let Some(chunk) = answer.chunk().await? {
        body.extend_from_slice(&chunk);
        if body.len() > MAX { return Err("the feed is too large".into()) }
    }
    let feed = feed_rs::parser::parse(body.as_slice())?;
    let link = |links: &[feed_rs::model::Link]| links.iter().map(|l| l.href.clone()).find(|l| web_url(l));
    let items: Vec<_> = feed.entries.iter().filter_map(|e| Some((link(&e.links)?, e.title.as_ref()?.content.clone()))).take(10).collect();
    if items.is_empty() { return Err("the feed has no entries".into()) }
    Ok(RssBlock { items, site: link(&feed.links) }.render()?)
}

pub fn web_url(url: &str) -> bool { url.starts_with("http://") || url.starts_with("https://") }

/// Background work: expired blocks, old sessions, feeds that are due.
pub async fn upkeep(app: &crate::App) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let (db, now) = (&app.db, now());
    sqlx::query!("DELETE FROM blocks WHERE expires_at <= ? AND expire_delete", now).execute(db).await?;
    sqlx::query!("UPDATE blocks SET active = 0, expires_at = NULL WHERE expires_at <= ?", now).execute(db).await?;
    sqlx::query!("UPDATE messages SET active = 0 WHERE active AND lifetime > 0 AND created_at + lifetime <= ?", now).execute(db).await?;
    let (hour, life) = (now - 3600, now - crate::auth::SESSION_LIFE);
    sqlx::query!("DELETE FROM online WHERE last_seen < ?", hour).execute(db).await?;
    sqlx::query!("DELETE FROM sessions WHERE last_seen < ?", life).execute(db).await?;
    let due = sqlx::query!("SELECT id, url FROM blocks WHERE kind = 'rss' AND active AND fetched_at + refresh <= ?", now).fetch_all(db).await?;
    for b in due {
        // A failing feed keeps its last headlines and is tried again at the next refresh.
        match fetch_feed(&app.http, &b.url).await {
            Ok(html) => { sqlx::query!("UPDATE blocks SET content = ?, fetched_at = ? WHERE id = ? AND url = ?", html, now, b.id, b.url).execute(db).await?; }
            Err(e) => {
                tracing::warn!("feed {}: {e}", b.url);
                sqlx::query!("UPDATE blocks SET fetched_at = ? WHERE id = ?", now, b.id).execute(db).await?;
            }
        }
    }
    Ok(())
}
