//! The pages that list items: categories, what is new, the best ones and the search.
use super::{Category, Item, Kind, Tree, days_ago, items, page};
use crate::{ctx::{Ctx, Fields}, db::now, error::Result, i18n::{filters, t}, members::cut, text, web};
use askama::Template;

const PER_PAGE: i64 = 10;

// ---- one item in a list

pub struct Entry { here: String, i: Item, title: String, html: String, place: Option<String> }
#[derive(Clone, Copy, PartialEq)]
enum Bold { Nothing, Date, Hits, Rating }

#[derive(Template)]
#[template(path = "catalog/entries.html")]
struct Entries { k: Kind, list: Vec<Entry>, bold: Bold, member: bool, admin: bool }

struct Style<'a> { bold: Bold, places: Option<&'a Tree>, word: &'a str }
fn entries(ctx: &Ctx, k: Kind, list: Vec<Item>, style: Style) -> Result<String> {
    let list = list.into_iter().map(|i| {
        let title = askama::filters::escape(&i.title, askama::filters::Html).map(|t| t.to_string()).unwrap_or_default();
        Entry { here: format!("{}/{}", k.path(), i.id), title: text::highlight(&title, style.word), html: text::highlight(&i.html(), style.word), place: style.places.map(|p| p.name(i.category_id)), i }
    }).collect();
    Ok(Entries { k, list, bold: style.bold, member: ctx.user.is_some(), admin: ctx.manages(k.module()) }.render()?)
}

// ---- sorting and pages

/// Key, description and the letter of the link: titleA is "Title (A to Z)".
const SORTS: &[(&str, &str, &str, &str)] = &[
    ("Title", "title", "Title (A to Z)", "Title (Z to A)"),
    ("Date", "date", "Date (Old Links Listed First)", "Date (New Links Listed First)"),
    ("Rating", "rating", "Rating (Lowest Scores to Highest Scores)", "Rating (Highest Scores to Lowest Scores)"),
    ("Popularity", "hits", "Popularity (Least to Most Hits)", "Popularity (Most to Least Hits)"),
];
struct Listing { base: String, sort: String, page: i64, pages: i64, total: i64 }
impl Listing {
    /// `base` already has a query: "/downloads/search?query=x&".
    fn new(base: String, q: &Fields, total: i64) -> Self {
        let sort = q.get("sort");
        let known = SORTS.iter().any(|s| sort.strip_prefix(s.1).is_some_and(|d| d == "A" || d == "D"));
        let pages = ((total + PER_PAGE - 1) / PER_PAGE).max(1);
        Self { base, sort: if known { sort.into() } else { "titleA".into() }, page: q.int("page").clamp(1, pages), pages, total }
    }
    fn offset(&self) -> i64 { (self.page - 1) * PER_PAGE }
    fn sorted_by(&self) -> String {
        SORTS.iter().find_map(|s| self.sort.strip_prefix(s.1).map(|d| t(if d == "A" { s.2 } else { s.3 }))).unwrap_or_default()
    }
    fn link(&self, page: impl std::borrow::Borrow<i64>) -> String { format!("{}sort={}&page={}", self.base, self.sort, page.borrow()) }
}

/// Items in the order the visitor asked for.
macro_rules! sorted {
    ($which:literal, $k:expr, $l:expr, $arg:expr) => {{
        let (kind, sort, limit, offset, arg) = ($k.key(), $l.sort.as_str(), PER_PAGE, $l.offset(), $arg);
        items!("WHERE i.approved AND i.kind = ?1 AND " + $which + " ORDER BY
             CASE ?3 WHEN 'dateA' THEN i.created_at WHEN 'ratingA' THEN rating WHEN 'hitsA' THEN hits END,
             CASE ?3 WHEN 'dateD' THEN i.created_at WHEN 'ratingD' THEN rating WHEN 'hitsD' THEN hits END DESC,
             CASE WHEN ?3 = 'titleD' THEN i.title END COLLATE NOCASE DESC, i.title COLLATE NOCASE, i.id LIMIT ?4 OFFSET ?5", kind, arg, sort, limit, offset)
    }};
}

// ---- the main page and a category

#[derive(Template)]
#[template(path = "catalog/index.html")]
struct Index<'a> { k: Kind, tree: &'a Tree, items: i64 }

pub async fn main(ctx: &Ctx, k: Kind) -> Result<String> {
    let tree = Tree::load(ctx, k).await?;
    let items = tree.all().iter().map(|c| c.items).sum();
    Ok(super::Head { k, main: true }.render()? + &Index { k, tree: &tree, items }.render()?)
}
pub async fn index(ctx: Ctx, k: Kind) -> Result {
    web::enter(&ctx, k.module()).await?;
    ctx.html(&k.title(), &main(&ctx, k).await?).await
}

