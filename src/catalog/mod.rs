//! Downloads and Web Links: one catalog of categories and links, shown as two modules.
pub mod item;
pub mod lists;
pub mod submit;

use crate::{ctx::{Ctx, Fields}, db::now, error::Result, i18n::{filters, t}, members::{Activity, clean_html}, text, web};
use askama::Template;
use axum::{Router, extract::{Path, Query}, routing::{get, post}};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind { Downloads, Links }
use Kind::{Downloads, Links};

impl Kind {
    /// Its name in the database.
    pub fn key(self) -> &'static str { match self { Downloads => "downloads", Links => "links" } }
    pub fn module(self) -> &'static str { match self { Downloads => "Downloads", Links => "Web_Links" } }
    pub fn path(self) -> &'static str { match self { Downloads => "/downloads", Links => "/web-links" } }
    pub fn admin(self) -> &'static str { match self { Downloads => "/admin/downloads", Links => "/admin/web-links" } }
    pub fn files(self) -> bool { self == Downloads }
    /// The text for this kind, translated.
    pub fn say(self, download: &str, link: &str) -> String { t(if self.files() { download } else { link }) }
    pub fn title(self) -> String { self.say("Downloads", "Web Links") }
    /// The picture for something new and its description.
    fn mark(self, time: i64, texts: [&str; 3]) -> Option<(String, String)> {
        let (n, color, text) = match days_ago(time) { ..=0 => (1, "red", texts[0]), 1..=3 => (3, "green", texts[1]), 4..=7 => (7, "blue", texts[2]), _ => return None };
        Some((if self.files() { format!("Downloads/images/new_{n}") } else { format!("Web_Links/images/new{color}") }, t(text)))
    }
    fn new_item(self, i: &Item) -> Option<(String, String)> { self.mark(i.created_at, ["New Today", "New last 3 days", "New This Week"]) }
    fn new_category(self, c: &Category) -> Option<(String, String)> {
        let (image, text) = self.mark(c.latest, ["Added Today", "Added in the last 3 days", "Added this week"])?;
        Some((image, format!("{} {text}", self.say("New Downloads in this Category", "New Links in this Category"))))
    }
    fn activities(self) -> [Activity; 3] {
        match self {
            Downloads => [Activity::Download, Activity::DownloadVote, Activity::DownloadComment],
            Links => [Activity::LinkVisit, Activity::LinkVote, Activity::LinkComment],
        }
    }
}

pub fn router() -> Router {
    fn routes(k: Kind) -> Router {
        type Q = Query<Vec<(String, String)>>;
        let r = Router::new()
            .route("/", get(async move |c: Ctx| lists::index(c, k).await))
            .route("/category/{id}", get(async move |c: Ctx, id: Path<i64>, q: Q| lists::category(c, k, id.0, q.0.into()).await))
            .route("/new", get(async move |c: Ctx, q: Q| lists::new(c, k, q.0.into()).await))
            .route("/new/{date}", get(async move |c: Ctx, date: Path<String>| lists::new_on(c, k, date.0).await))
            .route("/popular", get(async move |c: Ctx, q: Q| lists::popular(c, k, q.0.into()).await))
            .route("/top-rated", get(async move |c: Ctx, q: Q| lists::top_rated(c, k, q.0.into()).await))
            .route("/search", get(async move |c: Ctx, q: Q| lists::search(c, k, q.0.into()).await))
            .route("/add", get(async move |c: Ctx| submit::form(c, k).await).post(async move |c: Ctx, f: Fields| submit::send(c, k, f).await))
            .route("/{id}", get(async move |c: Ctx, id: Path<i64>| item::details(c, k, id.0).await))
            .route("/{id}/visit", get(async move |c: Ctx, id: Path<i64>| item::visit(c, k, id.0).await))
            .route("/{id}/comments", get(async move |c: Ctx, id: Path<i64>| item::comments(c, k, id.0).await))
            .route("/{id}/editorial", get(async move |c: Ctx, id: Path<i64>| item::editorial(c, k, id.0).await))
            .route("/{id}/rate", get(async move |c: Ctx, id: Path<i64>| item::rate(c, k, id.0).await)
                .post(async move |c: Ctx, id: Path<i64>, f: Fields| item::vote(c, k, id.0, f, false).await))
            .route("/{id}/rate/outside", post(async move |c: Ctx, id: Path<i64>, f: Fields| item::vote(c, k, id.0, f, true).await))
            .route("/{id}/outside", get(async move |c: Ctx, id: Path<i64>| item::outside(c, k, id.0).await))
            .route("/{id}/broken", get(async move |c: Ctx, id: Path<i64>| submit::broken(c, k, id.0).await)
                .post(async move |c: Ctx, id: Path<i64>| submit::report(c, k, id.0).await))
            .route("/{id}/modify", get(async move |c: Ctx, id: Path<i64>| submit::modify(c, k, id.0).await)
                .post(async move |c: Ctx, id: Path<i64>, f: Fields| submit::request(c, k, id.0, f).await));
        if k == Links { r.route("/random", get(item::random)) } else { r }
    }
    // `nest` alone would leave out the address without a slash at the end.
    Router::new().nest("/downloads", routes(Downloads)).nest("/web-links", routes(Links))
}

