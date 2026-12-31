//! Search: stories, their comments, members and reviews.
use crate::{ctx::Ctx, db::now, error::Result, i18n::{filters, t}, members::cut, modules::{self, Access}, text, web::{self, path_part}};
use askama::Template;
use axum::{Router, extract::Query, routing::get};
use std::collections::HashMap;

const MODULE: &str = "Search";
const PER_PAGE: i64 = 10;
const DAYS: [(i64, &str); 6] = [(0, "All"), (7, "1 week"), (14, "2 weeks"), (30, "1 month"), (60, "2 months"), (90, "3 months")];

pub fn router() -> Router {
    Router::new().route("/search", get(async |ctx: Ctx, Query(q): Query<HashMap<String, String>>| {
        web::enter(&ctx, MODULE).await?;
        let html = page(&ctx, &q).await?;
        ctx.html(&t("Search"), &html).await
    }))
}
pub async fn home(ctx: &Ctx) -> Result<String> { page(ctx, &HashMap::new()).await }

/// What may be searched depends on the modules this visitor may open.
pub async fn open(ctx: &Ctx, module: &str) -> Result<bool> { Ok(modules::access(ctx, module).await? == Access::Granted) }

struct Topic { id: i64, title: String, image: String }
enum Hit {
    Story { id: i64, title: String, author: Option<String>, linked: bool, admin: Option<String>, when: String, found: &'static str, topic_id: i64, topic: String, comments: Option<i64> },
    Comment { id: i64, story_id: i64, title: String, name: String, member: bool, when: String, story: String, replies: i64 },
    User { id: i64, username: String, name: String },
    Review { id: i64, title: String, reviewer: String, score: i64, pages: usize },
}

#[derive(Template)]
#[template(path = "search/page.html")]
struct Page {
    heading: String, image: (String, String), query: String, topics: Vec<Topic>, topic: i64, categories: Vec<(i64, String)>, category: i64,
    authors: Vec<String>, author: String, days: i64, periods: &'static [(i64, &'static str)], kinds: Vec<(&'static str, &'static str)>, kind: String, story: Option<i64>,
    short: bool, hits: Option<Vec<Hit>>, anonymous: String, admin: bool, previous: Option<String>, next: Option<String>, more: Option<More>,
}
struct More { places: Vec<(&'static str, String, i64)>, word: String }

async fn page(ctx: &Ctx, q: &HashMap<String, String>) -> Result<String> {
    let db = &ctx.app.db;
    let get = |name: &str| q.get(name).map_or("", |v| v.trim());
    let int = |name: &str| get(name).parse::<i64>().unwrap_or(0);
    let news = open(ctx, "News").await?;
    let mut kinds = vec![];
    if news { kinds.push(("stories", "Stories")) }
    if news && ctx.settings.article_comm { kinds.push(("comments", "Comments")) }
    kinds.push(("users", "Users"));
    if open(ctx, "Reviews").await? && sqlx::query_scalar!(r#"SELECT EXISTS (SELECT 1 FROM reviews WHERE approved) AS "e!: bool""#).fetch_one(db).await? { kinds.push(("reviews", "Reviews")) }

    let query = cut(get("query"), 100);
    // "All comments of this story": only together with a story the visitor may read.
    let story = if news { crate::news::find(ctx, int("sid")).await?.filter(|_| ctx.settings.article_comm) } else { None };
    let wanted = if story.is_some() { "comments" } else { get("type") };
    let kind = kinds.iter().find(|k| k.0 == wanted).unwrap_or(&kinds[0]).0;

    let topics = sqlx::query_as!(Topic, "SELECT id, title, image FROM topics ORDER BY title COLLATE NOCASE").fetch_all(db).await?;
    let categories: Vec<_> = sqlx::query!("SELECT id, title FROM categories ORDER BY title COLLATE NOCASE").fetch_all(db).await?.into_iter().map(|c| (c.id, c.title)).collect();
    let authors = sqlx::query_scalar!("SELECT DISTINCT admin FROM stories WHERE live AND admin <> '' ORDER BY admin COLLATE NOCASE").fetch_all(db).await?;
    let topic = topics.iter().find(|x| x.id == int("topic"));
    let category = categories.iter().find(|c| c.0 == int("category")).map_or(0, |c| c.0);
    let author = authors.iter().find(|a| *a == get("author")).cloned().unwrap_or_default();
    let days = DAYS.iter().find(|d| d.0 == int("days")).map_or(0, |d| d.0);

    let short = !query.is_empty() && query.chars().count() < 3;
    // Without a word, only the stories of one author are listed.
    let run = if query.is_empty() { kind == "stories" && !author.is_empty() } else { !short };
    let number = int("page").clamp(1, 1_000_000);
    let (skip, max) = ((number - 1) * PER_PAGE, PER_PAGE + 1);
    let like = text::contains(&query);
    let topic_id = topic.map_or(0, |x| x.id);
    let since = if days == 0 { 0 } else { now() - days * 86400 };
    let mut hits = if !run { None } else { Some(match kind {
        "stories" => sqlx::query!(
            r#"SELECT s.id, s.title, author, author_id, admin, admin_id, published_at, topic_id, t.title AS topic, comments_open,
                 s.title LIKE ?1 ESCAPE '\' AS "in_title!: bool", (intro LIKE ?1 ESCAPE '\' OR body LIKE ?1 ESCAPE '\' OR notes LIKE ?1 ESCAPE '\') AS "in_text!: bool",
                 (SELECT COUNT(*) FROM comments m WHERE m.story_id = s.id AND m.approved) AS "comments!: i64"
               FROM stories s JOIN topics t ON t.id = topic_id
               WHERE live AND (s.title LIKE ?1 ESCAPE '\' OR intro LIKE ?1 ESCAPE '\' OR body LIKE ?1 ESCAPE '\' OR notes LIKE ?1 ESCAPE '\')
                 AND (?2 = 0 OR topic_id = ?2) AND (?3 = 0 OR category_id = ?3) AND (?4 = '' OR admin = ?4) AND published_at >= ?5
               ORDER BY published_at DESC, s.id DESC LIMIT ?6 OFFSET ?7"#, like, topic_id, category, author, since, max, skip
        ).fetch_all(db).await?.into_iter().map(|s| Hit::Story {
            id: s.id, title: s.title, linked: s.author_id.is_some(), author: Some(s.author).filter(|a| !a.is_empty()), admin: Some(s.admin).filter(|a| !a.is_empty()),
            when: text::long_date(s.published_at), topic_id: s.topic_id, topic: s.topic, comments: (ctx.settings.article_comm && s.comments_open).then_some(s.comments),
            found: match (query.is_empty(), s.in_title, s.in_text) { (true, ..) => "", (_, true, true) => "Match on Title and Article's text", (_, true, _) => "Match on Title", _ => "Match on Article's text" },
        }).collect(),
        "comments" => {
            let sid = story.as_ref().map(|s| s.id);
            sqlx::query!(
                r#"SELECT c.id, story_id AS "story_id!", c.subject, c.name, user_id, u.username AS "username?", c.created_at, s.title AS story,
                     (SELECT COUNT(*) FROM comments r WHERE r.parent_id = c.id AND r.approved) AS "replies!: i64"
                   FROM comments c JOIN stories s ON s.id = story_id LEFT JOIN users u ON u.id = user_id
                   WHERE c.approved AND live AND comments_open AND (c.subject LIKE ?1 ESCAPE '\' OR c.body LIKE ?1 ESCAPE '\') AND (?2 IS NULL OR story_id = ?2)
                     AND (?3 = 0 OR topic_id = ?3) AND (?4 = 0 OR category_id = ?4) AND (?5 = '' OR admin = ?5) AND c.created_at >= ?6
                   ORDER BY c.created_at DESC, c.id DESC LIMIT ?7 OFFSET ?8"#, like, sid, topic_id, category, author, since, max, skip
            ).fetch_all(db).await?.into_iter().map(|c| Hit::Comment {
                id: c.id, story_id: c.story_id, title: if c.subject.is_empty() { format!("[{}]", t("No Subject")) } else { c.subject },
                member: c.username.is_some(), name: c.username.unwrap_or(c.name), when: text::long_date(c.created_at), story: c.story, replies: c.replies,
            }).collect()
        }
        "users" => sqlx::query!(
            r"SELECT id, username, name FROM users WHERE username LIKE ?1 ESCAPE '\' OR name LIKE ?1 ESCAPE '\' OR bio LIKE ?1 ESCAPE '\' ORDER BY username LIMIT ?2 OFFSET ?3", like, max, skip
        ).fetch_all(db).await?.into_iter().map(|u| Hit::User { id: u.id, username: u.username, name: u.name }).collect(),
        _ => sqlx::query!(
            r"SELECT id, title, body, reviewer, score FROM reviews WHERE approved AND (title LIKE ?1 ESCAPE '\' OR body LIKE ?1 ESCAPE '\' OR reviewer LIKE ?1 ESCAPE '\') ORDER BY created_at DESC, id DESC LIMIT ?2 OFFSET ?3", like, max, skip
        ).fetch_all(db).await?.into_iter().map(|r| Hit::Review { id: r.id, title: r.title, reviewer: r.reviewer, score: r.score, pages: r.body.split("<!--pagebreak-->").count() }).collect(),
    }) };
    let another = hits.as_ref().is_some_and(|h: &Vec<Hit>| h.len() as i64 > PER_PAGE);
    if let Some(h) = &mut hits { h.truncate(PER_PAGE as usize) }
    let link = |n: i64| format!(
        "/search?query={}&type={kind}&topic={topic_id}&category={category}&author={}&days={days}{}&page={n}", path_part(&query), path_part(&author),
        story.as_ref().map_or(String::new(), |s| format!("&sid={}", s.id))
    );
    let more = if hits.is_some() && !query.is_empty() { Some(elsewhere(ctx, &query).await?) } else { None };
    Ok(Page {
        heading: match (&story, kind) {
            (Some(s), _) => format!("{} {}", t("Search All Comments in Story:"), s.title),
            (_, "users") => t("Search Users"),
            (_, "reviews") => t("Search in Reviews"),
            _ => format!("{} {}", t("Search in"), topic.map_or_else(|| t("All Topics"), |x| x.title.clone())),
        },
        image: topic.map_or_else(|| ("/static/images/topics/AllTopics.gif".into(), t("All Topics")), |x| (crate::news::topics::image_url(x.id, &x.image), x.title.clone())),
        previous: (hits.is_some() && number > 1).then(|| link(number - 1)), next: another.then(|| link(number + 1)),
        topic: topic_id, topics, categories, category, authors, author, days, periods: &DAYS, kind: kind.into(), kinds, story: story.map(|s| s.id),
        query, short, hits, anonymous: ctx.settings.anonymous.clone(), admin: ctx.manages("News"), more,
    }.render()?)
}

/// "Didn't find what you're looking for?"
async fn elsewhere(ctx: &Ctx, query: &str) -> Result<More> {
    let (db, like, word) = (&ctx.app.db, text::contains(query), path_part(query));
    let mut places = vec![];
    for (module, kind, label) in [("Downloads", "downloads", "Downloads"), ("Web_Links", "links", "Web Links")] {
        if !open(ctx, module).await? { continue }
        let n = sqlx::query_scalar!(
            r#"SELECT COUNT(*) AS "n!: i64" FROM catalog_items WHERE kind = ?1 AND approved AND (title LIKE ?2 ESCAPE '\' OR description LIKE ?2 ESCAPE '\')"#, kind, like
        ).fetch_one(db).await?;
        places.push((label, format!("/{}/search?query={word}", if kind == "links" { "web-links" } else { kind }), n));
    }
    if open(ctx, "Encyclopedia").await? {
        // One line for each encyclopedia: they are searched one at a time.
        for e in sqlx::query!(
            r#"SELECT e.id, (SELECT COUNT(*) FROM encyclopedia_terms t WHERE encyclopedia_id = e.id AND (t.title LIKE ?1 ESCAPE '\' OR t.body LIKE ?1 ESCAPE '\')) AS "n!: i64"
               FROM encyclopedias e WHERE active ORDER BY e.id"#, like
        ).fetch_all(db).await? {
            if e.n > 0 { places.push(("Encyclopedia", format!("/encyclopedia/search?eid={}&query={word}", e.id), e.n)) }
        }
    }
    Ok(More { places, word })
}
