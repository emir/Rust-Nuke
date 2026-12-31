//! The forums: what every page needs, the index and the list of topics.
pub mod bbcode;
pub mod groups;
pub mod memberlist;
mod moderate;
pub mod people;
pub mod posting;
pub mod rights;
mod search;
mod topic;
pub use topic::Contact;

use crate::{
    ctx::Ctx, db::{self, Tx, now}, error::Result, i18n::{filters, t}, members::Member, text::php_date, web::{self, path_part},
};
use askama::Template;
use axum::{Router, extract::{Path, Query}, http::StatusCode, response::{IntoResponse, Redirect, Response}, routing::{get, post}};
use bbcode::{Format, Smiley, Word, censor, esc};
use rights::{Access, Act};
use std::collections::HashMap;

pub const MODULE: &str = "Forums";
const DAY: i64 = 86400;
/// Pages opened within so many seconds belong to one visit.
const VISIT: i64 = 3600;
pub const ONLINE: i64 = 300;

pub fn router() -> Router {
    Router::new()
        .route("/forums", get(index))
        .route("/forums/category/{id}", get(category))
        .route("/forums/mark", post(mark_all))
        .route("/forums/jump", get(jump))
        .route("/forums/{id}", get(forum))
        .route("/forums/{id}/mark", post(mark))
        .merge(topic::router())
        .merge(posting::router())
        .merge(memberlist::router())
        .merge(moderate::router())
        .merge(search::router())
        .merge(groups::router())
        .merge(people::router())
}

#[derive(Clone, Debug)]
pub struct Forum {
    pub id: i64,
    pub category_id: i64,
    pub category: String,
    pub name: String,
    pub description: String,
    pub locked: bool,
    pub levels: String,
}

/// All forums in the order they are shown.
pub async fn all_forums(db: &sqlx::SqlitePool) -> Result<Vec<Forum>> {
    Ok(sqlx::query_as!(Forum,
        "SELECT f.id, category_id, c.title AS category, f.name, f.description, f.locked, f.levels
         FROM forums f JOIN forum_categories c ON c.id = f.category_id ORDER BY c.position, c.id, f.position, f.id"
    ).fetch_all(db).await?)
}

pub struct Rank { pub id: i64, pub title: String, pub min_posts: i64, pub special: bool, pub image: String }
impl Rank { pub fn url(&self) -> String { image_url("ranks", &self.image) } }
pub async fn ranks(db: &sqlx::SqlitePool) -> Result<Vec<Rank>> {
    Ok(sqlx::query_as!(Rank, "SELECT id, title, min_posts, special, image FROM forum_ranks ORDER BY special DESC, min_posts, title").fetch_all(db).await?)
}
/// The rank given by an administrator, or else the one reached by writing.
pub fn rank_of(ranks: &[Rank], given: Option<i64>, posts: i64) -> Option<&Rank> {
    ranks.iter().find(|r| r.special && Some(r.id) == given).or_else(|| ranks.iter().filter(|r| !r.special && r.min_posts <= posts).max_by_key(|r| r.min_posts))
}

pub fn image_url(folder: &str, image: &str) -> String {
    match image.strip_prefix("upload:") {
        Some(id) => format!("/forums/image/{id}"),
        None if image.is_empty() => String::new(),
        None => format!("/static/modules/Forums/images/{folder}/{image}"),
    }
}

pub async fn words(db: &sqlx::SqlitePool) -> Result<Vec<Word>> {
    let rows = sqlx::query!("SELECT word, replacement FROM forum_words").fetch_all(db).await?;
    Ok(rows.iter().filter_map(|w| Word::new(&w.word, &w.replacement)).collect())
}

/// `*` in a name, address or IP stands for anything.
pub fn matches(pattern: &str, text: &str) -> bool {
    let (pattern, text) = (pattern.to_lowercase(), text.to_lowercase());
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or("");
    let Some(mut rest) = text.strip_prefix(first) else { return false };
    let parts: Vec<_> = parts.collect();
    let Some((last, middle)) = parts.split_last() else { return rest.is_empty() };
    for part in middle {
        let Some(i) = rest.find(part) else { return false };
        rest = &rest[i + part.len()..];
    }
    rest.ends_with(last)
}

