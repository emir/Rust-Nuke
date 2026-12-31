//! Finding posts and names.
use super::{Board, Forum, Line, PERIODS, Q, number, page, page_count, page_of, pages, period, popup, rights::Act, topic_rows, who};
use crate::{ctx::Ctx, error::Result, i18n::{filters, t}, members::cut, web::path_part};
use askama::Template;
use axum::{Router, extract::Query, routing::get};
use std::collections::HashMap;

pub fn router() -> Router {
    Router::new().route("/forums/search", get(form)).route("/forums/search/results", get(results)).route("/forums/search/users", get(users))
}

const SORTS: [(i64, &str); 5] = [(0, "Post Time"), (1, "Post Subject"), (2, "Topic Title"), (3, "Author"), (4, "Forum")];
const LENGTHS: [(i64, &str); 8] = [(-1, "All"), (0, "0"), (25, "25"), (50, "50"), (100, "100"), (200, "200"), (500, "500"), (1000, "1000")];

#[derive(Template)]
#[template(path = "forums/search.html")]
struct Form<'a> { b: &'a Board, categories: Vec<(i64, String, Vec<Forum>)> }
async fn form(ctx: Ctx) -> Result {
    let b = Board::open(ctx, "search", None).await?;
    let categories = b.categories(|f| b.may(f, Act::View) && b.may(f, Act::Read));
    b.page(&t("Search Query"), Form { b: &b, categories }).await
}

/// What was typed as a query for SQLite's full-text search. Nothing if there is no word to look for.
fn query(typed: &str, all: bool, text_only: bool) -> Option<String> {
    let (mut out, mut without) = (String::new(), vec![]);
    let mut join = None;
    for word in typed.split_whitespace().take(50) {
        match word.to_uppercase().as_str() { "AND" => { join = Some(" AND "); continue } "OR" => { join = Some(" OR "); continue } "NOT" => { join = Some(" NOT "); continue } _ => {} }
        if !word.contains(char::is_alphanumeric) { continue }
        let term = format!("\"{}\"{}", word.trim_matches('*').replace('"', ""), if word.ends_with('*') { "*" } else { "" });
        match join.take() {
            Some(" NOT ") => { without.push(term); continue }
            how => if !out.is_empty() { out += how.unwrap_or(if all { " AND " } else { " OR " }) },
        }
        out += &term;
    }
    if out.is_empty() { return None }
    if !without.is_empty() { out = format!("({out}) NOT ({})", without.join(" OR ")) }
    Some(if text_only { format!("body : ({out})") } else { out })
}

struct Hit { id: i64, topic_id: i64, forum_id: i64, created_at: i64, subject: String, title: String, name: String }
struct Found { id: i64, topic: i64, title: String, forum: (i64, String), writer: String, replies: i64, views: i64, when: String, subject: String, body: String }

#[derive(Template)]
#[template(path = "forums/results.html")]
struct Results<'a> { b: &'a Board, count: usize, lines: Vec<Line>, posts: Vec<Found>, as_posts: bool, pages: String, page_of: String, jump: String }

