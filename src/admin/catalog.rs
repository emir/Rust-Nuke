//! Downloads and Web Links: categories, items, what members sent in, votes and editorials.
use super::{go, need};
use crate::{
    catalog::{Category, Item, Kind, Tree, item::{Text, editorial_of, recount}, items, submit::Input}, ctx::{AdminCtx, Ctx, Fields}, db::{self, now}, error::Result,
    i18n::{filters, t}, members::{clean_html, cut}, text, web,
};
use askama::Template;
use axum::{Router, extract::{Path, Query}, routing::{get, post}};

pub fn router() -> Router { Router::new().nest("/downloads", routes(Kind::Downloads)).nest("/web-links", routes(Kind::Links)) }

fn routes(k: Kind) -> Router {
    type Id = Path<i64>;
    type Two = Path<(i64, i64)>;
    type Q = Query<Vec<(String, String)>>;
    Router::new()
        .route("/", get(async move |a: AdminCtx| main(a.0, k).await))
        .route("/add", post(async move |a: AdminCtx, f: Fields| add(a.0, k, f).await))
        .route("/find", get(async move |a: AdminCtx, q: Q| { need(&a.0, k.module()).await?; go(&format!("{}/{}", k.admin(), Fields::from(q.0).int("lid"))) }))
        .route("/clean", post(async move |a: AdminCtx| clean(a.0, k).await))
        .route("/transfer", post(async move |a: AdminCtx, f: Fields| transfer(a.0, k, f).await))
        .route("/category", get(async move |a: AdminCtx, q: Q| { need(&a.0, k.module()).await?; go(&format!("{}/category/{}", k.admin(), Fields::from(q.0).int("cat"))) })
            .post(async move |a: AdminCtx, f: Fields| add_category(a.0, k, f).await))
        .route("/category/{id}", get(async move |a: AdminCtx, id: Id| edit_category(a.0, k, id.0).await)
            .post(async move |a: AdminCtx, id: Id, f: Fields| save_category(a.0, k, id.0, f).await))
        .route("/category/{id}/delete", get(async move |a: AdminCtx, id: Id| ask_delete_category(a.0, k, id.0).await)
            .post(async move |a: AdminCtx, id: Id| delete_category(a.0, k, id.0).await))
        .route("/broken", get(async move |a: AdminCtx| broken(a.0, k).await))
        .route("/requests", get(async move |a: AdminCtx| requests(a.0, k).await))
        .route("/requests/{id}/accept", post(async move |a: AdminCtx, id: Id| decide(a.0, k, id.0, true).await))
        .route("/requests/{id}/ignore", post(async move |a: AdminCtx, id: Id| decide(a.0, k, id.0, false).await))
        .route("/check", get(async move |a: AdminCtx| check(a.0, k).await))
        .route("/validate", get(async move |a: AdminCtx, q: Q| validate(a.0, k, Fields::from(q.0).int("cat")).await))
        .route("/{id}", get(async move |a: AdminCtx, id: Id| edit(a.0, k, id.0).await).post(async move |a: AdminCtx, id: Id, f: Fields| save(a.0, k, id.0, f).await))
        .route("/{id}/delete", post(async move |a: AdminCtx, id: Id, f: Fields| delete(a.0, k, id.0, f).await))
        .route("/{id}/ignore", post(async move |a: AdminCtx, id: Id| ignore(a.0, k, id.0).await))
        .route("/{id}/editorial", post(async move |a: AdminCtx, id: Id, f: Fields| editorial(a.0, k, id.0, f).await))
        .route("/{id}/editorial/delete", post(async move |a: AdminCtx, id: Id| delete_editorial(a.0, k, id.0).await))
        .route("/{id}/votes/{vote}/delete", post(async move |a: AdminCtx, ids: Two| delete_vote(a.0, k, ids.0, false).await))
        .route("/{id}/comments/{vote}/delete", post(async move |a: AdminCtx, ids: Two| delete_vote(a.0, k, ids.0, true).await))
}