/// May somebody register with this name and address? Rules of the forum administration.
pub async fn refused_account(db: &sqlx::SqlitePool, name: &str, email: &str) -> Result<Option<String>> {
    let names = sqlx::query_scalar!("SELECT name FROM forum_disallowed").fetch_all(db).await?;
    if names.iter().any(|n| matches(n, name)) || words(db).await?.iter().any(|w| w.found(name)) { return Ok(Some(t("ERROR: This Name is Reserved"))) }
    let emails = sqlx::query_scalar!(r#"SELECT email AS "email!" FROM forum_bans WHERE email IS NOT NULL"#).fetch_all(db).await?;
    Ok(emails.iter().any(|e| matches(e, email)).then(|| t("This email address has been banned")))
}

/// A member's name as a link, a guest's as text.
pub fn who(id: Option<i64>, name: &str) -> String {
    let name = if name.is_empty() { t("Guest") } else { name.to_owned() };
    if id.is_some() { format!("<a href=\"{}\">{}</a>", profile(&name), esc(&name)) } else { esc(&name) }
}
pub fn profile(name: &str) -> String { format!("/forums/user/{}", path_part(name)) }

pub fn page_count(total: i64, size: i64) -> i64 { ((total + size - 1) / size).max(1) }
/// "Goto page 1, 2, 3 ... 9 Next". `url` ends where the number goes.
pub fn pages(total: i64, size: i64, page: i64, url: &str) -> String {
    let count = page_count(total, size);
    if count == 1 { return String::new() }
    let link = |n: i64, text: &str| format!("<a href=\"{}{n}\">{text}</a>", esc(url));
    let mut out = format!("{} ", t("Goto page"));
    if page > 1 { out += &format!("{}&nbsp;&nbsp;", link(page - 1, &t("Previous"))) }
    let mut last = 0;
    for n in (1..=count).filter(|n| *n <= 3 || *n > count - 3 || (n - page).abs() <= 1) {
        if last > 0 { out += if n == last + 1 { ", " } else { " ... " } }
        out += &if n == page { format!("<b>{n}</b>") } else { link(n, &n.to_string()) };
        last = n;
    }
    if page < count { out += &format!("&nbsp;&nbsp;{}", link(page + 1, &t("Next"))) }
    out
}
/// "Page 1 of 3"
pub fn page_of(total: i64, size: i64, page: i64) -> String {
    t("Page {n} of {all}").replace("{n}", &format!("<b>{page}</b>")).replace("{all}", &format!("<b>{}</b>", page_count(total, size)))
}

pub type Q = Query<HashMap<String, String>>;
pub fn number(q: &HashMap<String, String>, name: &str) -> i64 { q.get(name).and_then(|n| n.parse().ok()).unwrap_or(0) }
/// The page asked for, within what exists.
pub fn page(q: &HashMap<String, String>, total: i64, size: i64) -> i64 { number(q, "page").clamp(1, page_count(total, size)) }

pub const PERIODS: [(i64, &str); 8] =
    [(0, "All"), (1, "1 Day"), (7, "7 Days"), (14, "2 Weeks"), (30, "1 Month"), (90, "3 Months"), (180, "6 Months"), (364, "1 Year")];
/// The chosen period and since when.
pub fn period(q: &HashMap<String, String>) -> (i64, i64) {
    let days = number(q, "days");
    if PERIODS.iter().any(|p| p.0 == days) && days > 0 { (days, now() - days * DAY) } else { (0, 0) }
}

/// A forum page being answered: the visitor and what they may do.
pub struct Board {
    pub ctx: Ctx,
    pub me: Option<Member>,
    /// Administrator of the forums, with the administration unlocked.
    pub admin: bool,
    pub forums: Vec<Forum>,
    pub access: HashMap<i64, Access>,
    pub unread: i64,
    /// When the last visit ended.
    pub last_visit: i64,
    /// Posts up to here count as read.
    read_to: i64,
    popup: bool,
    /// Private messages belong to the account and have its menu.
    account: bool,
    zone: i64,
    format: String,
    words: Vec<Word>,
    smilies: Vec<Smiley>,
}

#[derive(Template)]
#[template(path = "forums/frame.html")]
struct Frame<'a> { user: Option<&'a str>, unread: i64, popup: bool, account: bool, body: String }
#[derive(Template)]
#[template(path = "forums/message.html")]
struct Message<'a> { site: &'a str, title: &'a str, text: String }
#[derive(Template)]
#[template(path = "forums/login.html")]
struct Login<'a> { site: &'a str, next: &'a str }
#[derive(Template)]
#[template(path = "forums/confirm.html")]
struct Confirm<'a> { site: &'a str, text: String, action: String, fields: Vec<(&'a str, String)>, back: String }

impl Board {
    /// Every forum page starts here. `place` is shown in "Who is Online".
    pub async fn open(ctx: Ctx, place: &str, forum: Option<i64>) -> Result<Self> {
        web::enter(&ctx, MODULE).await?;
        let b = Self::load(ctx, place, forum).await?;
        if b.ctx.settings.forum_closed && !b.admin {
            return Err(b.stop(StatusCode::SERVICE_UNAVAILABLE, t("Sorry but this board is currently unavailable, please try again later")).await);
        }
        Ok(b)
    }

    /// The same without asking whether the forums are open: private messages work without them.
    pub async fn load(ctx: Ctx, place: &str, forum: Option<i64>) -> Result<Self> {
        let db = &ctx.app.db;
        let me = match &ctx.user { Some(u) => Member::load(db, u.id).await?, None => None };
        let admin = ctx.manages(MODULE);
        let (now, visitor) = (now(), ctx.visitor());
        let mut b = Self {
            admin, forums: all_forums(db).await?, access: HashMap::new(), unread: 0, last_visit: 0, read_to: now, popup: false, account: place == "messages" && me.is_some(),
            zone: me.as_ref().map_or(ctx.settings.forum_zone, |m| m.timezone),
            format: me.as_ref().map(|m| m.date_format.clone()).filter(|f| !f.trim().is_empty()).unwrap_or_else(|| ctx.settings.forum_date.clone()),
            words: words(db).await?,
            smilies: sqlx::query!("SELECT code, image, emotion FROM forum_smilies ORDER BY id").fetch_all(db).await?
                .into_iter().map(|s| Smiley { url: image_url("smiles", &s.image), code: s.code, emotion: s.emotion }).collect(),
            me, ctx: ctx.clone(),
        };
        let id = b.id();
        if !admin {
            let bans = sqlx::query!("SELECT user_id, ip FROM forum_bans WHERE user_id = ? OR ip IS NOT NULL", id).fetch_all(db).await?;
            if bans.iter().any(|x| x.user_id.is_some() || x.ip.as_deref().is_some_and(|ip| matches(ip, &ctx.ip))) {
                let text = t("You have been banned from this forum<br>Please contact the webmaster or board administrator for more information");
                return Err(b.stop(StatusCode::FORBIDDEN, text).await);
            }
        }
        let (recent, visit) = (now - 60, now - VISIT);
        sqlx::query!(
            "UPDATE online SET forum_seen = ?1, forum_place = ?2, forum_id = ?3, forum_ip = ?6, forum_from = CASE WHEN forum_seen < ?7 THEN ?1 ELSE forum_from END
             WHERE visitor = ?4 AND (forum_seen < ?5 OR forum_place <> ?2 OR forum_id IS NOT ?3)", now, place, forum, visitor, recent, ctx.ip, visit
        ).execute(db).await?;
        let Some(id) = id else { return Ok(b) };
        b.access = rights::of_member(db, id).await?;
        let u = sqlx::query!(
            r#"SELECT forum_seen, forum_visit, max(forum_read, created_at) AS "read_to!: i64",
                 (SELECT COUNT(*) FROM private_messages WHERE owner_id = u.id AND box = 'inbox' AND unread) AS "unread!: i64",
                 popup_pm AND EXISTS (SELECT 1 FROM private_messages WHERE owner_id = u.id AND box = 'inbox' AND unread AND NOT announced) AS "popup!: bool"
               FROM users u WHERE id = ?"#, id
        ).fetch_one(db).await?;
        (b.unread, b.read_to, b.last_visit, b.popup) = (u.unread, u.read_to, u.forum_visit, u.popup && place != "popup");
        if u.forum_seen < now - VISIT { b.last_visit = u.forum_seen }
        if u.forum_seen < recent {
            sqlx::query!("UPDATE users SET forum_seen = ?, forum_visit = ? WHERE id = ?", now, b.last_visit, id).execute(db).await?;
        }
        if b.popup { sqlx::query!("UPDATE private_messages SET announced = 1 WHERE owner_id = ? AND NOT announced", id).execute(db).await?; }
        Ok(b)
    }

    pub fn id(&self) -> Option<i64> { self.me.as_ref().map(|m| m.id) }
    pub fn db(&self) -> &sqlx::SqlitePool { &self.ctx.app.db }
    pub fn site(&self) -> &str { &self.ctx.settings.site_name }

    // ---- rights

    fn access(&self, f: &Forum) -> Access { self.access.get(&f.id).copied().unwrap_or_default() }
    pub fn may(&self, f: &Forum, act: Act) -> bool { rights::allows(&f.levels, act, self.me.is_some(), self.access(f), self.admin) }
    pub fn moderates(&self, f: &Forum) -> bool { self.admin || self.access(f).moderator }
    /// A forum the visitor may know about.
    pub async fn forum(&self, id: i64) -> Result<&Forum> {
        match self.forums.iter().find(|f| f.id == id && self.may(f, Act::View)) {
            Some(f) => Ok(f),
            None => Err(self.stop(StatusCode::NOT_FOUND, t("The forum you selected does not exist")).await),
        }
    }
    /// Continues only if the visitor may do this. Guests are asked to sign in.
    pub async fn need(&self, f: &Forum, act: Act) -> Result<()> {
        if self.may(f, act) { return Ok(()) }
        if self.me.is_none() { return Err(self.login().await?.into()) }
        Err(self.stop(StatusCode::FORBIDDEN, rights::refusal(&f.levels, act)).await)
    }
    pub async fn need_moderator(&self, f: &Forum) -> Result<()> {
        if self.moderates(f) { return Ok(()) }
        if self.me.is_none() { return Err(self.login().await?.into()) }
        Err(self.stop(StatusCode::FORBIDDEN, t("You are not a moderator of this forum")).await)
    }
    /// The signed-in member; guests get the sign-in form.
    pub async fn member(&self) -> Result<&Member> {
        match &self.me { Some(m) => Ok(m), None => Err(self.login().await?.into()) }
    }
    /// Ids of the forums this visitor may read, as JSON for json_each().
    pub fn readable(&self) -> String {
        let ids: Vec<_> = self.forums.iter().filter(|f| self.may(f, Act::View) && self.may(f, Act::Read)).map(|f| f.id).collect();
        serde_json::to_string(&ids).expect("numbers")
    }

    // ---- pages

    pub fn wrap(&self, body: String) -> Result<String> {
        Ok(Frame { user: self.me.as_ref().map(|m| m.username.as_str()), unread: self.unread, popup: self.popup, account: self.account, body }.render()?)
    }
    pub async fn page(&self, title: &str, body: impl Template) -> Result { self.ctx.html(title, &self.wrap(body.render()?)?).await }
    /// A page of its own, without the site around it.
    pub fn popup(&self, title: &str, body: impl Template) -> Result { popup(title, body) }

    /// A short text. Links: "Click %Here% to return to the forum" and where to.
    pub async fn say(&self, mut text: String, links: &[(&str, String)]) -> Result {
        for (label, url) in links {
            let label = t(label);
            let mut parts = label.split('%');
            let mut next = || parts.next().unwrap_or("").to_owned();
            text += &format!("<br><br>{}<a href=\"{}\">{}</a>{}", next(), esc(url), next(), next());
        }
        self.page(&t("Information"), Message { site: self.site(), title: &t("Information"), text }).await
    }
    /// Ends the request with a message.
    pub async fn stop(&self, status: StatusCode, text: String) -> crate::error::AppError {
        match self.say(text, &[]).await { Ok(page) => (status, page).into_response().into(), Err(e) => e }
    }
    pub async fn login(&self) -> Result {
        let page = self.page(&t("Login"), Login { site: self.site(), next: &self.ctx.path }).await?;
        Ok((StatusCode::UNAUTHORIZED, page).into_response())
    }
    /// Asks before `fields` are sent to `action` with "confirm=1".
    pub async fn confirm(&self, text: String, action: String, fields: Vec<(&str, String)>, back: String) -> Result {
        self.page(&t("Confirm"), Confirm { site: self.site(), text, action, fields, back }).await
    }

    // ---- texts

    /// Only the time of day.
    pub fn time(&self, time: i64) -> String { php_date(time, "h:i a", self.zone) }
    pub fn date(&self, time: i64) -> String { php_date(time, &self.format, self.zone) }
    /// "All times are GMT + 2 Hours"
    pub fn zone(&self) -> String {
        let zone = match self.zone { 0 => "GMT".into(), z => format!("GMT {} {} {}", if z < 0 { '-' } else { '+' }, z.abs(), t("Hours")) };
        t("All times are {zone}").replace("{zone}", &zone)
    }
    pub fn censor(&self, text: &str) -> String { censor(text, &self.words) }
    pub fn smilies(&self) -> &[Smiley] { &self.smilies }
    pub fn html_tags(&self) -> Vec<&'static str> {
        let s = &self.ctx.settings;
        if !s.forum_html { return vec![] }
        let wanted: Vec<_> = s.forum_html_tags.split(',').map(|n| n.trim().to_lowercase()).collect();
        bbcode::HTML_TAGS.into_iter().filter(|n| wanted.iter().any(|w| w == n)).collect()
    }
    /// A text as it was meant by its writer, within what the board allows.
    pub fn render(&self, text: &str, html: bool, bbcode: bool, smilies: bool) -> String {
        let s = &self.ctx.settings;
        bbcode::render(&self.censor(text), &Format {
            html: if html { self.html_tags() } else { vec![] }, bbcode: bbcode && s.forum_bbcode, smilies: if smilies && s.forum_smilies { &self.smilies } else { &[] },
        })
    }
    /// The signature with the line above it, or nothing.
    pub fn signature(&self, wanted: bool, text: &str) -> String {
        if !wanted || !self.ctx.settings.forum_signatures || text.trim().is_empty() { return String::new() }
        format!("<br><br>_________________<br>{}", self.render(text, true, true, true))
    }

    /// The box for going to another forum.
    pub fn jump(&self, current: Option<i64>) -> Result<String> {
        Ok(Jump { categories: self.categories(|f| self.may(f, Act::View)), current: current.unwrap_or(0) }.render()?)
    }
    /// Forums by category.
    pub fn categories(&self, wanted: impl Fn(&Forum) -> bool) -> Vec<(i64, String, Vec<Forum>)> {
        let mut all: Vec<(i64, String, Vec<Forum>)> = vec![];
        for f in self.forums.iter().filter(|f| wanted(f)) {
            match all.last_mut() {
                Some((id, _, list)) if *id == f.category_id => list.push(f.clone()),
                _ => all.push((f.category_id, f.category.clone(), vec![f.clone()])),
            }
        }
        all
    }

    /// Links to those who moderate each forum. Hidden groups stay hidden.
    async fn moderators(&self) -> Result<HashMap<i64, Vec<String>>> {
        let rows = sqlx::query!(
            r#"SELECT a.forum_id, u.id AS "user_id?", u.username AS "username?", g.id AS "group_id?", g.name AS "group?"
               FROM forum_access a LEFT JOIN users u ON u.id = a.user_id LEFT JOIN usergroups g ON g.id = a.group_id
               WHERE a.moderator AND (g.id IS NULL OR g.kind < 2) ORDER BY u.username, g.name"#
        ).fetch_all(self.db()).await?;
        let mut all: HashMap<i64, Vec<String>> = HashMap::new();
        for r in rows {
            let link = match (r.group_id, r.group) {
                (Some(id), Some(name)) => format!("<a href=\"/forums/groups/{id}\">{}</a>", esc(&name)),
                _ => who(r.user_id, &r.username.unwrap_or_default()),
            };
            all.entry(r.forum_id).or_default().push(link);
        }
        Ok(all)
    }
}

