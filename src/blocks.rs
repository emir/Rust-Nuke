//! Side and center blocks: which ones a visitor sees, and what the built-in ones show.
use crate::{ctx::Ctx, db::now, error::Result, i18n::{self, filters, t}, members, modules::{self, Audience}, news::{Story, stories}};
use askama::Template;
use std::net::IpAddr;

/// Built-in blocks an administrator can place.
pub const FILES: &[(&str, &str)] = &[
    ("big_story", "Today's Big Story"), ("categories", "Categories Menu"), ("last_articles", "Last 5 Articles"), ("old_articles", "Past Articles"),
    ("random_headlines", "Random Headlines"), ("survey", "Survey"), ("forums", "Forums"), ("top10_downloads", "Top 10 Downloads"), ("top10_links", "Top 10 Links"),
    ("reviews", "Reviews"), ("content", "Content"), ("encyclopedia", "Encyclopedia"),
    ("languages", "Languages"), ("login", "Login"), ("modules", "Modules"), ("search", "Search"), ("user_info", "User Info"), ("online", "Who's Online"),
    ("advertising", "Advertising"), ("total_hits", "Total Hits"),
];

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
struct OnlineBlock<'a> { guests: i64, members: i64, user: Option<&'a str>, anonymous: &'a str, mail: (i64, i64) }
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
#[template(path = "blocks/total_hits.html")]
struct TotalHitsBlock<'a> { total: i64, since: &'a str }
#[derive(Template)]
#[template(path = "blocks/user_info.html")]
struct UserInfoBlock<'a> { user: Option<&'a str>, anonymous: &'a str, latest: Option<String>, today: i64, yesterday: i64, overall: i64, online: Online, names: Vec<String>, mail: (i64, i64) }

#[derive(Template)]
#[template(path = "blocks/big_story.html")]
struct BigStoryBlock { story: Option<Story> }
#[derive(Template)]
#[template(path = "blocks/last_articles.html")]
struct LastArticlesBlock { stories: Vec<Story> }
#[derive(Template)]
#[template(path = "blocks/old_articles.html")]
struct OldArticlesBlock { days: Vec<(String, Vec<Story>)>, comments: bool }
#[derive(Template)]
#[template(path = "blocks/categories.html")]
struct CategoriesBlock { categories: Vec<(i64, String)>, current: i64 }
#[derive(Template)]
#[template(path = "blocks/random_headlines.html")]
struct HeadlinesBlock { stories: Vec<Story> }