/// A text with a link back to the panel.
#[derive(Template)]
#[template(path = "admin/catalog/says.html")]
struct Says { k: Kind, bold: bool, text: String }
async fn title(ctx: &Ctx, k: Kind, page: impl Template) -> Result { ctx.page(&k.say("Web Downloads Administration", "Web Links Administration"), page).await }
async fn says(ctx: &Ctx, k: Kind, bold: bool, text: String) -> Result { title(ctx, k, Says { k, bold, text }).await }

// ---- the panel

#[derive(Template)]
#[template(path = "admin/catalog/main.html")]
struct Main { k: Kind, count: i64, waiting: Vec<Item>, broken: i64, requests: i64, categories: Vec<(i64, String)> }

async fn main(ctx: Ctx, k: Kind) -> Result {
    need(&ctx, k.module()).await?;
    let (db, kind) = (&ctx.app.db, k.key());
    let waiting = items!("WHERE NOT i.approved AND i.kind = ? ORDER BY i.id", kind).fetch_all(db).await?;
    let n = sqlx::query!(
        r#"SELECT (SELECT COUNT(*) FROM catalog_items WHERE approved AND kind = ?1) AS "count!: i64",
                  (SELECT COUNT(DISTINCT item_id) FROM catalog_reports r JOIN catalog_items i ON i.id = r.item_id WHERE kind = ?1) AS "broken!: i64",
                  (SELECT COUNT(*) FROM catalog_changes c JOIN catalog_items i ON i.id = c.item_id WHERE kind = ?1) AS "requests!: i64""#, kind
    ).fetch_one(db).await?;
    let categories = Tree::load(&ctx, k).await?.options();
    title(&ctx, k, Main { k, count: n.count, waiting, broken: n.broken, requests: n.requests, categories }).await
}

/// Counts all votes again.
async fn clean(ctx: Ctx, k: Kind) -> Result {
    need(&ctx, k.module()).await?;
    let kind = k.key();
    let mut tx = db::write(&ctx.app.db).await?;
    for id in sqlx::query_scalar!("SELECT id FROM catalog_items WHERE kind = ?", kind).fetch_all(&mut *tx).await? { recount(&mut tx, id).await? }
    tx.commit().await?;
    go(k.admin())
}

// ---- categories

async fn category(ctx: &Ctx, k: Kind, id: i64) -> Result<(Tree, usize)> {
    need(ctx, k.module()).await?;
    let tree = Tree::load(ctx, k).await?;
    match tree.all().iter().position(|c| c.id == id) { Some(n) => Ok((tree, n)), None => Err(web::not_found(ctx).await?.into()) }
}
fn exists(sub: bool, name: &str) -> String {
    t(if sub { "ERROR: The Sub-Category {name} already exist!" } else { "ERROR: The Category {name} already exist!" }).replace("{name}", name)
}

async fn add_category(ctx: Ctx, k: Kind, form: Fields) -> Result {
    need(&ctx, k.module()).await?;
    let (name, description, kind) = (cut(form.get("title"), 100), cut(form.get("cdescription"), 2000), k.key());
    let parent = form.has("parent").then(|| form.int("parent"));
    if name.is_empty() { return says(&ctx, k, true, t("You must complete all compulsory fields")).await }
    if let Some(id) = parent { category(&ctx, k, id).await?; }
    let new = sqlx::query!("INSERT INTO catalog_categories (kind, parent_id, title, description) VALUES (?, ?, ?, ?) ON CONFLICT DO NOTHING", kind, parent, name, description)
        .execute(&ctx.app.db).await?.rows_affected() > 0;
    if new { go(k.admin()) } else { says(&ctx, k, true, exists(parent.is_some(), &name)).await }
}

#[derive(Template)]
#[template(path = "admin/catalog/category.html")]
struct EditCategory<'a> { k: Kind, c: &'a Category, place: Option<String> }
async fn edit_category(ctx: Ctx, k: Kind, id: i64) -> Result {
    let (tree, n) = category(&ctx, k, id).await?;
    let c = &tree.all()[n];
    title(&ctx, k, EditCategory { k, c, place: c.parent_id.map(|p| tree.name(p)) }).await
}
async fn save_category(ctx: Ctx, k: Kind, id: i64, form: Fields) -> Result {
    let (tree, n) = category(&ctx, k, id).await?;
    let (name, description) = (cut(form.get("title"), 100), cut(form.get("cdescription"), 2000));
    if name.is_empty() { return says(&ctx, k, true, t("You must complete all compulsory fields")).await }
    let new = sqlx::query!("UPDATE OR IGNORE catalog_categories SET title = ?, description = ? WHERE id = ?", name, description, id).execute(&ctx.app.db).await?.rows_affected() > 0;
    if new { go(k.admin()) } else { says(&ctx, k, true, exists(tree.all()[n].parent_id.is_some(), &name)).await }
}