pub fn popup(title: &str, body: impl Template) -> Result {
    #[derive(Template)]
    #[template(path = "forums/popup.html")]
    struct Popup<'a> { title: &'a str, body: String }
    Ok(axum::response::Html(Popup { title, body: body.render()? }.render()?).into_response())
}

fn moderator_line(list: Option<&Vec<String>>) -> String {
    match list.map(|l| l.as_slice()) {
        None | Some([]) => format!("{} {}", t("Moderators:"), t("None")),
        Some([one]) => format!("{} {one}", t("Moderator:")),
        Some(all) => format!("{} {}", t("Moderators:"), all.join(", ")),
    }
}

pub fn go(to: &str) -> Result<Response> { Ok(Redirect::to(to).into_response()) }

#[derive(Template)]
#[template(path = "forums/jump.html")]
struct Jump { categories: Vec<(i64, String, Vec<Forum>)>, current: i64 }
async fn jump(ctx: Ctx, q: Q) -> Result {
    let _ = ctx;
    match number(&q, "f") { 0 => go("/forums"), id => go(&format!("/forums/{id}")) }
}

/// Counts of a topic follow from its posts. A topic without posts disappears.
pub async fn sync(tx: &mut Tx, topic: i64) -> sqlx::Result<()> {
    sqlx::query!(
        "UPDATE forum_topics SET (replies, first_post, last_post) = (SELECT COUNT(*) - 1, MIN(id), MAX(id) FROM forum_posts WHERE topic_id = ?1),
           last_at = COALESCE((SELECT created_at FROM forum_posts WHERE topic_id = ?1 ORDER BY id DESC LIMIT 1), 0) WHERE id = ?1 OR moved_to = ?1", topic
    ).execute(&mut **tx).await?;
    sqlx::query!("DELETE FROM forum_topics WHERE id = ? AND first_post IS NULL", topic).execute(&mut **tx).await?;
    Ok(())
}