/// The Login block for pages that do not have the right side, if it is switched on there and the visitor needs it.
pub async fn login_box(ctx: &Ctx) -> Result<Option<String>> {
    if ctx.user.is_some() { return Ok(None) }
    let on = sqlx::query_scalar!(r#"SELECT EXISTS (SELECT 1 FROM blocks WHERE file = 'login' AND active AND position = 'right') AS "e!: bool""#).fetch_one(&ctx.app.db).await?;
    Ok(if on { Some(LoginBlock.render()?) } else { None })
}

pub struct Online { pub guests: i64, pub members: i64 }

/// Private messages in the visitor's inbox: unread and read.
async fn private_mail(ctx: &Ctx) -> Result<(i64, i64)> {
    let Some(user) = &ctx.user else { return Ok((0, 0)) };
    let n = sqlx::query!(
        r#"SELECT COALESCE(SUM(unread), 0) AS "unread!: i64", COUNT(*) AS "n!: i64" FROM private_messages WHERE owner_id = ? AND box = 'inbox'"#, user.id
    ).fetch_one(&ctx.app.db).await?;
    Ok((n.unread, n.n - n.unread))
}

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

#[derive(Template)]
#[template(path = "blocks/links.html")]
struct LinksBlock { links: Vec<(String, String)>, numbers: bool }
/// Address and title of each entry; nothing at all for an empty list.
fn links(links: Vec<(String, String)>, numbers: bool) -> Result<Option<String>> {
    Ok(if links.is_empty() { None } else { Some(LinksBlock { links, numbers }.render()?) })
}

pub async fn show(ctx: &Ctx, b: &Block) -> Result<Shown> {
    let mut title = t(&b.title);
    let user = ctx.user.as_ref().map(|u| u.username.as_str());
    let (mut class, mut html) = ("p-0.5 break-words", None);
    match (b.kind.as_str(), b.file.as_str()) {
        ("html", _) => html = Some(crate::advertising::fill(ctx, &b.content).await?).filter(|c| !c.trim().is_empty()),
        ("rss", _) => html = Some(b.content.clone()).filter(|c| !c.trim().is_empty()),
        (_, "advertising") => { class = "p-0.5 text-center"; html = crate::advertising::banner(ctx, crate::advertising::BLOCK).await? }
        (_, "total_hits") => { class = "p-0.5 text-center"; html = Some(TotalHitsBlock { total: crate::statistics::total(ctx).await?, since: &ctx.settings.start_date }.render()?) }
        (_, "modules") => { class = ""; html = Some(modules_block(ctx).await?) }
        (_, "admin") => { class = ""; html = Some(AdminBlock.render()?) }
        (_, "userbox") => if let Some(u) = &ctx.user {
            title = t("Menu for {name}").replace("{name}", &u.username);
            html = u.custom_box.as_deref().filter(|c| !c.is_empty()).map(members::clean_html);
        },
        (_, "online") => {
            class = "text-center p-1";
            let Online { guests, members } = online(ctx).await?;
            html = Some(OnlineBlock { guests, members, user, anonymous: &ctx.settings.anonymous, mail: private_mail(ctx).await? }.render()?);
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
                "SELECT u.username FROM online o JOIN users u ON u.id = o.user_id WHERE o.last_seen > ? AND NOT u.hide_online ORDER BY u.username LIMIT 50", since
            ).fetch_all(db).await?;
            let block = UserInfoBlock { user, anonymous: &ctx.settings.anonymous, latest, today, yesterday, overall, online: online(ctx).await?, names, mail: private_mail(ctx).await? };
            html = Some(block.render()?);
        }
        (_, "forums") => html = crate::forums::block(ctx).await?,
        (_, "survey") => if let Some(id) = crate::surveys::current(ctx).await? { html = crate::surveys::booth(ctx, id, false).await? },
        (_, "big_story") => {
            let today = now() / 86400 * 86400;
            let story = stories!("WHERE live AND published_at >= ? ORDER BY reads DESC, s.id DESC LIMIT 1", today).fetch_optional(&ctx.app.db).await?;
            html = Some(BigStoryBlock { story }.render()?);
        }
        (_, "last_articles") => {
            let stories = stories!("WHERE live ORDER BY published_at DESC, s.id DESC LIMIT 5").fetch_all(&ctx.app.db).await?;
            if !stories.is_empty() { html = Some(LastArticlesBlock { stories }.render()?) }
        }
        (_, "old_articles") => {
            // Continues where the list of news ends.
            let (skip, max) = (crate::news::page_size(ctx).await?, ctx.settings.old_num);
            let stories = stories!("WHERE live ORDER BY published_at DESC, s.id DESC LIMIT ? OFFSET ?", max, skip).fetch_all(&ctx.app.db).await?;
            let mut days: Vec<(String, Vec<Story>)> = vec![];
            for s in stories {
                let day = crate::text::day(s.published_at);
                match days.last_mut() { Some((d, list)) if *d == day => list.push(s), _ => days.push((day, vec![s])) }
            }
            if !days.is_empty() { html = Some(OldArticlesBlock { days, comments: ctx.settings.article_comm }.render()?) }
        }
        (_, "top10_downloads") => html = links(crate::catalog::top_ten(ctx, crate::catalog::Kind::Downloads).await?, true)?,
        (_, "top10_links") => html = links(crate::catalog::top_ten(ctx, crate::catalog::Kind::Links).await?, true)?,
        (_, "reviews") => {
            let list = sqlx::query!("SELECT id, title FROM reviews WHERE approved ORDER BY id DESC LIMIT 10").fetch_all(&ctx.app.db).await?;
            html = links(list.into_iter().map(|r| (format!("/reviews/{}", r.id), r.title)).collect(), false)?;
        }
        (_, "content") => {
            let list = sqlx::query!("SELECT id, title FROM pages WHERE active ORDER BY id").fetch_all(&ctx.app.db).await?;
            html = links(list.into_iter().map(|r| (format!("/content/{}", r.id), r.title)).collect(), false)?;
        }
        (_, "encyclopedia") => {
            let list = sqlx::query!("SELECT id, title FROM encyclopedias WHERE active ORDER BY id").fetch_all(&ctx.app.db).await?;
            html = links(list.into_iter().map(|r| (format!("/encyclopedia/{}", r.id), r.title)).collect(), false)?;
        }
        (_, "categories") => {
            let list = sqlx::query!("SELECT id, title FROM categories c WHERE EXISTS (SELECT 1 FROM stories WHERE category_id = c.id AND live) ORDER BY title").fetch_all(&ctx.app.db).await?;
            let current = ctx.path.strip_prefix("/news/category/").and_then(|id| id.parse().ok()).unwrap_or(0);
            if !list.is_empty() { html = Some(CategoriesBlock { categories: list.into_iter().map(|c| (c.id, c.title)).collect(), current }.render()?) }
        }
        (_, "random_headlines") => {
            let topic = sqlx::query_scalar!(r#"SELECT topic_id AS "id!" FROM (SELECT DISTINCT topic_id FROM stories WHERE live) ORDER BY RANDOM() LIMIT 1"#).fetch_optional(&ctx.app.db).await?;
            if let Some(id) = topic {
                let stories = stories!("WHERE live AND topic_id = ? ORDER BY published_at DESC, s.id DESC LIMIT 9", id).fetch_all(&ctx.app.db).await?;
                if !stories.is_empty() { html = Some(HeadlinesBlock { stories }.render()?) }
            }
        }
        _ => {}
    }
    Ok(Shown { title, position: b.position.clone(), class, html })
}

// ---- RSS blocks

#[derive(Template)]
#[template(path = "blocks/rss.html")]
struct RssBlock { items: Vec<(String, String)>, site: Option<String> }

pub struct Feed { pub items: Vec<(String, String)>, pub title: String, pub site: Option<String> }

/// Reads the first ten entries (link, title) of a feed. Only http(s) links are kept.
pub async fn read_feed(http: &reqwest::Client, url: &str) -> std::result::Result<Feed, Box<dyn std::error::Error + Send + Sync>> {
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
    Ok(Feed { items, title: feed.title.map(|t| t.content).unwrap_or_default(), site: link(&feed.links) })
}

/// A feed as block HTML. Every text is escaped.
pub async fn fetch_feed(http: &reqwest::Client, url: &str) -> std::result::Result<String, Box<dyn std::error::Error + Send + Sync>> {
    let feed = read_feed(http, url).await?;
    Ok(RssBlock { items: feed.items, site: feed.site }.render()?)
}

/// Is this an address on the public internet, and not this machine or the network around it?
fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, ..] = ip.octets();
            !(ip.is_private() || ip.is_loopback() || ip.is_link_local() || ip.is_documentation() || a == 0 || a >= 224
                || (a == 100 && b & 0xc0 == 64) || (a == 192 && b == 0) || (a == 198 && b & 0xfe == 18))
        }
        // 2000::/3 is what is handed out; 2001:0::/32 and 2002::/16 can wrap a private IPv4 address.
        IpAddr::V6(ip) => ip.segments()[0] & 0xe000 == 0x2000 && ip.segments()[0] != 0x2002 && ip.segments()[..2] != [0x2001, 0],
    }
}
fn public_url(url: &reqwest::Url) -> bool {
    let host = url.host_str().unwrap_or("").trim_matches(['[', ']']);
    host.parse::<IpAddr>().map_or(!host.is_empty(), public_ip)
}