#[derive(Template)]
#[template(path = "admin/catalog/category_delete.html")]
struct DeleteCategory { k: Kind, id: i64, below: usize, items: i64 }
async fn ask_delete_category(ctx: Ctx, k: Kind, id: i64) -> Result {
    let (tree, _) = category(&ctx, k, id).await?;
    let all = tree.below(id);
    let items = all.iter().filter_map(|c| tree.find(*c)).map(|c| c.items).sum();
    title(&ctx, k, DeleteCategory { k, id, below: all.len() - 1, items }).await
}
/// Everything in it goes as well.
async fn delete_category(ctx: Ctx, k: Kind, id: i64) -> Result {
    category(&ctx, k, id).await?;
    sqlx::query!("DELETE FROM catalog_categories WHERE id = ?", id).execute(&ctx.app.db).await?;
    go(k.admin())
}

async fn transfer(ctx: Ctx, k: Kind, form: Fields) -> Result {
    let (from, to) = (form.int("from"), form.int("to"));
    category(&ctx, k, from).await?;
    category(&ctx, k, to).await?;
    sqlx::query!("UPDATE catalog_items SET category_id = ? WHERE category_id = ?", to, from).execute(&ctx.app.db).await?;
    go(k.admin())
}

// ---- items

/// One item, published or waiting.
async fn find(ctx: &Ctx, k: Kind, id: i64) -> Result<Item> {
    need(ctx, k.module()).await?;
    let kind = k.key();
    match items!("WHERE i.kind = ? AND i.id = ?", kind, id).fetch_optional(&ctx.app.db).await? { Some(i) => Ok(i), None => Err(web::not_found(ctx).await?.into()) }
}

async fn add(ctx: Ctx, k: Kind, form: Fields) -> Result {
    need(&ctx, k.module()).await?;
    let (i, hits, kind, now) = (Input::read(&ctx, k, &form), form.int("hits").max(0), k.key(), now());
    let user = ctx.user.as_ref();
    let (user_id, name) = (user.map(|u| u.id), user.map_or("", |u| u.username.as_str()));
    let mut tx = db::write(&ctx.app.db).await?;
    if let Some(problem) = i.problem(&mut tx, k, 0).await? { drop(tx); return says(&ctx, k, true, problem).await }
    sqlx::query!(
        "INSERT INTO catalog_items (kind, category_id, title, url, description, author, email, file_size, version, homepage, submitter_id, submitter, hits, approved, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?)",
        kind, i.category_id, i.title, i.url, i.description, i.author, i.email, i.file_size, i.version, i.homepage, user_id, name, hits, now
    ).execute(&mut *tx).await?;
    tx.commit().await?;
    says(&ctx, k, false, k.say("New Download added to the Database", "New Link added to the Database")).await
}

struct Vote { id: i64, voter: String, name: String, known: bool, ip: String, rating: i64, comment: String, created_at: i64, average: f64, ratings: i64 }
impl Vote {
    fn when(&self) -> String { text::short_date(self.created_at, "%d-%b-%y") }
    fn average(&self) -> String { format!("{:.1}", self.average) }
    fn html(&self) -> String { clean_html(&self.comment) }
}
#[derive(Template)]
#[template(path = "admin/catalog/edit.html")]
struct Edit { k: Kind, i: Item, categories: Vec<(i64, String)>, text: Option<Text>, votes: Vec<Vote>, site: String }
impl Edit {
    fn of(&self, voter: &str) -> Vec<&Vote> { self.votes.iter().filter(|v| v.voter == voter).collect() }
    fn comments(&self) -> Vec<&Vote> { self.votes.iter().filter(|v| !v.comment.is_empty()).collect() }
}