async fn results(ctx: Ctx, Query(q): Q) -> Result {
    let b = Board::open(ctx, "search", None).await?;
    let get = |name: &str| q.get(name).map_or("", |v| v.trim());
    let mode = get("mode");
    let me = if matches!(mode, "new" | "own") { Some(b.member().await?.id) } else { None };
    let own = me.filter(|_| mode == "own");
    let words = query(get("keywords"), get("terms") == "all", get("fields") == "text");
    let author = Some(get("author")).filter(|a| a.chars().any(|c| c != '*')).map(|a| a.replace('\\', r"\\").replace('%', r"\%").replace('_', r"\_").replace('*', "%"));
    let nothing = || t("No topics or posts met your search criteria");
    if !matches!(mode, "new" | "own" | "unanswered") && words.is_none() && author.is_none() { return b.say(nothing(), &[]).await }
    let since = if mode == "new" { b.last_visit } else { period(&q).1 };
    let (forum, category) = (Some(number(&q, "forum")).filter(|f| *f > 0), Some(number(&q, "cat")).filter(|c| *c > 0));
    let (readable, unanswered) = (b.readable(), mode == "unanswered");
    // CROSS JOIN keeps this order: first the posts, starting with the narrowest choice, then what belongs to them. Newer posts have higher numbers, so old ones need not be read.
    macro_rules! hits {
        ($posts:literal $(, $arg:expr)*) => { sqlx::query_as!(Hit,
            r#"SELECT p.id AS "id!: i64", p.topic_id AS "topic_id!: i64", t.forum_id AS "forum_id!: i64", p.created_at AS "created_at!: i64", p.subject AS "subject!: String",
                 t.title AS "title!: String", COALESCE(u.username, p.name) AS "name!: String"
               FROM "# + $posts + r#" CROSS JOIN forum_topics t ON t.id = p.topic_id CROSS JOIN forums f ON f.id = t.forum_id LEFT JOIN users u ON u.id = p.user_id
               WHERE t.forum_id IN (SELECT value FROM json_each(?1)) AND p.created_at > ?2
                 AND p.id > CASE WHEN ?2 = 0 THEN 0 ELSE COALESCE((SELECT MAX(id) FROM forum_posts WHERE created_at <= ?2), 0) END
                 AND (?3 IS NULL OR t.forum_id = ?3) AND (?4 IS NULL OR f.category_id = ?4)
                 AND (NOT ?5 OR t.replies = 0) AND (?6 IS NULL OR p.id IN (SELECT rowid FROM forum_search WHERE forum_search MATCH ?6))
               ORDER BY p.id DESC LIMIT 5000"#, readable, since, forum, category, unanswered, words $(, $arg)*).fetch_all(b.db()).await? };
    }
    let mut hits = if own.is_some() || author.is_some() {
        let written = sqlx::query_scalar!(
            r#"SELECT json_group_array(id) AS "ids!: String" FROM (
                 SELECT id FROM forum_posts WHERE user_id = ?1 AND ?2 IS NULL
                 UNION ALL SELECT id FROM forum_posts WHERE user_id IN (SELECT id FROM users WHERE username LIKE ?2 ESCAPE '\') AND (?1 IS NULL OR user_id = ?1)
                 UNION ALL SELECT id FROM forum_posts WHERE user_id IS NULL AND name LIKE ?2 ESCAPE '\' AND ?1 IS NULL)"#, own, author
        ).fetch_one(b.db()).await?;
        hits!("json_each(?7) j CROSS JOIN forum_posts p ON p.id = j.value", written)
    } else if words.is_some() {
        hits!("(SELECT rowid AS id FROM forum_search WHERE forum_search MATCH ?6) w CROSS JOIN forum_posts p ON p.id = w.id")
    } else if unanswered {
        hits!("forum_topics r CROSS JOIN forum_posts p ON r.replies = 0 AND r.moved_to IS NULL AND p.id = r.first_post")
    } else {
        hits!("forum_posts p")
    };
    match number(&q, "sort") {
        1 => hits.sort_by_cached_key(|h| h.subject.to_lowercase()),
        2 => hits.sort_by_cached_key(|h| h.title.to_lowercase()),
        3 => hits.sort_by_cached_key(|h| h.name.to_lowercase()),
        4 => hits.sort_by_key(|h| b.forums.iter().position(|f| f.id == h.forum_id)),
        _ => hits.sort_by_key(|h| (h.created_at, h.id)),
    }
    if get("dir") != "asc" { hits.reverse() }
    let as_posts = get("show") == "posts";
    if !as_posts {
        let mut seen = std::collections::HashSet::new();
        hits.retain(|h| seen.insert(h.topic_id));
    }
    if hits.is_empty() { return b.say(nothing(), &[]).await }
    let size = if as_posts { b.ctx.settings.forum_posts } else { b.ctx.settings.forum_topics };
    let page = page(&q, hits.len() as i64, size);
    let shown: Vec<&Hit> = hits.iter().skip(((page - 1) * size) as usize).take(size as usize).collect();
    let (mut lines, mut posts) = (vec![], vec![]);
    let ids: Vec<i64> = shown.iter().map(|h| if as_posts { h.id } else { h.topic_id }).collect();
    let list = serde_json::to_string(&ids).expect("numbers");
    if as_posts {
        let rows = sqlx::query!(
            "SELECT p.id, p.user_id, p.body, p.html, p.bbcode, p.smilies, t.replies, t.views FROM forum_posts p JOIN forum_topics t ON t.id = p.topic_id WHERE p.id IN (SELECT value FROM json_each(?))", list
        ).fetch_all(b.db()).await?;
        let length = if q.contains_key("chars") { number(&q, "chars") } else { 200 };
        for h in shown {
            let Some(p) = rows.iter().find(|r| r.id == h.id) else { continue };
            let body = if length < 0 { b.render(&p.body, p.html, p.bbcode, p.smilies) } else {
                let plain = super::bbcode::plain(&b.censor(&p.body));
                let short = cut(&plain, length as usize);
                super::bbcode::esc(&short) + if short.len() < plain.len() { " ..." } else { "" }
            };
            posts.push(Found {
                id: h.id, topic: h.topic_id, title: b.censor(&h.title), forum: b.forums.iter().find(|f| f.id == h.forum_id).map(|f| (f.id, f.name.clone())).unwrap_or_default(),
                writer: who(p.user_id, &h.name), replies: p.replies, views: p.views, when: b.date(h.created_at), subject: b.censor(&h.subject), body,
            });
        }
    } else {
        let me = b.id();
        let mut rows: HashMap<i64, _> = topic_rows!("WHERE t.id IN (SELECT value FROM json_each(?))", me, b.read_to, list).fetch_all(b.db()).await?.into_iter().map(|r| (r.id, r)).collect();
        lines = ids.iter().filter_map(|id| rows.remove(id)).map(|r| b.line(r)).collect();
    }
    let mut kept: Vec<_> = q.iter().filter(|(n, v)| *n != "page" && !v.is_empty()).map(|(n, v)| format!("{}={}&", path_part(n), path_part(v))).collect();
    kept.sort();
    let (total, url) = (hits.len() as i64, format!("/forums/search/results?{}page=", kept.concat()));
    debug_assert!(page <= page_count(total, size));
    let view = Results { count: hits.len(), lines, posts, as_posts, pages: pages(total, size, page, &url), page_of: page_of(total, size, page), jump: b.jump(None)?, b: &b };
    b.page(&t("Search"), view).await
}

#[derive(Template)]
#[template(path = "forums/find_user.html")]
struct FindUser<'a> { typed: &'a str, names: Option<Vec<String>> }
/// The small window behind "Find a username".
async fn users(ctx: Ctx, Query(q): Q) -> Result {
    let b = Board::load(ctx, "popup", None).await?;
    let typed = q.get("search_username").map_or("", |v| v.trim());
    let names = if typed.is_empty() { None } else {
        let like = typed.replace('\\', r"\\").replace('%', r"\%").replace('_', r"\_").replace('*', "%");
        Some(sqlx::query_scalar!(r"SELECT username FROM users WHERE username LIKE ? ESCAPE '\' ORDER BY username LIMIT 200", like).fetch_all(b.db()).await?)
    };
    popup(&t("Find a username"), FindUser { typed, names })
}

#[cfg(test)]
mod tests {
    use super::query;

    #[test]
    fn queries() {
        let q = |s| query(s, false, false).unwrap_or_default();
        assert_eq!(q("red blue"), r#""red" OR "blue""#);
        assert_eq!(query("red blue", true, true).unwrap(), r#"body : ("red" AND "blue")"#);
        assert_eq!(q("red and blu* not green"), r#"("red" AND "blu"*) NOT ("green")"#);
        assert_eq!(q(r#"a"b ) ( " *"#), r#""ab""#);
        assert_eq!((q("not x"), q("and"), q("")), Default::default());
    }
}
