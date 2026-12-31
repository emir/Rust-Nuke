//! Page views: counting them, and the pages that show them.
use crate::{App, ctx::Ctx, db::{self, now}, error::Result, i18n::{filters, t}, search::open, text::{month_name, short_date}, web};
use askama::Template;
use axum::{Router, extract::Path, routing::get};
use chrono::{Datelike, NaiveDate, Timelike};

const MODULE: &str = "Statistics";

pub fn router() -> Router {
    Router::new()
        .route("/statistics", get(async |ctx: Ctx| { web::enter(&ctx, MODULE).await?; ctx.html(&t("Statistics"), &home(&ctx).await?).await }))
        .route("/statistics/detailed", get(detailed))
        .route("/statistics/{year}", get(async |ctx: Ctx, Path(y): Path<i32>| past(ctx, y, None, None).await))
        .route("/statistics/{year}/{month}", get(async |ctx: Ctx, Path((y, m)): Path<(i32, u32)>| past(ctx, y, Some(m), None).await))
        .route("/statistics/{year}/{month}/{day}", get(async |ctx: Ctx, Path((y, m, d)): Path<(i32, u32, u32)>| past(ctx, y, Some(m), Some(d)).await))
}

// ---- counting

/// Name, picture and description.
const BROWSERS: [(&str, &str, &str); 11] = [
    ("MSIE", "explorer.gif", "Internet Explorer"), ("FireFox", "firefox.svg", "FireFox"), ("Chrome", "chrome.svg", "Chrome"), ("Safari", "safari.svg", "Safari"), ("Edge", "edge.svg", "Edge"),
    ("Netscape", "netscape.gif", "Netscape"), ("Opera", "opera.gif", "Opera"), ("Konqueror", "konqueror.gif", "Konqueror"), ("Lynx", "lynx.gif", "Lynx"),
    ("Search Engines", "altavista.gif", "Robots - Spiders"), ("Unknown", "question.gif", "Other / Unknown"),
];
const SYSTEMS: [(&str, &str, &str); 12] = [
    ("Windows", "windows.gif", "Windows"), ("Linux", "linux.gif", "Linux"), ("Mac/PPC", "mac.gif", "Mac/PPC"), ("Android", "android.svg", "Android"), ("iOS", "ios.svg", "iOS"),
    ("FreeBSD", "bsd.gif", "FreeBSD"), ("SunOS", "sun.gif", "SunOS"), ("IRIX", "irix.gif", "SGI Irix"), ("BeOS", "be.gif", "BeOS"), ("OS/2", "os2.gif", "OS/2"),
    ("AIX", "aix.gif", "AIX"), ("Unknown", "question.gif", "Other / Unknown"),
];
/// The first word found in what a program says about itself decides.
const BROWSER_WORDS: &[(&str, &str)] = &[
    ("bot", "Search Engines"), ("spider", "Search Engines"), ("crawl", "Search Engines"), ("slurp", "Search Engines"), ("google", "Search Engines"),
    ("lynx", "Lynx"), ("edg", "Edge"), ("opr/", "Opera"), ("opera", "Opera"), ("firefox", "FireFox"), ("fxios", "FireFox"), ("konqueror", "Konqueror"),
    ("msie", "MSIE"), ("trident", "MSIE"), ("netscape", "Netscape"), ("mozilla/4", "Netscape"), ("mozilla/3", "Netscape"), ("chrome", "Chrome"), ("crios", "Chrome"), ("safari", "Safari"),
];
const SYSTEM_WORDS: &[(&str, &str)] = &[
    ("android", "Android"), ("iphone", "iOS"), ("ipad", "iOS"), ("ipod", "iOS"), ("win", "Windows"), ("mac", "Mac/PPC"), ("ppc", "Mac/PPC"), ("linux", "Linux"),
    ("freebsd", "FreeBSD"), ("sunos", "SunOS"), ("irix", "IRIX"), ("beos", "BeOS"), ("os/2", "OS/2"), ("aix", "AIX"),
];
/// Browser and system of a visitor.
pub fn agent(text: &str) -> (&'static str, &'static str) {
    let text = text.to_lowercase();
    let find = |words: &[(&str, &'static str)]| words.iter().find(|w| text.contains(w.0)).map_or("Unknown", |w| w.1);
    (find(BROWSER_WORDS), find(SYSTEM_WORDS))
}

/// Every page shown counts once.
pub async fn count(app: &App, (browser, system): (&str, &str)) -> Result<()> {
    let hour = now() / 3600;
    let mut tx = db::write(&app.db).await?;
    sqlx::query!("INSERT INTO hits (hour, hits) VALUES (?, 1) ON CONFLICT DO UPDATE SET hits = hits + 1", hour).execute(&mut *tx).await?;
    sqlx::query!("INSERT INTO visitors (kind, name, hits) VALUES ('browser', ?, 1), ('os', ?, 1) ON CONFLICT DO UPDATE SET hits = hits + 1", browser, system).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(())
}
pub async fn total(ctx: &Ctx) -> Result<i64> {
    Ok(sqlx::query_scalar!(r#"SELECT COALESCE(SUM(hits), 0) AS "n!: i64" FROM hits"#).fetch_one(&ctx.app.db).await?)
}

/// A share as PHP-Nuke printed it: five characters, "1.174", "50", "0".
pub fn percent(part: i64, all: i64) -> String {
    if all == 0 { return "0".into() }
    (part as f64 * 100.0 / all as f64).to_string().chars().take(5).collect::<String>().trim_end_matches('.').to_owned()
}
/// Width of a bar: two pixels for each percent.
fn width(part: i64, all: i64) -> i64 { if all == 0 { 0 } else { (part as f64 * 100.0 / all as f64).round() as i64 * 2 } }

// ---- basic statistics

struct Share { name: &'static str, image: &'static str, alt: &'static str, percent: String, width: i64, hits: i64 }
#[derive(Template)]
#[template(path = "statistics/main.html")]
struct Main<'a> { site: &'a str, since: &'a str, total: i64, charts: [(&'static str, Vec<Share>); 2], misc: Vec<(&'static str, &'static str, i64)> }

pub async fn home(ctx: &Ctx) -> Result<String> {
    let db = &ctx.app.db;
    let seen = sqlx::query!("SELECT kind, name, hits FROM visitors").fetch_all(db).await?;
    let shares = |kind: &str, names: &[(&'static str, &'static str, &'static str)]| {
        let all = seen.iter().filter(|v| v.kind == kind).map(|v| v.hits).sum();
        names.iter().map(|&(name, image, alt)| {
            let hits = seen.iter().find(|v| v.kind == kind && v.name == name).map_or(0, |v| v.hits);
            Share { name, image, alt, percent: percent(hits, all), width: width(hits, all), hits }
        }).collect::<Vec<_>>()
    };
    let n = sqlx::query!(
        r#"SELECT (SELECT COUNT(*) FROM users) AS "users!: i64", (SELECT COUNT(*) FROM admins) AS "authors!: i64", (SELECT COUNT(*) FROM stories WHERE live) AS "stories!: i64",
             (SELECT COUNT(*) FROM topics) AS "topics!: i64", (SELECT COUNT(*) FROM comments WHERE story_id IS NOT NULL AND approved) AS "comments!: i64",
             (SELECT COUNT(*) FROM catalog_items WHERE kind = 'links' AND approved) AS "links!: i64", (SELECT COUNT(*) FROM catalog_categories WHERE kind = 'links') AS "categories!: i64""#
    ).fetch_one(db).await?;
    let mut misc = vec![("users", "Registered Users:", n.users), ("authors", "Active Authors:", n.authors), ("news", "Stories Published:", n.stories)];
    if open(ctx, "Topics").await? { misc.push(("topics", "Active Topics:", n.topics)) }
    misc.push(("comments", "Comments Posted:", n.comments));
    if open(ctx, "Web_Links").await? { misc.extend([("topics", "Links in Web Links:", n.links), ("sections", "Categories in Links:", n.categories)]) }
    Ok(Main {
        site: &ctx.settings.site_name, since: &ctx.settings.start_date, total: total(ctx).await?, misc,
        charts: [("Browsers", shares("browser", &BROWSERS)), ("Operating System", shares("os", &SYSTEMS))],
    }.render()?)
}

// ---- by year, month, day and hour

struct Row { label: String, link: Option<String>, hits: i64, percent: Option<String>, width: i64 }
#[derive(Template)]
#[template(path = "statistics/table.html")]
struct Table { title: String, column: &'static str, hours: bool, rows: Vec<Row> }

fn start(y: i32, m: u32, d: u32) -> Option<i64> { NaiveDate::from_ymd_opt(y, m, d).map(|d| d.and_time(chrono::NaiveTime::MIN).and_utc().timestamp() / 3600) }
fn date(hour: i64) -> chrono::DateTime<chrono::Utc> { chrono::DateTime::from_timestamp(hour * 3600, 0).unwrap_or_default() }

/// The first hour with a page view, and the present one.
async fn span(ctx: &Ctx) -> Result<(i64, i64)> {
    let now = now() / 3600;
    Ok((sqlx::query_scalar!(r#"SELECT MIN(hour) AS "h: i64" FROM hits"#).fetch_one(&ctx.app.db).await?.unwrap_or(now).min(now), now))
}
/// Page views added up by a part of the date, for example "%Y".
async fn sums(ctx: &Ctx, part: &str, from: i64, until: i64) -> Result<Vec<(i64, i64)>> {
    Ok(sqlx::query!(
        r#"SELECT CAST(strftime(?, hour * 3600, 'unixepoch') AS INTEGER) AS "part!: i64", SUM(hits) AS "hits!: i64" FROM hits WHERE hour >= ? AND hour < ? GROUP BY 1 ORDER BY 1"#, part, from, until
    ).fetch_all(&ctx.app.db).await?.into_iter().map(|r| (r.part, r.hits)).collect())
}
fn hits_of(sums: &[(i64, i64)], part: i64) -> i64 { sums.iter().find(|s| s.0 == part).map_or(0, |s| s.1) }

async fn years(ctx: &Ctx) -> Result<Table> {
    let (first, now) = span(ctx).await?;
    let (sums, this) = (sums(ctx, "%Y", 0, i64::MAX).await?, date(now).year());
    let all = sums.iter().map(|s| s.1).sum();
    let rows = (date(first).year()..=this).map(|y| {
        let hits = hits_of(&sums, y.into());
        Row { label: y.to_string(), link: (y != this).then(|| format!("/statistics/{y}")), hits, percent: None, width: width(hits, all) }
    }).collect();
    Ok(Table { title: t("Yearly Stats"), column: "Year", hours: false, rows })
}
/// Nothing for a time before the first page view or still to come.
async fn months(ctx: &Ctx, year: i32) -> Result<Option<Table>> {
    let (first, now) = span(ctx).await?;
    let (Some(from), Some(until)) = (start(year, 1, 1), start(year.saturating_add(1), 1, 1)) else { return Ok(None) };
    if until <= first || from > now { return Ok(None) }
    let sums = sums(ctx, "%m", from, until).await?;
    let all = sums.iter().map(|s| s.1).sum();
    let (a, b) = (date(first.max(from)).month(), date(now.min(until - 1)).month());
    let rows = (a..=b).map(|m| {
        let (hits, present) = (hits_of(&sums, m.into()), date(now).year() == year && date(now).month() == m);
        Row { label: month_name(m), link: (!present).then(|| format!("/statistics/{year}/{m}")), hits, percent: None, width: width(hits, all) }
    }).collect();
    Ok(Some(Table { title: format!("{} {year}", t("Monthly Stats for")), column: "Month", hours: false, rows }))
}
async fn days(ctx: &Ctx, year: i32, month: u32) -> Result<Option<Table>> {
    let (first, now) = span(ctx).await?;
    let (Some(from), Some(until)) = (start(year, month, 1), if month == 12 { start(year.saturating_add(1), 1, 1) } else { start(year, month.saturating_add(1), 1) }) else { return Ok(None) };
    if until <= first || from > now { return Ok(None) }
    let sums = sums(ctx, "%d", from, until).await?;
    let all = sums.iter().map(|s| s.1).sum();
    let (a, b) = (date(first.max(from)).day(), date(now.min(until - 1)).day());
    let rows = (a..=b).map(|d| {
        let hits = hits_of(&sums, d.into());
        let present = date(now).date_naive() == NaiveDate::from_ymd_opt(year, month, d).unwrap_or_default();
        Row { label: d.to_string(), link: (!present).then(|| format!("/statistics/{year}/{month}/{d}")), hits, percent: Some(percent(hits, all)), width: width(hits, all) }
    }).collect();
    Ok(Some(Table { title: format!("{} {}, {year}", t("Daily Stats for"), month_name(month)), column: "Date", hours: false, rows }))
}
async fn hours(ctx: &Ctx, year: i32, month: u32, day: u32) -> Result<Option<Table>> {
    let (first, now) = span(ctx).await?;
    let Some(from) = start(year, month, day) else { return Ok(None) };
    if from + 24 <= first || from > now { return Ok(None) }
    let sums = sums(ctx, "%H", from, from + 24).await?;
    let all = sums.iter().map(|s| s.1).sum();
    let rows = (0..24).map(|h| {
        let hits = hits_of(&sums, h);
        Row { label: hour_name(h), link: None, hits, percent: Some(percent(hits, all)), width: width(hits, all) }
    }).collect();
    Ok(Some(Table { title: format!("{} {} {day}, {year}", t("Hourly Stats for"), month_name(month)), column: "Hour", hours: true, rows }))
}
fn hour_name(h: i64) -> String { format!("{h:02}:00 - {h:02}:59") }

#[derive(Template)]
#[template(path = "statistics/detailed.html")]
struct Detailed<'a> { site: &'a str, since: &'a str, total: i64, today: String, busiest: Option<[(String, i64); 3]>, tables: Vec<Table> }
async fn detailed(ctx: Ctx) -> Result {
    web::enter(&ctx, MODULE).await?;
    let today = date(now() / 3600);
    let (y, m, d) = (today.year(), today.month(), today.day());
    let tables = [Some(years(&ctx).await?), months(&ctx, y).await?, days(&ctx, y, m).await?, hours(&ctx, y, m, d).await?].into_iter().flatten().collect();
    // The last hour of the busiest month, day and hour.
    let busiest = |part: &'static str| {
        let db = ctx.app.db.clone();
        async move { sqlx::query!(r#"SELECT MAX(hour) AS "hour!: i64", SUM(hits) AS "hits!: i64" FROM hits GROUP BY strftime(?, hour * 3600, 'unixepoch') ORDER BY 2 DESC, 1 DESC LIMIT 1"#, part).fetch_optional(&db).await }
    };
    let busiest = match (busiest("%Y-%m").await?, busiest("%Y-%m-%d").await?, busiest("%Y-%m-%d %H").await?) {
        (Some(month), Some(day), Some(hour)) => {
            let ([mo, da], h) = ([date(month.hour), date(day.hour)], date(hour.hour));
            Some([
                (format!("{} {}", month_name(mo.month()), mo.year()), month.hits), (format!("{} {} {}", da.day(), month_name(da.month()), da.year()), day.hits),
                (format!("{} {} {} {}, {}", hour_name(h.hour().into()), t("on"), month_name(h.month()), h.day(), h.year()), hour.hits),
            ])
        }
        _ => None,
    };
    let view = Detailed { site: &ctx.settings.site_name, since: &ctx.settings.start_date, total: total(&ctx).await?, today: short_date(now(), "%d/%m/%Y"), busiest, tables };
    ctx.page(&t("Statistics"), view).await
}

#[derive(Template)]
#[template(path = "statistics/past.html")]
struct Past<'a> { site: &'a str, table: Table }
async fn past(ctx: Ctx, year: i32, month: Option<u32>, day: Option<u32>) -> Result {
    web::enter(&ctx, MODULE).await?;
    let table = match (month, day) { (None, _) => months(&ctx, year).await?, (Some(m), None) => days(&ctx, year, m).await?, (Some(m), Some(d)) => hours(&ctx, year, m, d).await? };
    let Some(table) = table else { return web::not_found(&ctx).await };
    ctx.page(&t("Statistics"), Past { site: &ctx.settings.site_name, table }).await
}

// ---- for advertisers

/// Average page views of a year, a month, a day and an hour, counting only those with visitors.
pub async fn averages(ctx: &Ctx) -> Result<[i64; 4]> {
    let n = sqlx::query!(
        r#"SELECT COALESCE(SUM(hits), 0) AS "hits!: i64", COUNT(DISTINCT strftime('%Y', hour * 3600, 'unixepoch')) AS "years!: i64", COUNT(DISTINCT strftime('%Y-%m', hour * 3600, 'unixepoch')) AS "months!: i64",
             COUNT(DISTINCT hour / 24) AS "days!: i64", COUNT(*) AS "hours!: i64" FROM hits"#
    ).fetch_one(&ctx.app.db).await?;
    Ok([n.years, n.months, n.days, n.hours].map(|parts| (n.hits as f64 / parts.max(1) as f64).round() as i64))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn agents() {
        for (text, browser, system) in [
            ("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0 Safari/537.36 Edg/140.0", "Edge", "Windows"),
            ("Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605 Version/18.0 Mobile Safari/604.1", "Safari", "iOS"),
            ("Mozilla/5.0 (Linux; Android 15) AppleWebKit/537.36 Chrome/140.0 Mobile Safari/537.36", "Chrome", "Android"),
            ("Mozilla/5.0 (compatible; Googlebot/2.1; +http://www.google.com/bot.html)", "Search Engines", "Unknown"),
            ("Mozilla/4.0 (compatible; MSIE 6.0; Windows NT 5.1)", "MSIE", "Windows"), ("Mozilla/4.79 [en] (X11; U; SunOS 5.8 sun4u)", "Netscape", "SunOS"), ("", "Unknown", "Unknown"),
        ] { assert_eq!(agent(text), (browser, system), "{text}") }
    }
    #[test]
    fn shares() {
        assert_eq!([percent(24, 2043), percent(1, 2), percent(1, 1), percent(0, 0), percent(1, 3), percent(1, 1_000_000)], ["1.174", "50", "100", "0", "33.33", "0.000"]);
        assert_eq!([width(210, 2043), width(0, 0), width(1, 1)], [20, 0, 200]);
    }
}