// ---- topics in lists

pub struct TopicRow {
    pub id: i64, pub forum_id: i64, pub title: String, pub kind: i64, pub locked: bool, pub views: i64, pub moved_to: Option<i64>, pub replies: i64,
    pub last_post: Option<i64>, pub last_at: i64, pub author_id: Option<i64>, pub author: String, pub last_id: Option<i64>, pub last_name: String,
    pub poll: bool, pub unread: bool,
}
/// Topics with their first and last writers, for the member in the first `?` (twice, then the time everything before counts as read).
macro_rules! topic_rows {
    ($tail:literal, $me:expr, $read:expr $(, $arg:expr)*) => { sqlx::query_as!(crate::forums::TopicRow,
        r#"SELECT t.id, t.forum_id, t.title, t.kind, t.locked, t.views, t.moved_to, t.replies, t.last_post, t.last_at,
             a.user_id AS "author_id?", COALESCE(au.username, a.name, '') AS "author!: String", l.user_id AS "last_id?", COALESCE(lu.username, l.name, '') AS "last_name!: String",
             EXISTS (SELECT 1 FROM forum_polls WHERE topic_id = t.id) AS "poll!: bool",
             t.last_at > max(COALESCE((SELECT read_at FROM forum_reads WHERE topic_id = t.id AND user_id = ?), 0),
                             COALESCE((SELECT read_at FROM forum_marks WHERE forum_id = t.forum_id AND user_id = ?), 0), ?) AS "unread!: bool"
           FROM forum_topics t LEFT JOIN forum_posts a ON a.id = t.first_post LEFT JOIN users au ON au.id = a.user_id
             LEFT JOIN forum_posts l ON l.id = t.last_post LEFT JOIN users lu ON lu.id = l.user_id "# + $tail, $me, $me, $read $(, $arg)*) };
}
pub(crate) use topic_rows;

/// A line in a list of topics, ready to be shown.
pub struct Line {
    pub id: i64, pub url: String, pub title: String, pub prefix: String, pub icon: &'static str, pub alt: String, pub unread: bool, pub pages: Vec<(i64, bool)>,
    pub replies: i64, pub views: i64, pub author: String, pub last_when: String, pub last_who: String, pub last_url: String, pub forum: Option<(i64, String)>,
}
impl Board {
    pub fn line(&self, r: TopicRow) -> Line {
        let hot = r.replies >= self.ctx.settings.forum_hot;
        let unread = r.unread && self.me.is_some() && r.moved_to.is_none();
        let (icon, alt) = match (r.moved_to.is_some(), r.locked, r.kind) {
            (true, ..) => ("folder.gif", "No new posts"),
            (_, true, _) => (if unread { "folder_lock_new.gif" } else { "folder_lock.gif" }, "This topic is locked you cannot edit posts or make replies"),
            (_, _, 2) => ("folder_announce.gif", "Announcement"),
            (_, _, 1) => ("folder_sticky.gif", "Sticky"),
            _ => (match (hot, unread) { (true, true) => "folder_new_hot.gif", (true, _) => "folder_hot.gif", (_, true) => "folder_new.gif", _ => "folder.gif" },
                if unread { "New posts" } else { "No new posts" }),
        };
        let mut prefix = match (r.moved_to.is_some(), r.kind) { (true, _) => "Moved:", (_, 2) => "Announcement:", (_, 1) => "Sticky:", _ => "" }.to_owned();
        if !prefix.is_empty() { prefix = t(&prefix) }
        if r.poll { prefix = format!("{prefix} {}", t("[ Poll ]")).trim_start().to_owned() }
        let count = page_count(r.replies + 1, self.ctx.settings.forum_posts);
        // First page and the last three; `true` stands for the gap before it.
        let mut pages: Vec<(i64, bool)> = vec![];
        if count > 1 {
            pages.push((1, false));
            for n in (2..=count).filter(|n| *n > count - 3) { pages.push((n, n > 2 && n == count - 2)) }
        }
        let id = r.moved_to.unwrap_or(r.id);
        Line {
            id: r.id, url: format!("/forums/topic/{id}"), title: self.censor(&r.title), prefix, icon, alt: t(alt), unread, pages, replies: r.replies, views: r.views,
            author: who(r.author_id, &r.author), last_when: self.date(r.last_at), last_who: who(r.last_id, &r.last_name),
            last_url: r.last_post.map_or(format!("/forums/topic/{id}"), |p| format!("/forums/post/{p}")),
            forum: self.forums.iter().find(|f| f.id == r.forum_id).map(|f| (f.id, f.name.clone())),
        }
    }
}

// ---- index

struct ForumLine { f: Forum, icon: &'static str, alt: &'static str, moderators: String, topics: i64, posts: i64, last: Option<(String, String, i64)> }
struct Whos { total: i64, registered: i64, hidden: i64, guests: i64, names: Vec<String>, record: i64, record_at: String }

#[derive(Template)]
#[template(path = "forums/index.html")]
struct Index<'a> {
    b: &'a Board, visited: Option<String>, now: String, categories: Vec<(i64, String, Vec<ForumLine>)>, posts: i64, members: i64, newest: Option<String>, w: Whos,
}

/// Who was on a forum page in the last five minutes. `forum`: only there.
async fn whos_online(b: &Board, forum: Option<i64>) -> Result<Whos> {
    let since = now() - ONLINE;
    let rows = sqlx::query!(
        r#"SELECT u.id AS "id?", u.username AS "username?", COALESCE(u.hide_online, 0) AS "hidden!: bool", a.user_id IS NOT NULL AS "admin!: bool",
             EXISTS (SELECT 1 FROM forum_access x WHERE x.moderator AND (x.user_id = u.id OR x.group_id IN (SELECT group_id FROM usergroup_members WHERE user_id = u.id AND NOT pending))) AS "moderator!: bool"
           FROM online o LEFT JOIN users u ON u.id = o.user_id LEFT JOIN admins a ON a.user_id = u.id
           WHERE o.forum_seen > ?1 AND (?2 IS NULL OR o.forum_id = ?2) ORDER BY u.username"#, since, forum
    ).fetch_all(b.db()).await?;
    let mut w = Whos { total: rows.len() as i64, registered: 0, hidden: 0, guests: 0, names: vec![], record: 0, record_at: String::new() };
    for r in rows {
        let (Some(_), Some(name)) = (r.id, r.username) else { w.guests += 1; continue };
        if r.hidden { w.hidden += 1 } else { w.registered += 1 }
        if r.hidden && !b.admin { continue }
        let style = if r.admin { " style=\"color:#FFA34F;font-weight:bold\"" } else if r.moderator { " style=\"color:#006600;font-weight:bold\"" } else { "" };
        let name_html = if r.hidden { format!("<i>{}</i>", esc(&name)) } else { esc(&name) };
        w.names.push(format!("<a href=\"{}\"{style}>{name_html}</a>", profile(&name)));
    }
    Ok(w)
}

async fn index(ctx: Ctx) -> Result { show_index(Board::open(ctx, "index", None).await?, None).await }
async fn category(ctx: Ctx, Path(id): Path<i64>) -> Result { show_index(Board::open(ctx, "index", None).await?, Some(id)).await }

#[derive(Template)]
#[template(path = "blocks/forums.html")]
struct ForumsBlock<'a> { site: &'a str, topics: Vec<(i64, String)> }
/// The last ten topics in forums everybody can read.
pub async fn block(ctx: &Ctx) -> Result<Option<String>> {
    let topics = sqlx::query!(
        "SELECT t.id, t.title FROM forum_topics t JOIN forums f ON f.id = t.forum_id
         WHERE t.moved_to IS NULL AND substr(f.levels, 1, 1) = '0' AND substr(f.levels, 2, 1) = '0' ORDER BY t.last_at DESC, t.id DESC LIMIT 10"
    ).fetch_all(&ctx.app.db).await?;
    let words = words(&ctx.app.db).await?;
    let topics: Vec<_> = topics.into_iter().map(|t| (t.id, censor(&t.title, &words))).collect();
    if topics.is_empty() { return Ok(None) }
    Ok(Some(ForumsBlock { site: &ctx.settings.site_name, topics }.render()?))
}