async fn edit(ctx: Ctx, k: Kind, id: i64) -> Result {
    let (i, kind) = (find(&ctx, k, id).await?, k.key());
    let votes = sqlx::query_as!(Vote,
        r#"SELECT v.id, voter, COALESCE(u.username, v.name) AS "name!: String", u.id IS NOT NULL AS "known!: bool", ip, rating, comment, v.created_at,
             COALESCE((SELECT AVG(o.rating) FROM catalog_votes o JOIN catalog_items i ON i.id = o.item_id WHERE o.user_id = v.user_id AND i.kind = ?1), rating * 1.0) AS "average!: f64",
             MAX(1, (SELECT COUNT(*) FROM catalog_votes o JOIN catalog_items i ON i.id = o.item_id WHERE o.user_id = v.user_id AND i.kind = ?1)) AS "ratings!: i64"
           FROM catalog_votes v LEFT JOIN users u ON u.id = v.user_id WHERE item_id = ?2 ORDER BY v.created_at DESC, v.id DESC"#, kind, id
    ).fetch_all(&ctx.app.db).await?;
    let categories = Tree::load(&ctx, k).await?.options();
    let text = editorial_of(&ctx, id).await?;
    let site = ctx.settings.site_name.clone();
    title(&ctx, k, Edit { k, i, categories, text, votes, site }).await
}

/// Saves an item. One that was waiting is published by this.
async fn save(ctx: Ctx, k: Kind, id: i64, form: Fields) -> Result {
    let old = find(&ctx, k, id).await?;
    let i = Input::read(&ctx, k, &form);
    let hits = if form.has("hits") { form.int("hits").max(0) } else { old.hits };
    let now = now();
    let mut tx = db::write(&ctx.app.db).await?;
    if let Some(problem) = i.problem(&mut tx, k, id).await? { drop(tx); return says(&ctx, k, true, problem).await }
    sqlx::query!(
        "UPDATE catalog_items SET category_id = ?, title = ?, url = ?, description = ?, author = ?, email = ?, file_size = ?, version = ?, homepage = ?, hits = ? WHERE id = ?",
        i.category_id, i.title, i.url, i.description, i.author, i.email, i.file_size, i.version, i.homepage, hits, id
    ).execute(&mut *tx).await?;
    let published = sqlx::query!("UPDATE catalog_items SET approved = 1, created_at = ? WHERE id = ? AND NOT approved", now, id).execute(&mut *tx).await?.rows_affected() > 0;
    tx.commit().await?;
    if !published { return go(k.admin()) }
    if k == Kind::Links && crate::members::valid_email(&i.email) {
        let site = &ctx.settings;
        let name = if i.author.is_empty() { &old.submitter } else { &i.author };
        let body = format!(
            "{} {name}:\n\n{}\n\n{} {}\n{} {}\n{} {}\n\n{}\n{}/web-links\n\n{}\n\n{} {}",
            t("Hello"), t("We approved your link submission for our search engine."), t("Page Title:"), i.title, t("Page URL:"), i.url, t("Description:"), i.description,
            t("You can browse us search engine at:"), site.site_url.trim_end_matches('/'), t("Thanks for your submission!"), site.site_name, t("Team.")
        );
        ctx.app.mail(&i.email, t("Your link at {site}").replace("{site}", &site.site_name), body);
    }
    says(&ctx, k, false, k.say("New Download added to the Database", "New Link added to the Database")).await
}

async fn delete(ctx: Ctx, k: Kind, id: i64, form: Fields) -> Result {
    find(&ctx, k, id).await?;
    sqlx::query!("DELETE FROM catalog_items WHERE id = ?", id).execute(&ctx.app.db).await?;
    if form.get("back") == "broken" { go(&format!("{}/broken", k.admin())) } else { go(k.admin()) }
}

// ---- editorials and votes