#[derive(Template)]
#[template(path = "catalog/category.html")]
struct CategoryPage<'a> { k: Kind, tree: &'a Tree, c: &'a Category, l: &'a Listing, entries: String, sorts: &'static [(&'static str, &'static str, &'static str, &'static str)] }

pub async fn category(ctx: Ctx, k: Kind, id: i64, q: Fields) -> Result {
    web::enter(&ctx, k.module()).await?;
    let tree = Tree::load(&ctx, k).await?;
    let Some(c) = tree.find(id) else { return web::not_found(&ctx).await };
    let l = Listing::new(format!("{}/category/{id}?", k.path()), &q, c.items);
    let list = sorted!("category_id = ?2", k, l, id).fetch_all(&ctx.app.db).await?;
    let entries = entries(&ctx, k, list, Style { bold: Bold::Nothing, places: None, word: "" })?;
    page(&ctx, k, &format!("{}: {}", k.title(), c.title), CategoryPage { k, tree: &tree, c, l: &l, entries, sorts: SORTS }).await
}

// ---- new items

#[derive(Template)]
#[template(path = "catalog/new.html")]
struct New { k: Kind, week: i64, month: i64, days: i64, list: Vec<(String, String, i64)> }

pub async fn new(ctx: Ctx, k: Kind, q: Fields) -> Result {
    web::enter(&ctx, k.module()).await?;
    let days = Some(q.int("days")).filter(|d| [7, 14, 30].contains(d)).unwrap_or(7);
    let (kind, today) = (k.key(), now().div_euclid(86400));
    let oldest = (today - 29) * 86400;
    let times = sqlx::query_scalar!("SELECT created_at FROM catalog_items WHERE approved AND kind = ? AND created_at >= ?", kind, oldest).fetch_all(&ctx.app.db).await?;
    let within = |days: i64| times.iter().filter(|t| days_ago(**t) < days).count() as i64;
    let list = (0..days).map(|d| {
        let time = (today - d) * 86400;
        (text::short_date(time, "%Y-%m-%d"), text::plain_date(time), times.iter().filter(|t| days_ago(**t) == d).count() as i64)
    }).collect();
    page(&ctx, k, &k.title(), New { k, week: within(7), month: within(30), days, list }).await
}

#[derive(Template)]
#[template(path = "catalog/new_on.html")]
struct NewOn { k: Kind, day: String, count: usize, entries: String }

pub async fn new_on(ctx: Ctx, k: Kind, date: String) -> Result {
    web::enter(&ctx, k.module()).await?;
    let Ok(day) = chrono::NaiveDate::parse_from_str(&date, "%Y-%m-%d") else { return web::not_found(&ctx).await };
    let from = day.and_time(chrono::NaiveTime::MIN).and_utc().timestamp();
    let (kind, to) = (k.key(), from + 86400);
    let list = items!("WHERE i.approved AND i.kind = ? AND i.created_at >= ? AND i.created_at < ? ORDER BY i.title COLLATE NOCASE", kind, from, to).fetch_all(&ctx.app.db).await?;
    let (count, tree) = (list.len(), Tree::load(&ctx, k).await?);
    let entries = entries(&ctx, k, list, Style { bold: Bold::Date, places: Some(&tree), word: "" })?;
    page(&ctx, k, &k.title(), NewOn { k, day: text::plain_date(from), count, entries }).await
}

// ---- the best ones

#[derive(Template)]
#[template(path = "catalog/top.html")]
struct Top { title: String, votes: Option<i64>, base: String, entries: String }

/// How many votes an item needs before its rating counts.
const MIN_VOTES: i64 = 5;
/// `?top=` a number or `?percent=` of all: what to write in the title, and how many.
fn how_many(q: &Fields, total: i64) -> (String, i64, bool) {
    match (q.int("top"), q.int("percent")) {
        (_, p @ (1 | 5 | 10)) => (format!("{p}%"), (total * p + 99) / 100, true),
        (n @ (10 | 25 | 50), _) => (n.to_string(), n, false),
        _ => ("25".into(), 25, false),
    }
}

pub async fn popular(ctx: Ctx, k: Kind, q: Fields) -> Result {
    web::enter(&ctx, k.module()).await?;
    let kind = k.key();
    let total = sqlx::query_scalar!("SELECT COUNT(*) FROM catalog_items WHERE approved AND kind = ?", kind).fetch_one(&ctx.app.db).await?;
    let (label, limit, percent) = how_many(&q, total);
    let list = items!("WHERE i.approved AND i.kind = ? ORDER BY hits DESC, i.title COLLATE NOCASE LIMIT ?", kind, limit).fetch_all(&ctx.app.db).await?;
    let mut title = t("Most Popular - Top {n}").replace("{n}", &label);
    if percent { title = format!("{title} ({})", k.say("of all {n} Downloads", "of all {n} Links").replace("{n}", &total.to_string())) }
    let tree = Tree::load(&ctx, k).await?;
    let entries = entries(&ctx, k, list, Style { bold: Bold::Hits, places: Some(&tree), word: "" })?;
    page(&ctx, k, &k.title(), Top { title, votes: None, base: format!("{}/popular", k.path()), entries }).await
}