/// The index as part of the homepage.
pub async fn home(ctx: &Ctx) -> Result<String> {
    match Board::open(ctx.clone(), "index", None).await { Ok(b) => b.wrap(index_body(&b, None).await?), Err(e) => Err(e) }
}

async fn show_index(b: Board, only: Option<i64>) -> Result {
    if !b.forums.iter().any(|f| b.may(f, Act::View) && only.is_none_or(|c| c == f.category_id)) { return b.say(t("This board has no forums"), &[]).await }
    let body = index_body(&b, only).await?;
    b.ctx.html(&t("Forum Index"), &b.wrap(body)?).await
}

async fn index_body(b: &Board, only: Option<i64>) -> Result<String> {
    let (db, id, now) = (b.db(), b.id(), now());
    let stats = sqlx::query!(
        r#"SELECT f.id AS "id!", COUNT(t.id) AS "topics!: i64", COALESCE(SUM(t.replies + 1), 0) AS "posts!: i64",
             (SELECT x.last_post FROM forum_topics x WHERE x.forum_id = f.id AND x.moved_to IS NULL ORDER BY x.last_at DESC, x.last_post DESC LIMIT 1) AS "last: i64",
             COALESCE(SUM(t.last_at > max(?2, COALESCE(m.read_at, 0), COALESCE(r.read_at, 0))), 0) AS "unread!: i64"
           FROM forums f LEFT JOIN forum_topics t ON t.forum_id = f.id AND t.moved_to IS NULL
             LEFT JOIN forum_marks m ON m.forum_id = f.id AND m.user_id = ?1 LEFT JOIN forum_reads r ON r.topic_id = t.id AND r.user_id = ?1
           GROUP BY f.id"#, id, b.read_to
    ).fetch_all(db).await?;
    let lasts = serde_json::to_string(&stats.iter().filter_map(|s| s.last).collect::<Vec<_>>()).expect("numbers");
    let last_posts = sqlx::query!(
        r#"SELECT p.id, p.created_at, p.user_id, COALESCE(u.username, p.name) AS "name!" FROM forum_posts p LEFT JOIN users u ON u.id = p.user_id
           WHERE p.id IN (SELECT value FROM json_each(?))"#, lasts
    ).fetch_all(db).await?;
    let moderators = b.moderators().await?;
    let categories: Vec<_> = b.categories(|f| b.may(f, Act::View) && only.is_none_or(|c| c == f.category_id)).into_iter().map(|(id, title, forums)| {
        let lines = forums.into_iter().map(|f| {
            let s = stats.iter().find(|s| s.id == f.id);
            let (icon, alt) = if f.locked { ("folder_locked_big.gif", "Forum is locked") }
                else if b.me.is_some() && s.is_some_and(|s| s.unread > 0) { ("folder_new_big.gif", "New posts") } else { ("folder_big.gif", "No new posts") };
            let last = s.and_then(|s| s.last).and_then(|id| last_posts.iter().find(|p| p.id == id)).map(|p| (b.date(p.created_at), who(p.user_id, &p.name), p.id));
            ForumLine { icon, alt, moderators: moderator_line(moderators.get(&f.id)), topics: s.map_or(0, |s| s.topics), posts: s.map_or(0, |s| s.posts), last, f }
        }).collect();
        (id, title, lines)
    }).collect();
    let mut w = whos_online(b, None).await?;
    let s = &b.ctx.settings;
    let (mut record, mut at) = (s.forum_record, s.forum_record_at);
    if w.total > record {
        (record, at) = (w.total, now);
        b.ctx.app.change_settings(|s| if record > s.forum_record { (s.forum_record, s.forum_record_at) = (record, at) }).await?;
    }
    (w.record, w.record_at) = (record, b.date(at));
    let totals = sqlx::query!(
        r#"SELECT (SELECT COUNT(*) FROM forum_posts) AS "posts!: i64", (SELECT COUNT(*) FROM users) AS "members!: i64",
             (SELECT username FROM users ORDER BY id DESC LIMIT 1) AS "newest: String""#
    ).fetch_one(db).await?;
    Ok(Index {
        b, visited: Some(b.last_visit).filter(|v| *v > 0).map(|v| b.date(v)), now: b.date(now), categories, posts: totals.posts, members: totals.members,
        newest: totals.newest.map(|n| who(Some(0), &n)), w,
    }.render()?)
}

