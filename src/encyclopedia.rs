//! Encyclopedias: terms with an explanation, listed by letter.
use crate::{ctx::Ctx, error::Result, i18n::{filters, t}, members::{cut, page_html}, text, web};
use askama::Template;
use axum::{Router, extract::{Path, Query}, routing::get};
use std::collections::HashMap;

const MODULE: &str = "Encyclopedia";
pub fn router() -> Router {
    Router::new()
        .route("/encyclopedia", get(async |ctx: Ctx| { web::enter(&ctx, MODULE).await?; ctx.html(&t("Encyclopedia"), &home(&ctx).await?).await }))
        .route("/encyclopedia/{id}", get(show))
        .route("/encyclopedia/{id}/letter/{letter}", get(letter))
        .route("/encyclopedia/term/{id}", get(term))
        .route("/encyclopedia/search", get(search))
}

#[derive(Default)]
pub struct Encyclopedia { pub id: i64, pub title: String, pub description: String, pub active: bool, pub terms: i64 }
impl Encyclopedia { pub fn html(&self) -> String { page_html(&self.description) } }
pub struct Term { pub id: i64, pub encyclopedia_id: i64, pub title: String, pub body: String, pub reads: i64 }

pub async fn all(ctx: &Ctx) -> Result<Vec<Encyclopedia>> {
    Ok(sqlx::query_as!(Encyclopedia,
        r#"SELECT id, title, description, active, (SELECT COUNT(*) FROM encyclopedia_terms t WHERE t.encyclopedia_id = e.id) AS "terms!: i64" FROM encyclopedias e ORDER BY title COLLATE NOCASE"#
    ).fetch_all(&ctx.app.db).await?)
}
pub async fn find(ctx: &Ctx, id: i64) -> Result<Encyclopedia> {
    match all(ctx).await?.into_iter().find(|e| e.id == id) { Some(e) => Ok(e), None => Err(web::not_found(ctx).await?.into()) }
}
/// The first characters of all its terms.
pub async fn used(ctx: &Ctx, id: i64) -> Result<Vec<char>> {
    let titles = sqlx::query_scalar!("SELECT title FROM encyclopedia_terms WHERE encyclopedia_id = ?", id).fetch_all(&ctx.app.db).await?;
    Ok(titles.iter().filter_map(|t| t.chars().next()).map(|c| c.to_ascii_uppercase()).collect())
}
pub async fn terms(ctx: &Ctx, id: i64, letter: char) -> Result<Vec<(i64, String)>> {
    let letter = letter.to_string();
    Ok(sqlx::query!("SELECT id, title FROM encyclopedia_terms WHERE encyclopedia_id = ? AND substr(title, 1, 1) = ? COLLATE NOCASE ORDER BY title COLLATE NOCASE", id, letter)
        .fetch_all(&ctx.app.db).await?.into_iter().map(|r| (r.id, r.title)).collect())
}
pub async fn find_term(ctx: &Ctx, id: i64) -> Result<Term> {
    match sqlx::query_as!(Term, "SELECT id, encyclopedia_id, title, body, reads FROM encyclopedia_terms WHERE id = ?", id).fetch_optional(&ctx.app.db).await? {
        Some(t) => Ok(t),
        None => Err(web::not_found(ctx).await?.into()),
    }
}

#[derive(Template)]
#[template(path = "encyclopedia/index.html")]
struct Index<'a> { site: &'a str, active: Vec<Encyclopedia>, inactive: Vec<Encyclopedia>, admin: bool }
pub async fn home(ctx: &Ctx) -> Result<String> {
    let admin = ctx.manages(MODULE);
    let (active, mut inactive): (Vec<_>, Vec<_>) = all(ctx).await?.into_iter().partition(|e| e.active);
    if !admin { inactive.clear() }
    Ok(Index { site: &ctx.settings.site_name, active, inactive, admin }.render()?)
}

#[derive(Template)]
#[template(path = "encyclopedia/show.html")]
struct Show<'a> { site: &'a str, e: &'a Encyclopedia, rows: [Vec<char>; 2], used: Vec<char>, base: String }
/// Visitors only see an active one.
async fn open(ctx: &Ctx, id: i64) -> Result<Encyclopedia> {
    web::enter(ctx, MODULE).await?;
    let e = find(ctx, id).await?;
    if e.active || ctx.manages(MODULE) { return Ok(e) }
    Err(ctx.page(&e.title, Closed { title: &e.title }).await?.into())
}
#[derive(Template)]
#[template(path = "encyclopedia/closed.html")]
struct Closed<'a> { title: &'a str }
async fn show(ctx: Ctx, Path(id): Path<i64>) -> Result {
    let e = open(&ctx, id).await?;
    ctx.page(&e.title, Show { site: &ctx.settings.site_name, e: &e, rows: text::letters(19), used: used(&ctx, id).await?, base: format!("/encyclopedia/{id}/letter") }).await
}