pub async fn top_rated(ctx: Ctx, k: Kind, q: Fields) -> Result {
    web::enter(&ctx, k.module()).await?;
    let kind = k.key();
    let total = sqlx::query_scalar!("SELECT COUNT(*) FROM catalog_items WHERE approved AND kind = ? AND votes >= ?", kind, MIN_VOTES).fetch_one(&ctx.app.db).await?;
    let (label, limit, percent) = how_many(&q, total);
    let list = items!("WHERE i.approved AND i.kind = ? AND votes >= ? ORDER BY rating DESC, votes DESC LIMIT ?", kind, MIN_VOTES, limit).fetch_all(&ctx.app.db).await?;
    let mut title = k.say("Best Rated Downloads - Top {n}", "Best Rated Links - Top {n}").replace("{n}", &label);
    if percent { title = format!("{title} ({})", k.say("of {n} total rated downloads", "of {n} total rated links").replace("{n}", &total.to_string())) }
    let tree = Tree::load(&ctx, k).await?;
    let entries = entries(&ctx, k, list, Style { bold: Bold::Rating, places: Some(&tree), word: "" })?;
    page(&ctx, k, &k.title(), Top { title, votes: Some(MIN_VOTES), base: format!("{}/top-rated", k.path()), entries }).await
}

// ---- search

const ENGINES: &[&[(&str, &str)]] = &[
    &[("Alta Vista", "http://www.altavista.com/cgi-bin/query?pg=q&q="), ("HotBot", "http://www.hotbot.com/?MT="), ("Infoseek", "http://www.infoseek.com/Titles?qt="),
      ("Deja News", "http://www.dejanews.com/dnquery.xp?QRY="), ("Lycos", "http://www.lycos.com/cgi-bin/pursuit?query="), ("Yahoo", "http://search.yahoo.com/bin/search?p=")],
    &[("LinuxStart", "http://es.linuxstart.com/cgi-bin/sqlsearch.cgi?query="), ("1stLinuxSearch", "http://search.1stlinuxsearch.com/compass?scope="),
      ("Google", "http://www.google.com/search?q="), ("LinuxLinks", "http://www.linuxlinks.com/cgi-bin/search.cgi?query="),
      ("Freshmeat", "http://www.freshmeat.net/search/?q="), ("JustLinux", "http://www.justlinux.com/bin/search.pl?key=")],
];

#[derive(Template)]
#[template(path = "catalog/search.html")]
struct Search<'a> {
    k: Kind, query: &'a str, encoded: String, categories: Vec<(i64, String, i64)>, l: Listing, entries: String,
    sorts: &'static [(&'static str, &'static str, &'static str, &'static str)], engines: &'static [&'static [(&'static str, &'static str)]],
}

pub async fn search(ctx: Ctx, k: Kind, q: Fields) -> Result {
    web::enter(&ctx, k.module()).await?;
    let query = cut(q.get("query"), 100);
    let (kind, like, encoded, tree) = (k.key(), text::contains(&query), web::path_part(&query), Tree::load(&ctx, k).await?);
    let (mut total, mut categories) = (0, vec![]);
    if !query.is_empty() {
        total = sqlx::query_scalar!(r"SELECT COUNT(*) FROM catalog_items WHERE approved AND kind = ?1 AND (title LIKE ?2 ESCAPE '\' OR description LIKE ?2 ESCAPE '\')", kind, like)
            .fetch_one(&ctx.app.db).await?;
        let word = query.to_lowercase();
        categories = tree.all().iter().filter(|c| c.title.to_lowercase().contains(&word)).map(|c| {
            let name = askama::filters::escape(tree.name(c.id), askama::filters::Html).map(|t| t.to_string()).unwrap_or_default();
            (c.id, text::highlight(&name, &query), c.items)
        }).collect();
    }
    let l = Listing::new(format!("{}/search?query={encoded}&", k.path()), &q, total);
    let list = if total > 0 { sorted!(r"(i.title LIKE ?2 ESCAPE '\' OR description LIKE ?2 ESCAPE '\')", k, l, like).fetch_all(&ctx.app.db).await? } else { vec![] };
    let entries = entries(&ctx, k, list, Style { bold: Bold::Nothing, places: Some(&tree), word: &query })?;
    page(&ctx, k, &k.title(), Search { k, query: &query, encoded, categories, l, entries, sorts: SORTS, engines: ENGINES }).await
}