async fn mark_all(ctx: Ctx) -> Result {
    let b = Board::open(ctx, "index", None).await?;
    let (id, now) = (b.member().await?.id, now());
    let mut tx = db::write(b.db()).await?;
    sqlx::query!("UPDATE users SET forum_read = ? WHERE id = ?", now, id).execute(&mut *tx).await?;
    sqlx::query!("DELETE FROM forum_reads WHERE user_id = ?", id).execute(&mut *tx).await?;
    sqlx::query!("DELETE FROM forum_marks WHERE user_id = ?", id).execute(&mut *tx).await?;
    tx.commit().await?;
    b.say(t("All forums have been marked read"), &[("Click %Here% to return to the Index", "/forums".into())]).await
}

// ---- one forum

#[derive(Template)]
#[template(path = "forums/viewforum.html")]
struct ViewForum<'a> {
    b: &'a Board, f: &'a Forum, moderators: String, browsing: String, lines: Vec<Line>, days: i64, pages: String, page_of: String, rights: String, jump: String,
}

async fn forum(ctx: Ctx, Path(id): Path<i64>, q: Q) -> Result {
    let b = Board::open(ctx, "forum", Some(id)).await?;
    let f = b.forum(id).await?;
    b.need(f, Act::Read).await?;
    let (db, me, size) = (b.db(), b.id(), b.ctx.settings.forum_topics);
    let (days, since) = period(&q);
    let total = sqlx::query_scalar!(r#"SELECT COUNT(*) AS "n!: i64" FROM forum_topics WHERE forum_id = ? AND kind < 2 AND last_at >= ?"#, id, since).fetch_one(db).await?;
    let page = page(&q, total, size);
    let skip = (page - 1) * size;
    // Announcements are on every page.
    let mut rows = topic_rows!("WHERE t.forum_id = ? AND t.kind = 2 ORDER BY t.last_at DESC, t.id DESC", me, b.read_to, id).fetch_all(db).await?;
    rows.extend(topic_rows!("WHERE t.forum_id = ? AND t.kind < 2 AND t.last_at >= ? ORDER BY t.kind DESC, t.last_at DESC, t.id DESC LIMIT ? OFFSET ?", me, b.read_to, id, since, size, skip)
        .fetch_all(db).await?);
    let w = whos_online(&b, Some(id)).await?;
    let mut browsing = w.names;
    if browsing.is_empty() { browsing.push(t("None")) }
    let url = format!("/forums/{id}?{}page=", if days > 0 { format!("days={days}&") } else { String::new() });
    let view = ViewForum {
        moderators: moderator_line(b.moderators().await?.get(&id)), browsing: browsing.join(", "), lines: rows.into_iter().map(|r| b.line(r)).collect(), days,
        pages: pages(total, size, page, &url), page_of: page_of(total, size, page), rights: rights::list(&b, f), jump: b.jump(Some(id))?, b: &b, f,
    };
    b.page(&f.name, view).await
}

async fn mark(ctx: Ctx, Path(id): Path<i64>) -> Result {
    let b = Board::open(ctx, "forum", Some(id)).await?;
    let (me, now) = (b.member().await?.id, now());
    b.forum(id).await?;
    let mut tx = db::write(b.db()).await?;
    sqlx::query!("INSERT INTO forum_marks (user_id, forum_id, read_at) VALUES (?, ?, ?) ON CONFLICT (user_id, forum_id) DO UPDATE SET read_at = excluded.read_at", me, id, now)
        .execute(&mut *tx).await?;
    sqlx::query!("DELETE FROM forum_reads WHERE user_id = ? AND topic_id IN (SELECT id FROM forum_topics WHERE forum_id = ?)", me, id).execute(&mut *tx).await?;
    tx.commit().await?;
    b.say(t("The topics for this forum have now been marked read"), &[("Click %Here% to return to the forum", format!("/forums/{id}"))]).await
}

/// Removes topics nobody wrote in for `days` days; returns how many topics and posts are gone.
/// Announcements and running polls stay.
pub async fn prune(tx: &mut Tx, forum: i64, days: i64) -> sqlx::Result<(i64, i64)> {
    let (now, before) = (now(), if days > 0 { now() - days * DAY } else { i64::MAX });
    let ids: Vec<i64> = sqlx::query_scalar!(
        "SELECT id FROM forum_topics t WHERE forum_id = ?1 AND last_at < ?2 AND kind <> 2
           AND NOT EXISTS (SELECT 1 FROM forum_polls WHERE topic_id = t.id AND (days = 0 OR started + days * 86400 > ?3))", forum, before, now
    ).fetch_all(&mut **tx).await?;
    let list = serde_json::to_string(&ids).expect("numbers");
    let posts = sqlx::query!("DELETE FROM forum_posts WHERE topic_id IN (SELECT value FROM json_each(?))", list).execute(&mut **tx).await?.rows_affected();
    sqlx::query!("DELETE FROM forum_topics WHERE id IN (SELECT value FROM json_each(?))", list).execute(&mut **tx).await?;
    Ok((ids.len() as i64, posts as i64))
}

/// Part of the background job.
pub async fn upkeep(app: &crate::App) -> sqlx::Result<()> {
    if !app.settings().forum_prune { return Ok(()) }
    let now = now();
    let due = sqlx::query!("SELECT id, prune_days FROM forums WHERE prune AND prune_days > 0 AND pruned_at + prune_every * 86400 <= ?", now).fetch_all(&app.db).await?;
    for f in due {
        let mut tx = db::write(&app.db).await?;
        prune(&mut tx, f.id, f.prune_days).await?;
        sqlx::query!("UPDATE forums SET pruned_at = ? WHERE id = ?", now, f.id).execute(&mut *tx).await?;
        tx.commit().await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcards() {
        for (p, t) in [("admin*", "AdminBob"), ("*spam*", "xspamy"), ("root", "Root"), ("198.51.100.*", "198.51.100.7"), ("*@x.de", "a@x.de"), ("a*a", "aba"), ("*", "")] { assert!(matches(p, t), "{p} {t}") }
        for (p, t) in [("admin*", "badmin"), ("root", "roots"), ("a*a", "a"), ("1.2.3.*", "11.2.3.4"), ("*@x.de", "a@x.de.org")] { assert!(!matches(p, t), "{p} {t}") }
    }

    #[test]
    fn page_links() {
        assert_eq!(pages(15, 15, 1, "/x?page="), "");
        assert_eq!(pages(16, 15, 1, "/x?page="), "Goto page <b>1</b>, <a href=\"/x?page=2\">2</a>&nbsp;&nbsp;<a href=\"/x?page=2\">Next</a>");
        let long = pages(200, 10, 10, "?page=");
        assert!(long.contains("3</a> ... <a href=\"?page=9\">9</a>, <b>10</b>") && long.ends_with("Next</a>"), "{long}");
        assert_eq!(page_of(31, 15, 2), "Page <b>2</b> of <b>3</b>");
    }
}
