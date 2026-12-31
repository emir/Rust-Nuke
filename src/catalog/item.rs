//! One item: visiting it, its profile, comments, editorial and votes.
use super::{Item, Kind, find, page};
use crate::{ctx::{Ctx, Fields}, db::{self, Tx, now}, error::Result, i18n::{filters, t}, members::{award, clean_html, cut}, text, web};
use askama::Template;

pub async fn visit(ctx: Ctx, k: Kind, id: i64) -> Result {
    let i = find(&ctx, k, id).await?;
    sqlx::query!("UPDATE catalog_items SET hits = hits + 1 WHERE id = ?", id).execute(&ctx.app.db).await?;
    award(&ctx, k.activities()[0]).await?;
    web::go_away(&i.url)
}
/// Any one of the links.
pub async fn random(ctx: Ctx) -> Result {
    let k = Kind::Links;
    web::enter(&ctx, k.module()).await?;
    match sqlx::query_scalar!("SELECT id FROM catalog_items WHERE approved AND kind = 'links' ORDER BY RANDOM() LIMIT 1").fetch_optional(&ctx.app.db).await? {
        Some(id) => visit(ctx, k, id).await,
        None => web::go(k.path()),
    }
}

// ---- the profile

/// Votes of members, guests or visitors of other sites.
struct Voters { title: &'static str, none: &'static str, note: Option<&'static str>, count: i64, average: String, high: String, low: String, comments: Option<i64>, bars: Vec<Bar> }
struct Bar { height: i64, text: String }

#[derive(Template)]
#[template(path = "catalog/details.html")]
struct Details { k: Kind, i: Item, member: bool, voters: Vec<Voters> }

pub async fn details(ctx: Ctx, k: Kind, id: i64) -> Result {
    let i = find(&ctx, k, id).await?;
    let votes = sqlx::query!("SELECT voter, rating FROM catalog_votes WHERE item_id = ?", id).fetch_all(&ctx.app.db).await?;
    let voters = [
        ("member", "Registered Users", "No Registered User Votes", Some("* Note: This Resource weighs Registered vs. Unregistered users ratings 10 To 1."), Some(i.comments)),
        ("guest", "Unregistered Users", "No Unregistered User Votes", Some("* Note: This Resource weighs Registered vs. Outside voters ratings 20 To 1."), None),
        ("outside", "Outside Voters", "No Outside Votes", None, None),
    ].into_iter().map(|(who, title, none, note, comments)| {
        let ratings: Vec<i64> = votes.iter().filter(|v| v.voter == who).map(|v| v.rating).collect();
        let count = ratings.len() as i64;
        let each: Vec<i64> = (1..=10).map(|n| ratings.iter().filter(|r| **r == n).count() as i64).collect();
        let most = each.iter().max().copied().unwrap_or(0).max(1);
        let bars = each.iter().map(|n| Bar {
            height: (n * 70 / most).max(1),
            text: t("{n} votes ({p}% total votes)").replace("{n}", &n.to_string()).replace("{p}", &format!("{:.1}", *n as f64 * 100.0 / count.max(1) as f64)),
        }).collect();
        let edge = |r: Option<&i64>| r.map_or(String::new(), |r| r.to_string());
        let average = if count > 0 { text::average(Some(ratings.iter().sum::<i64>() as f64 / count as f64)) } else { String::new() };
        Voters { title, none, note, count, average, high: edge(ratings.iter().max()), low: edge(ratings.iter().min()), comments, bars }
    }).collect();
    page(&ctx, k, &format!("{}: {}", k.title(), i.title), Details { k, i, member: ctx.user.is_some(), voters }).await
}

struct Comment { name: String, known: bool, rating: i64, comment: String, created_at: i64, average: f64, ratings: i64 }
impl Comment {
    fn when(&self) -> String { text::plain_date(self.created_at) }
    fn average(&self) -> String { format!("{:.1}", self.average) }
    fn html(&self) -> String { clean_html(&self.comment) }
}
#[derive(Template)]
#[template(path = "catalog/comments.html")]
struct Comments { k: Kind, i: Item, member: bool, admin: bool, list: Vec<Comment> }

pub async fn comments(ctx: Ctx, k: Kind, id: i64) -> Result {
    let i = find(&ctx, k, id).await?;
    let kind = k.key();
    let list = sqlx::query_as!(Comment,
        r#"SELECT COALESCE(u.username, v.name) AS "name!: String", u.id IS NOT NULL AS "known!: bool", rating, comment, v.created_at,
             COALESCE((SELECT AVG(o.rating) FROM catalog_votes o JOIN catalog_items i ON i.id = o.item_id WHERE o.user_id = v.user_id AND i.kind = ?1), rating * 1.0) AS "average!: f64",
             MAX(1, (SELECT COUNT(*) FROM catalog_votes o JOIN catalog_items i ON i.id = o.item_id WHERE o.user_id = v.user_id AND i.kind = ?1)) AS "ratings!: i64"
           FROM catalog_votes v LEFT JOIN users u ON u.id = v.user_id WHERE item_id = ?2 AND comment <> '' ORDER BY v.created_at DESC, v.id DESC"#, kind, id
    ).fetch_all(&ctx.app.db).await?;
    page(&ctx, k, &format!("{}: {}", k.title(), i.title), Comments { k, i, member: ctx.user.is_some(), admin: ctx.manages(k.module()), list }).await
}

pub struct Text { pub admin: String, pub title: String, pub body: String, pub created_at: i64 }
impl Text {
    pub fn when(&self) -> String {
        let day = |f| text::short_date(self.created_at, f);
        format!("{}-{}-{}", day("%d"), text::month_name(day("%m").parse().unwrap_or(1)), day("%Y"))
    }
    pub fn html(&self) -> String { clean_html(&self.body) }
}
pub async fn editorial_of(ctx: &Ctx, id: i64) -> Result<Option<Text>> {
    Ok(sqlx::query_as!(Text, "SELECT admin, title, body, created_at FROM catalog_editorials WHERE item_id = ?", id).fetch_optional(&ctx.app.db).await?)
}
#[derive(Template)]
#[template(path = "catalog/editorial.html")]
struct Editorial { k: Kind, i: Item, member: bool, text: Option<Text> }

pub async fn editorial(ctx: Ctx, k: Kind, id: i64) -> Result {
    let i = find(&ctx, k, id).await?;
    let text = editorial_of(&ctx, id).await?;
    page(&ctx, k, &format!("{}: {}", k.title(), i.title), Editorial { k, i, member: ctx.user.is_some(), text }).await
}

// ---- votes

#[derive(Template)]
#[template(path = "catalog/rate.html")]
struct Rate { k: Kind, i: Item, member: bool }
pub async fn rate(ctx: Ctx, k: Kind, id: i64) -> Result {
    let i = find(&ctx, k, id).await?;
    page(&ctx, k, &k.title(), Rate { k, i, member: ctx.user.is_some() }).await
}

#[derive(Template)]
#[template(path = "catalog/voted.html")]
struct Voted<'a> { k: Kind, i: &'a Item, member: bool, site: &'a str, problem: Option<String>, logged: bool, outside: bool }

/// Votes of a member count 20 times, those of a guest twice and those from other sites once.
pub async fn recount(tx: &mut Tx, id: i64) -> Result<()> {
    sqlx::query!(
        "UPDATE catalog_items SET
           votes = (SELECT COUNT(*) FROM catalog_votes WHERE item_id = ?1), comments = (SELECT COUNT(*) FROM catalog_votes WHERE item_id = ?1 AND comment <> ''),
           rating = COALESCE((SELECT 1.0 * SUM(rating * w) / SUM(w) FROM (SELECT rating, CASE voter WHEN 'member' THEN 20 WHEN 'guest' THEN 2 ELSE 1 END AS w FROM catalog_votes WHERE item_id = ?1)), 0)
         WHERE id = ?1", id
    ).execute(&mut **tx).await?;
    Ok(())
}

/// `outside`: from a form on another site, whoever the visitor is here.
pub async fn vote(ctx: Ctx, k: Kind, id: i64, form: Fields, outside: bool) -> Result {
    let i = find(&ctx, k, id).await?;
    let back = format!("{}/{id}", k.path());
    if let Some(page) = web::too_many_posts(&ctx, &back).await? { return Ok(page) }
    let user = ctx.user.as_ref().filter(|_| !outside);
    let rating = form.int("rating");
    let (mut problem, mut logged, mut commented) = (None, false, false);
    if !(1..=10).contains(&rating) || form.has_trap() {
        problem = Some(t("No rating selected - no vote tallied"));
    } else if user.is_some_and(|u| i.submitter_id == Some(u.id)) {
        (problem, logged) = (Some(t("You cannot vote on a link you submitted.")), true);
    } else {
        let voter = if outside { "outside" } else if user.is_some() { "member" } else { "guest" };
        let (user_id, name) = (user.map(|u| u.id), user.map_or("", |u| u.username.as_str()));
        let comment = if user.is_some() { cut(&text::censor(&ctx.settings, form.get("ratingcomments")), 2000) } else { String::new() };
        let (now, since) = (now(), now() - 86400);
        let mut tx = db::write(&ctx.app.db).await?;
        let new = sqlx::query!(
            "INSERT INTO catalog_votes (item_id, voter, user_id, name, ip, rating, comment, created_at) SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8
             WHERE ?3 IS NOT NULL OR NOT EXISTS (SELECT 1 FROM catalog_votes WHERE item_id = ?1 AND voter = ?2 AND ip = ?5 AND created_at > ?9)
             ON CONFLICT DO NOTHING", id, voter, user_id, name, ctx.ip, rating, comment, now, since
        ).execute(&mut *tx).await?.rows_affected() > 0;
        if new {
            recount(&mut tx, id).await?;
            commented = !comment.is_empty();
        } else {
            logged = user.is_some();
            problem = Some(t(match voter {
                "member" => "Vote for a resource only once.",
                "guest" => "You have already voted for this resource in the past 1 day(s).",
                _ => "Only one vote per IP address allowed every 1 day(s).",
            }));
        }
        tx.commit().await?;
    }
    if problem.is_none() && user.is_some() {
        award(&ctx, k.activities()[1]).await?;
        if commented { award(&ctx, k.activities()[2]).await? }
    }
    page(&ctx, k, &k.title(), Voted { k, i: &i, member: ctx.user.is_some(), site: &ctx.settings.site_name, problem, logged, outside }).await
}

#[derive(Template)]
#[template(path = "catalog/outside.html")]
struct Outside<'a> { k: Kind, i: Item, site: &'a str, url: String }
pub async fn outside(ctx: Ctx, k: Kind, id: i64) -> Result {
    let i = find(&ctx, k, id).await?;
    let url = format!("{}{}/{id}/rate", ctx.settings.site_url.trim_end_matches('/'), k.path());
    page(&ctx, k, &k.title(), Outside { k, i, site: &ctx.settings.site_name, url }).await
}