async fn editorial(ctx: Ctx, k: Kind, id: i64, form: Fields) -> Result {
    find(&ctx, k, id).await?;
    let (heading, body, now) = (cut(form.get("editorialtitle"), 100), form.get("editorialtext"), now());
    if heading.is_empty() || body.is_empty() { return says(&ctx, k, true, t("You must complete all compulsory fields")).await }
    let admin = ctx.user.as_ref().map_or("", |u| u.username.as_str());
    let old = editorial_of(&ctx, id).await?.is_some();
    // The author and the date stay when it is changed.
    sqlx::query!(
        "INSERT INTO catalog_editorials (item_id, admin, title, body, created_at) VALUES (?, ?, ?, ?, ?) ON CONFLICT (item_id) DO UPDATE SET title = excluded.title, body = excluded.body",
        id, admin, heading, body, now
    ).execute(&ctx.app.db).await?;
    says(&ctx, k, false, t(if old { "Editorial Modified" } else { "Editorial added to the Database" })).await
}
async fn delete_editorial(ctx: Ctx, k: Kind, id: i64) -> Result {
    find(&ctx, k, id).await?;
    sqlx::query!("DELETE FROM catalog_editorials WHERE item_id = ?", id).execute(&ctx.app.db).await?;
    says(&ctx, k, false, t("Editorial removed from the Database")).await
}
async fn delete_vote(ctx: Ctx, k: Kind, (id, vote): (i64, i64), only_comment: bool) -> Result {
    find(&ctx, k, id).await?;
    let mut tx = db::write(&ctx.app.db).await?;
    if only_comment {
        sqlx::query!("UPDATE catalog_votes SET comment = '' WHERE id = ? AND item_id = ?", vote, id).execute(&mut *tx).await?;
    } else {
        sqlx::query!("DELETE FROM catalog_votes WHERE id = ? AND item_id = ?", vote, id).execute(&mut *tx).await?;
    }
    recount(&mut tx, id).await?;
    tx.commit().await?;
    go(&format!("{}/{id}", k.admin()))
}

// ---- broken links and requests

struct Person { name: String, email: String }
struct Report { id: i64, title: String, url: String, by: Person, owner: Person }
#[derive(Template)]
#[template(path = "admin/catalog/broken.html")]
struct Broken { k: Kind, list: Vec<Report> }
impl Broken { fn title(&self) -> String { format!("{} ({})", self.k.say("User Reported Broken Downloads", "User Reported Broken Links"), self.list.len()) } }

async fn broken(ctx: Ctx, k: Kind) -> Result {
    need(&ctx, k.module()).await?;
    let kind = k.key();
    let list = sqlx::query!(
        r#"SELECT i.id, i.title, i.url, u.username, u.email, COALESCE(o.username, i.submitter) AS "owner!: String", COALESCE(o.email, '') AS "owner_email!: String"
           FROM catalog_reports r JOIN catalog_items i ON i.id = r.item_id JOIN users u ON u.id = r.user_id LEFT JOIN users o ON o.id = i.submitter_id
           WHERE i.kind = ? ORDER BY i.id, u.id"#, kind
    ).fetch_all(&ctx.app.db).await?.into_iter().map(|r| Report {
        id: r.id, title: r.title, url: r.url, by: Person { name: r.username, email: r.email }, owner: Person { name: r.owner, email: r.owner_email },
    }).collect();
    title(&ctx, k, Broken { k, list }).await
}
async fn ignore(ctx: Ctx, k: Kind, id: i64) -> Result {
    find(&ctx, k, id).await?;
    sqlx::query!("DELETE FROM catalog_reports WHERE item_id = ?", id).execute(&ctx.app.db).await?;
    go(&format!("{}/broken", k.admin()))
}

