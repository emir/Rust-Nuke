//! Members List: everybody with an account, sorted the way the visitor wants.
use super::{Board, Q, page, page_count, page_of, pages};
use crate::{ctx::Ctx, error::Result, i18n::{filters, t}, members::clean_url, text::short_date, web::{self, path_part}};
use askama::Template;
use axum::{Router, extract::Query, routing::get};
use std::collections::HashMap;

const MODULE: &str = "Members_List";
const SORTS: [(&str, &str); 7] = [
    ("joined", "Joined Date"), ("username", "Username"), ("location", "Location"), ("posts", "Total posts"), ("email", "Email"), ("website", "Website"), ("topten", "Top Ten Posters"),
];

pub fn router() -> Router {
    Router::new().route("/members", get(async |ctx: Ctx, Query(q): Q| {
        web::enter(&ctx, MODULE).await?;
        let html = list(&ctx, &q).await?;
        ctx.html(&t("Members List"), &html).await
    }))
}
pub async fn home(ctx: &Ctx) -> Result<String> { list(ctx, &HashMap::new()).await }

struct Row { number: i64, username: String, email: Option<String>, location: String, joined: String, posts: i64, url: String }
impl Row {
    fn cell(&self) -> &'static str { if self.number % 2 == 1 { "bg-[#EFEFEF] px-1 py-[3px] text-center" } else { "bg-[#DEE3E7] px-1 py-[3px] text-center" } }
}
#[derive(Template)]
#[template(path = "forums/memberlist.html")]
struct List<'a> { b: &'a Board, rows: Vec<Row>, sorts: &'static [(&'static str, &'static str)], mode: &'static str, down: bool, page_of: String, pages: String }

async fn list(ctx: &Ctx, q: &HashMap<String, String>) -> Result<String> {
    let b = Board::load(ctx.clone(), "index", None).await?;
    let get = |name: &str| q.get(name).map_or("", |v| v.as_str());
    let mode = SORTS.iter().find(|s| s.0 == get("mode")).map_or("joined", |s| s.0);
    let ten = mode == "topten";
    let down = ten || get("order") == "DESC";
    let (total, size) = if ten { (10, 10) } else {
        (sqlx::query_scalar!(r#"SELECT COUNT(*) AS "n!: i64" FROM users"#).fetch_one(b.db()).await?, ctx.settings.forum_topics.max(1))
    };
    let page = page(q, total, size);
    let skip = (page - 1) * size;
    // Hidden addresses are sorted as if there were none, so the order does not tell them.
    let rows = sqlx::query!(
        r#"SELECT username, email, show_email, location, created_at, url, posts AS "posts!: i64" FROM (
             SELECT *, CASE ?1 WHEN 'username' THEN lower(username) WHEN 'location' THEN lower(location) WHEN 'posts' THEN posts WHEN 'topten' THEN posts
                         WHEN 'email' THEN CASE WHEN show_email OR ?2 THEN lower(email) ELSE '' END WHEN 'website' THEN lower(url) ELSE id END AS sort_key
             FROM (SELECT u.*, (SELECT COUNT(*) FROM forum_posts p WHERE p.user_id = u.id) AS posts FROM users u))
           ORDER BY CASE WHEN ?3 THEN sort_key END DESC, CASE WHEN NOT ?3 THEN sort_key END, id LIMIT ?4 OFFSET ?5"#, mode, b.admin, down, size, skip
    ).fetch_all(b.db()).await?;
    let rows = rows.into_iter().zip(skip + 1..).map(|(u, number)| Row {
        number, joined: short_date(u.created_at, "%d %b %Y"), posts: u.posts, url: clean_url(&u.url).into(), location: b.censor(&u.location),
        email: (u.show_email || b.admin).then(|| if ctx.settings.forum_email { format!("/forums/email/{}", path_part(&u.username)) } else { format!("mailto:{}", u.email) }),
        username: u.username,
    }).collect();
    let url = format!("/members?mode={mode}&order={}&page=", if down { "DESC" } else { "ASC" });
    let pages = if page_count(total, size) > 1 { pages(total, size, page, &url) } else { String::new() };
    Ok(List { b: &b, rows, sorts: &SORTS, mode, down, page_of: page_of(total, size, page), pages }.render()?)
}