#[derive(Template)]
#[template(path = "encyclopedia/letter.html")]
struct Letter<'a> { e: &'a Encyclopedia, letter: char, terms: Vec<(i64, String)> }
async fn letter(ctx: Ctx, Path((id, letter)): Path<(i64, char)>) -> Result {
    let e = open(&ctx, id).await?;
    ctx.page(&e.title, Letter { e: &e, letter, terms: terms(&ctx, id, letter).await? }).await
}

#[derive(Template)]
#[template(path = "encyclopedia/term.html")]
struct Page<'a> { site: &'a str, e: &'a Encyclopedia, w: &'a Term, html: String, page: i64, pages: i64, admin: bool, base: String, back: String }
async fn term(ctx: Ctx, Path(id): Path<i64>, Query(q): Query<HashMap<String, String>>) -> Result {
    web::enter(&ctx, MODULE).await?;
    let mut w = find_term(&ctx, id).await?;
    let e = find(&ctx, w.encyclopedia_id).await?;
    let admin = ctx.manages(MODULE);
    if !e.active && !admin { return ctx.page(&t("Encyclopedia"), Inactive).await }
    let query = q.get("query").map_or("", |q| q.as_str());
    let body = std::mem::take(&mut w.body);
    let (part, page, pages) = text::page_of(&body, q.get("page").and_then(|n| n.parse().ok()).unwrap_or(1));
    if page == 1 {
        sqlx::query!("UPDATE encyclopedia_terms SET reads = reads + 1 WHERE id = ?", id).execute(&ctx.app.db).await?;
        w.reads += 1;
    }
    let base = if query.is_empty() { "?page=".into() } else { format!("?query={}&page=", web::path_part(query)) };
    let back = match w.title.chars().next() { Some(c) => format!("/encyclopedia/{}/letter/{}", e.id, web::path_part(&c.to_uppercase().to_string())), None => format!("/encyclopedia/{}", e.id) };
    let html = text::highlight(&page_html(part), query);
    ctx.page(&w.title, Page { site: &ctx.settings.site_name, e: &e, w: &w, html, page, pages, admin, base, back }).await
}
#[derive(Template)]
#[template(source = r#"<section class="table-box">
<p>{{ "Sorry, this page is not active..."|t }}</p>
</section>"#, ext = "html")]
struct Inactive;

#[derive(Template)]
#[template(path = "encyclopedia/search.html")]
struct Search { e: Option<Encyclopedia>, query: String, encoded: String, titles: Vec<(i64, String)>, texts: Vec<(i64, String)> }
/// `eid`: only in this one.
async fn search(ctx: Ctx, Query(q): Query<HashMap<String, String>>) -> Result {
    web::enter(&ctx, MODULE).await?;
    let query = cut(q.get("query").map_or("", |q| q.trim()), 100);
    let e = match q.get("eid").and_then(|id| id.parse::<i64>().ok()).filter(|id| *id != 0) { Some(id) => Some(open(&ctx, id).await?), None => None };
    let (mut titles, mut texts) = (vec![], vec![]);
    if !query.is_empty() {
        let (id, like, admin) = (e.as_ref().map(|e| e.id), text::contains(&query), ctx.manages(MODULE));
        let found = sqlx::query!(
            r#"SELECT t.id, t.title, t.title LIKE ?1 ESCAPE '\' AS "in_title!: bool", t.body LIKE ?1 ESCAPE '\' AS "in_text!: bool"
               FROM encyclopedia_terms t JOIN encyclopedias e ON e.id = t.encyclopedia_id
               WHERE (?2 IS NULL OR e.id = ?2) AND (e.active OR ?3) AND (t.title LIKE ?1 ESCAPE '\' OR t.body LIKE ?1 ESCAPE '\') ORDER BY t.title COLLATE NOCASE LIMIT 500"#, like, id, admin
        ).fetch_all(&ctx.app.db).await?;
        for r in found {
            if r.in_title { titles.push((r.id, r.title.clone())) }
            if r.in_text { texts.push((r.id, r.title)) }
        }
    }
    ctx.page(&t("Encyclopedia"), Search { e, encoded: web::path_part(&query), query, titles, texts }).await
}