struct Version { title: String, url: String, category: String, sub: String, author: String, email: String, file_size: i64, version: String, homepage: String, html: String }
struct Change { id: i64, versions: [(&'static str, Version); 2], by: Person, owner: Person }
#[derive(Template)]
#[template(path = "admin/catalog/requests.html")]
struct Requests { k: Kind, list: Vec<Change> }
impl Requests { fn title(&self) -> String { format!("{} ({})", self.k.say("User Download Modification Requests", "User Link Modification Requests"), self.list.len()) } }

async fn requests(ctx: Ctx, k: Kind) -> Result {
    need(&ctx, k.module()).await?;
    let (db, kind) = (&ctx.app.db, k.key());
    let tree = Tree::load(&ctx, k).await?;
    // Main category and what is below it.
    let place = |id| {
        let name = tree.name(id);
        match name.split_once('/') { Some((main, sub)) => (main.to_owned(), sub.to_owned()), None => (name, "-----".into()) }
    };
    let mut list = vec![];
    for c in sqlx::query!("SELECT c.*, u.username, u.email AS user_email FROM catalog_changes c JOIN catalog_items i ON i.id = c.item_id JOIN users u ON u.id = c.user_id WHERE i.kind = ? ORDER BY c.id", kind)
        .fetch_all(db).await? {
        let old = find(&ctx, k, c.item_id).await?;
        let ((old_main, old_sub), (new_main, new_sub)) = (place(old.category_id), place(c.category_id));
        let html = old.html();
        list.push(Change {
            id: c.id,
            versions: [
                ("Original", Version { title: old.title, url: old.url, category: old_main, sub: old_sub, author: old.author, email: old.email, file_size: old.file_size, version: old.version, homepage: old.homepage, html }),
                ("Proposed", Version { title: c.title, url: c.url, category: new_main, sub: new_sub, author: c.author, email: c.email, file_size: c.file_size, version: c.version, homepage: c.homepage, html: clean_html(&c.description) }),
            ],
            by: Person { name: c.username, email: c.user_email }, owner: Person { name: old.submitter, email: old.submitter_email },
        });
    }
    title(&ctx, k, Requests { k, list }).await
}
async fn decide(ctx: Ctx, k: Kind, id: i64, accept: bool) -> Result {
    need(&ctx, k.module()).await?;
    let kind = k.key();
    let mut tx = db::write(&ctx.app.db).await?;
    if accept {
        sqlx::query!(
            "UPDATE catalog_items SET category_id = c.category_id, title = c.title, url = c.url, description = c.description, author = c.author, email = c.email,
               file_size = c.file_size, version = c.version, homepage = c.homepage
             FROM catalog_changes c WHERE c.item_id = catalog_items.id AND c.id = ? AND catalog_items.kind = ?", id, kind
        ).execute(&mut *tx).await?;
    }
    sqlx::query!("DELETE FROM catalog_changes WHERE id = ? AND item_id IN (SELECT id FROM catalog_items WHERE kind = ?)", id, kind).execute(&mut *tx).await?;
    tx.commit().await?;
    go(&format!("{}/requests", k.admin()))
}

// ---- do the addresses still answer?

#[derive(Template)]
#[template(path = "admin/catalog/check.html")]
struct Check { k: Kind, categories: Vec<(i64, String)> }
async fn check(ctx: Ctx, k: Kind) -> Result {
    need(&ctx, k.module()).await?;
    let categories = Tree::load(&ctx, k).await?.children(None).iter().map(|c| (c.id, c.title.clone())).collect();
    title(&ctx, k, Check { k, categories }).await
}

#[derive(Template)]
#[template(path = "admin/catalog/validate.html")]
struct Validate { k: Kind, category: Option<String>, list: Vec<(Item, bool)> }

async fn validate(ctx: Ctx, k: Kind, category: i64) -> Result {
    need(&ctx, k.module()).await?;
    let kind = k.key();
    let tree = Tree::load(&ctx, k).await?;
    let below = tree.below(category);
    let mut items = items!("WHERE i.approved AND i.kind = ? ORDER BY i.title COLLATE NOCASE", kind).fetch_all(&ctx.app.db).await?;
    if category != 0 { items.retain(|i| below.contains(&i.category_id)) }
    // Members choose the addresses, so only public hosts are asked, 20 at a time.
    let mut good = std::collections::HashSet::new();
    for some in items.chunks(20) {
        let mut asked = tokio::task::JoinSet::new();
        for i in some {
            let (id, request) = (i.id, ctx.app.public_http.get(&i.url).timeout(std::time::Duration::from_secs(8)));
            asked.spawn(async move { request.send().await.is_ok_and(|r| !r.status().is_server_error() && !matches!(r.status().as_u16(), 404 | 410)).then_some(id) });
        }
        while let Some(answer) = asked.join_next().await { good.extend(answer.ok().flatten()) }
    }
    let list = items.into_iter().map(|i| { let ok = good.contains(&i.id); (i, ok) }).collect();
    title(&ctx, k, Validate { k, category: tree.find(category).map(|c| c.title.clone()), list }).await
}