struct PublicDns;
impl reqwest::dns::Resolve for PublicDns {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        Box::pin(async move {
            let found: Vec<_> = tokio::net::lookup_host((name.as_str(), 0)).await?.filter(|a| public_ip(a.ip())).collect();
            if found.is_empty() { return Err("not a public address".into()) }
            Ok(Box::new(found.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

/// Reads feeds members asked for, without letting them reach into the server's own network.
pub fn public_client() -> reqwest::Result<reqwest::Client> {
    let redirects = reqwest::redirect::Policy::custom(|next| {
        if next.previous().len() < 5 && public_url(next.url()) { next.follow() } else { next.stop() }
    });
    reqwest::Client::builder().user_agent("Rust-Nuke").timeout(std::time::Duration::from_secs(10))
        .no_proxy().dns_resolver(PublicDns).redirect(redirects).build()
}
pub async fn read_public_feed(http: &reqwest::Client, url: &str) -> std::result::Result<Feed, Box<dyn std::error::Error + Send + Sync>> {
    if !public_url(&url.parse()?) { return Err("not a public address".into()) }
    read_feed(http, url).await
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
    sqlx::query!("DELETE FROM ad_sessions WHERE expires_at <= ?", now).execute(db).await?;
    let (day, minutes) = (now - 86400, now - 600);
    sqlx::query!("DELETE FROM pending_users WHERE created_at < ?", day).execute(db).await?;
    sqlx::query!("DELETE FROM broadcasts WHERE created_at < ?", minutes).execute(db).await?;
    members::end_subscriptions(app).await?;
    crate::news::publish_due(app).await?;
    crate::forums::upkeep(app).await?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_public_addresses() {
        for bad in ["127.0.0.1", "10.1.2.3", "172.16.0.1", "192.168.1.1", "169.254.169.254", "100.64.0.1", "0.0.0.0", "255.255.255.255", "::1", "::ffff:127.0.0.1", "fd00::1", "fe80::1", "2002:7f00:1::"] {
            assert!(!public_ip(bad.parse().unwrap()), "{bad}");
        }
        for good in ["1.1.1.1", "93.184.216.34", "2606:4700::1111"] { assert!(public_ip(good.parse().unwrap()), "{good}") }
        for bad in ["http://127.0.0.1/", "http://[::1]/", "http://2130706433/", "http://0x7f.1/"] {
            assert!(!public_url(&bad.parse().unwrap()), "{bad}");
        }
    }
}
