//! Top 10: the most read, voted and commented things of the site.
use crate::{ctx::Ctx, error::Result, i18n::{filters, t}, search::open, text, web::{self, path_part}};
use askama::Template;
use axum::{Router, routing::get};

const MODULE: &str = "Top";

pub fn router() -> Router {
    Router::new().route("/top", get(async |ctx: Ctx| { web::enter(&ctx, MODULE).await?; ctx.html(&t("Top 10"), &home(&ctx).await?).await }))
}

struct Row { url: String, name: String, note: String, value: String }
struct List { title: String, unit: &'static str, rows: Vec<Row> }
#[derive(Template)]
#[template(path = "top/page.html")]
struct Page<'a> { site: &'a str, lists: Vec<List> }

/// Every query below gives an address, a name and a number.
macro_rules! rows {
    ($ctx:ident, $sql:literal) => {{
        let max = $ctx.settings.top;
        sqlx::query!($sql, max).fetch_all(&$ctx.app.db).await?.into_iter()
            .map(|r| Row { url: r.url, name: r.name, note: String::new(), value: r.n.to_string() }).collect::<Vec<_>>()
    }};
}

pub async fn home(ctx: &Ctx) -> Result<String> {
    let max = ctx.settings.top;
    let mut lists = vec![];
    let mut add = |title: &str, unit, rows: Vec<Row>| if !rows.is_empty() { lists.push(List { title: format!("{max} {}", t(title)), unit, rows }) };
    let news = open(ctx, "News").await?;
    if news {
        add("most read stories", "reads", rows!(ctx, r#"SELECT '/news/' || id AS "url!: String", title AS "name!", reads AS "n!: i64" FROM stories WHERE live AND reads > 0 ORDER BY reads DESC, id DESC LIMIT ?"#));
        add("most voted stories", "votes", rows!(ctx, r#"SELECT '/news/' || s.id AS "url!: String", title AS "name!", COUNT(*) AS "n!: i64" FROM stories s JOIN story_votes v ON v.story_id = s.id WHERE live GROUP BY s.id ORDER BY 3 DESC, s.id DESC LIMIT ?"#));
        let best = sqlx::query!(
            r#"SELECT s.id AS "id!", title, AVG(score) AS "score!: f64" FROM stories s JOIN story_votes v ON v.story_id = s.id WHERE live GROUP BY s.id ORDER BY 3 DESC, COUNT(*) DESC, s.id DESC LIMIT ?"#, max
        ).fetch_all(&ctx.app.db).await?;
        add("best rated stories (based on 5 maximun points)", "points", best.into_iter().map(|s| Row { url: format!("/news/{}", s.id), name: s.title, note: String::new(), value: text::average(Some(s.score)) }).collect());
        if ctx.settings.article_comm {
            add("most commented stories", "comments", rows!(ctx, r#"SELECT '/news/' || s.id AS "url!: String", title AS "name!", COUNT(*) AS "n!: i64" FROM stories s JOIN comments c ON c.story_id = s.id WHERE live AND approved GROUP BY s.id ORDER BY 3 DESC, s.id DESC LIMIT ?"#));
        }
        add("most active categories", "Hits", rows!(ctx, r#"SELECT '/news/category/' || c.id AS "url!: String", c.title AS "name!", SUM(reads) AS "n!: i64" FROM categories c JOIN stories s ON s.category_id = c.id WHERE live GROUP BY c.id HAVING SUM(reads) > 0 ORDER BY 3 DESC, c.id LIMIT ?"#));
        // What administrators wrote themselves counts below, as published.
        let mut sent = rows!(ctx, r#"SELECT u.username AS "url!: String", u.username AS "name!", COUNT(*) AS "n!: i64" FROM users u JOIN stories s ON s.author_id = u.id WHERE live AND author_id IS NOT admin_id GROUP BY u.id ORDER BY 3 DESC, u.id LIMIT ?"#);
        for r in &mut sent { r.url = format!("/your-account/user/{}", path_part(&r.name)) }
        add("most active news submitters", "news sent", sent);
    }
    if open(ctx, "Surveys").await? {
        add("most voted polls", "votes", rows!(ctx, r#"SELECT '/surveys/' || p.id || '/results' AS "url!: String", title AS "name!", COUNT(*) AS "n!: i64" FROM polls p JOIN poll_votes v ON v.poll_id = p.id GROUP BY p.id ORDER BY 3 DESC, p.id DESC LIMIT ?"#));
    }
    if news {
        let mut authors = rows!(ctx, r#"SELECT admin AS "url!: String", admin AS "name!", COUNT(*) AS "n!: i64" FROM stories WHERE live AND admin <> '' GROUP BY admin ORDER BY 3 DESC, admin LIMIT ?"#);
        for r in &mut authors { r.url = format!("/search?query=&author={}", path_part(&r.name)) }
        add("most active authors", "news published", authors);
    }
    if open(ctx, "Reviews").await? {
        add("most read reviews", "reads", rows!(ctx, r#"SELECT '/reviews/' || id AS "url!: String", title AS "name!", hits AS "n!: i64" FROM reviews WHERE approved AND hits > 0 ORDER BY hits DESC, id DESC LIMIT ?"#));
    }
    if open(ctx, "Downloads").await? {
        let files = sqlx::query!(
            "SELECT i.id, i.title, c.title AS category, hits FROM catalog_items i JOIN catalog_categories c ON c.id = category_id WHERE i.kind = 'downloads' AND approved AND hits > 0 ORDER BY hits DESC, i.id DESC LIMIT ?", max
        ).fetch_all(&ctx.app.db).await?;
        add("most downloaded files", "downloads", files.into_iter().map(|f| Row {
            url: format!("/downloads/{}", f.id), name: f.title, note: format!(" ({} {})", t("Category:"), f.category), value: f.hits.to_string(),
        }).collect());
    }
    if open(ctx, "Content").await? {
        add("most read pages", "reads", rows!(ctx, r#"SELECT '/content/' || id AS "url!: String", title AS "name!", reads AS "n!: i64" FROM pages WHERE active AND reads > 0 ORDER BY reads DESC, id DESC LIMIT ?"#));
    }
    Ok(Page { site: &ctx.settings.site_name, lists }.render()?)
}