/// The one address other sites may send a form to: their visitors' votes.
pub fn is_outside_vote(path: &str) -> bool {
    [Downloads, Links].iter().any(|k| path.strip_prefix(k.path()).and_then(|p| p.strip_prefix('/')).and_then(|p| p.strip_suffix("/rate/outside"))
        .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())))
}

// ---- categories

pub struct Category { pub id: i64, pub parent_id: Option<i64>, pub title: String, pub description: String, pub items: i64, pub latest: i64 }
impl Category {
    pub fn html(&self) -> String { clean_html(&self.description) }
}

/// All categories of one kind, by title. There are few of them, so they are read at once.
pub struct Tree(Vec<Category>);
impl Tree {
    pub async fn load(ctx: &Ctx, k: Kind) -> Result<Self> {
        let kind = k.key();
        Ok(Self(sqlx::query_as!(Category,
            r#"SELECT c.id AS "id!", c.parent_id, c.title AS "title!", c.description AS "description!", COUNT(i.id) AS "items!: i64", COALESCE(MAX(i.created_at), 0) AS "latest!: i64"
               FROM catalog_categories c LEFT JOIN catalog_items i ON i.category_id = c.id AND i.approved WHERE c.kind = ? GROUP BY c.id ORDER BY c.title COLLATE NOCASE"#, kind
        ).fetch_all(&ctx.app.db).await?))
    }
    pub fn all(&self) -> &[Category] { &self.0 }
    pub fn find(&self, id: i64) -> Option<&Category> { self.0.iter().find(|c| c.id == id) }
    pub fn children(&self, id: Option<i64>) -> Vec<&Category> { self.0.iter().filter(|c| c.parent_id == id).collect() }
    pub fn below_of(&self, c: &Category) -> Vec<&Category> { self.children(Some(c.id)) }
    /// From the main category down to this one.
    pub fn path(&self, id: i64) -> Vec<&Category> {
        let mut path: Vec<_> = std::iter::successors(self.find(id), |c| c.parent_id.and_then(|p| self.find(p))).collect();
        path.reverse();
        path
    }
    fn path_of(&self, c: &Category) -> Vec<&Category> { self.path(c.id) }
    /// "Themes/Classic"
    pub fn name(&self, id: i64) -> String { self.path(id).iter().map(|c| c.title.as_str()).collect::<Vec<_>>().join("/") }
    /// For select boxes: main categories first, then the ones below them.
    pub fn options(&self) -> Vec<(i64, String)> {
        let mut all: Vec<_> = self.0.iter().map(|c| (c.parent_id.is_some(), self.name(c.id), c.id)).collect();
        all.sort_by_cached_key(|(sub, name, _)| (*sub, name.to_lowercase()));
        all.into_iter().map(|(_, name, id)| (id, name)).collect()
    }
    /// This category and everything below it.
    pub fn below(&self, id: i64) -> Vec<i64> { self.0.iter().map(|c| c.id).filter(|c| self.path(*c).iter().any(|p| p.id == id)).collect() }
}

// ---- items

#[derive(Default)]
pub struct Item {
    pub id: i64,
    pub category_id: i64,
    pub title: String,
    pub url: String,
    pub description: String,
    pub author: String,
    pub email: String,
    pub file_size: i64,
    pub version: String,
    pub homepage: String,
    pub submitter_id: Option<i64>,
    pub submitter: String,
    pub submitter_email: String,
    pub hits: i64,
    pub rating: f64,
    pub votes: i64,
    pub comments: i64,
    pub editorial: bool,
    pub created_at: i64,
}

/// `items!("WHERE …", arguments)`: every query for items reads the same columns.
macro_rules! items {
    ($first:literal $(+ $more:literal)* $(, $arg:expr)*) => {
        sqlx::query_as!($crate::catalog::Item,
            r#"SELECT i.id, category_id, i.title, i.url, description, author, i.email, file_size, version, homepage, submitter_id,
                 COALESCE(u.username, i.submitter) AS "submitter!: String", COALESCE(u.email, '') AS "submitter_email!: String", hits, rating, votes, comments,
                 EXISTS (SELECT 1 FROM catalog_editorials e WHERE e.item_id = i.id) AS "editorial!: bool", i.created_at
               FROM catalog_items i LEFT JOIN users u ON u.id = i.submitter_id "# + $first $(+ $more)* $(, $arg)*)
    };
}
pub(crate) use items;

/// Days since then, counted by the calendar.
fn days_ago(time: i64) -> i64 { now().div_euclid(86400) - time.div_euclid(86400) }

pub const POPULAR: i64 = 5000;
impl Item {
    pub fn html(&self) -> String { clean_html(&self.description) }
    fn date(&self) -> String { text::short_date(self.created_at, "%d-%b-%Y") }
    fn score(&self) -> String { format!("{:.4}", self.rating) }
    fn overall(&self) -> String { format!("{:.2}", self.rating) }
    pub fn size(&self) -> String { file_size(self.file_size) }
    fn popular(&self) -> bool { self.hits >= POPULAR }
}
fn file_size(bytes: i64) -> String {
    const MB: i64 = 1024 * 1024;
    if bytes >= MB { format!("{:.2} MB", bytes as f64 / MB as f64) } else if bytes >= 1024 { format!("{:.2} Kb", bytes as f64 / 1024.0) } else { format!("{bytes} bytes") }
}

/// Opens the module and finds one of its published items.
async fn find(ctx: &Ctx, k: Kind, id: i64) -> Result<Item> {
    web::enter(ctx, k.module()).await?;
    let kind = k.key();
    match items!("WHERE i.approved AND i.kind = ? AND i.id = ?", kind, id).fetch_optional(&ctx.app.db).await? {
        Some(i) => Ok(i),
        None => Err(web::not_found(ctx).await?.into()),
    }
}

// ---- pages

#[derive(Template)]
#[template(path = "catalog/head.html")]
struct Head { k: Kind, main: bool }

/// Every page starts with the logo, the search field and the menu.
async fn page(ctx: &Ctx, k: Kind, title: &str, body: impl Template) -> Result {
    ctx.html(title, &(Head { k, main: false }.render()? + &body.render()?)).await
}

/// A text in the middle of the page.
#[derive(Template)]
#[template(path = "catalog/says.html")]
struct Says { bold: String, text: String, back: Option<String> }

/// The ten most visited: for the blocks.
pub async fn top_ten(ctx: &Ctx, k: Kind) -> Result<Vec<(String, String)>> {
    let kind = k.key();
    let rows = sqlx::query!("SELECT id, title FROM catalog_items WHERE approved AND kind = ? ORDER BY hits DESC, id LIMIT 10", kind).fetch_all(&ctx.app.db).await?;
    Ok(rows.into_iter().map(|r| (format!("{}/{}", k.path(), r.id), r.title)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_votes_come_from_outside() {
        for good in ["/downloads/17/rate/outside", "/web-links/3/rate/outside"] { assert!(is_outside_vote(good), "{good}") }
        for bad in ["/downloads/17/rate", "/downloads//rate/outside", "/downloads/1/x/rate/outside", "/downloads/add", "/admin/downloads/1/rate/outside", "/login"] {
            assert!(!is_outside_vote(bad), "{bad}");
        }
    }

    #[test]
    fn sizes() {
        assert_eq!([0, 900, 21504, 1_310_720].map(file_size), ["0 bytes", "900 bytes", "21.00 Kb", "1.25 MB"]);
    }
}
