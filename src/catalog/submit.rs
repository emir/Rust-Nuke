//! What members send in: new items, corrections and reports about broken links.
use super::{Item, Kind, Says, Tree, find, page};
use crate::{ctx::{Ctx, Fields}, db::{Tx, now}, error::Result, i18n::{filters, t}, members::{clean_url, cut}, text, web};
use askama::Template;

/// The fields of an item, as members and administrators fill them in.
pub struct Input {
    pub category_id: i64, pub title: String, pub url: String, pub description: String, pub author: String, pub email: String,
    pub file_size: i64, pub version: String, pub homepage: String,
}
impl Input {
    pub fn read(ctx: &Ctx, k: Kind, form: &Fields) -> Self {
        let get = |name, max| cut(&text::censor(&ctx.settings, form.get(name)), max);
        let file = |name, max| if k.files() { get(name, max) } else { String::new() };
        // "21.504" or "21,504" are common ways to write a size.
        let size: String = if k.files() { form.get("filesize").chars().filter(char::is_ascii_digit).take(12).collect() } else { String::new() };
        Self {
            category_id: form.int("cat"), title: get("title", 100), url: clean_url(form.get("url")).into(), description: get("description", 2000), author: get("auth_name", 60),
            email: cut(form.get("email"), 60), file_size: size.parse().unwrap_or(0), version: file("version", 10),
            homepage: if k.files() { clean_url(form.get("homepage")).into() } else { String::new() },
        }
    }
    /// What is missing, or `None` if everything is fine. `own`: the item being changed.
    pub async fn problem(&self, tx: &mut Tx, k: Kind, own: i64) -> Result<Option<String>> {
        if self.title.is_empty() { return Ok(Some(t("ERROR: You need to type a TITLE for your URL!"))) }
        if self.url.is_empty() { return Ok(Some(t("ERROR: You need to type a URL for your URL!"))) }
        if self.description.is_empty() { return Ok(Some(t("ERROR: You need to type a DESCRIPTION for your URL!"))) }
        let kind = k.key();
        if sqlx::query_scalar!(r#"SELECT EXISTS (SELECT 1 FROM catalog_items WHERE kind = ? AND url = ? AND id <> ?) AS "e!: bool""#, kind, self.url, own).fetch_one(&mut **tx).await? {
            return Ok(Some(t("ERROR: This URL is already listed in the Database!")));
        }
        if !sqlx::query_scalar!(r#"SELECT EXISTS (SELECT 1 FROM catalog_categories WHERE kind = ? AND id = ?) AS "e!: bool""#, kind, self.category_id).fetch_one(&mut **tx).await? {
            return Ok(Some(t("You must complete all compulsory fields")));
        }
        Ok(None)
    }
}

#[derive(Template)]
#[template(path = "catalog/add.html")]
struct Add { k: Kind, member: bool, categories: Vec<(i64, String)> }

pub async fn form(ctx: Ctx, k: Kind) -> Result {
    web::enter(&ctx, k.module()).await?;
    let categories = Tree::load(&ctx, k).await?.options();
    page(&ctx, k, &k.title(), Add { k, member: ctx.user.is_some(), categories }).await
}

pub async fn send(ctx: Ctx, k: Kind, form: Fields) -> Result {
    web::enter(&ctx, k.module()).await?;
    let add = format!("{}/add", k.path());
    let Some(user) = &ctx.user else { return web::go(&add) };
    if let Some(page) = web::too_many_posts(&ctx, &add).await? { return Ok(page) }
    let mut i = Input::read(&ctx, k, &form);
    i.description = cut(&i.description, 255);
    let mut tx = crate::db::write(&ctx.app.db).await?;
    // A second copy of a waiting submission has the same address, so it is refused as well.
    if let Some(problem) = i.problem(&mut tx, k, 0).await? { drop(tx); return page(&ctx, k, &k.title(), Says { bold: problem, text: String::new(), back: Some(add) }).await }
    let (kind, now) = (k.key(), now());
    sqlx::query!(
        "INSERT INTO catalog_items (kind, category_id, title, url, description, author, email, file_size, version, homepage, submitter_id, submitter, approved, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 0, ?)",
        kind, i.category_id, i.title, i.url, i.description, i.author, i.email, i.file_size, i.version, i.homepage, user.id, user.username, now
    ).execute(&mut *tx).await?;
    tx.commit().await?;
    let text = match (k, i.email.is_empty()) {
        (Kind::Downloads, _) => String::new(),
        (_, false) => t("You'll receive and E-mail when it's approved."),
        (_, true) => t("You didn't provide an Email address but we will check your link soon."),
    };
    page(&ctx, k, &k.title(), Says { bold: k.say("We received your Download submission. Thanks!", "We received your Link submission. Thanks!"), text, back: None }).await
}

#[derive(Template)]
#[template(path = "catalog/broken.html")]
struct Broken { k: Kind, thanks: bool }
pub async fn broken(ctx: Ctx, k: Kind, id: i64) -> Result {
    find(&ctx, k, id).await?;
    if ctx.user.is_none() { return web::go("/your-account") }
    page(&ctx, k, &k.title(), Broken { k, thanks: false }).await
}
pub async fn report(ctx: Ctx, k: Kind, id: i64) -> Result {
    find(&ctx, k, id).await?;
    let Some(user) = &ctx.user else { return web::go("/your-account") };
    sqlx::query!("INSERT INTO catalog_reports (item_id, user_id) VALUES (?, ?) ON CONFLICT DO NOTHING", id, user.id).execute(&ctx.app.db).await?;
    page(&ctx, k, &k.title(), Broken { k, thanks: true }).await
}

#[derive(Template)]
#[template(path = "catalog/modify.html")]
struct Modify { k: Kind, i: Item, member: bool, categories: Vec<(i64, String)> }
pub async fn modify(ctx: Ctx, k: Kind, id: i64) -> Result {
    let i = find(&ctx, k, id).await?;
    let categories = Tree::load(&ctx, k).await?.options();
    page(&ctx, k, &k.title(), Modify { k, i, member: ctx.user.is_some(), categories }).await
}
pub async fn request(ctx: Ctx, k: Kind, id: i64, form: Fields) -> Result {
    let item = find(&ctx, k, id).await?;
    let form_page = format!("{}/{id}/modify", k.path());
    let Some(user) = &ctx.user else { return web::go(&form_page) };
    if let Some(page) = web::too_many_posts(&ctx, &form_page).await? { return Ok(page) }
    let mut i = Input::read(&ctx, k, &form);
    // The form for links does not ask for the author.
    if !k.files() { (i.author, i.email) = (item.author, item.email) }
    let mut tx = crate::db::write(&ctx.app.db).await?;
    if let Some(problem) = i.problem(&mut tx, k, id).await? { drop(tx); return page(&ctx, k, &k.title(), Says { bold: problem, text: String::new(), back: Some(form_page) }).await }
    // One open request for each member and item: the last one counts.
    sqlx::query!("DELETE FROM catalog_changes WHERE item_id = ? AND user_id = ?", id, user.id).execute(&mut *tx).await?;
    sqlx::query!(
        "INSERT INTO catalog_changes (item_id, user_id, category_id, title, url, description, author, email, file_size, version, homepage) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        id, user.id, i.category_id, i.title, i.url, i.description, i.author, i.email, i.file_size, i.version, i.homepage
    ).execute(&mut *tx).await?;
    tx.commit().await?;
    page(&ctx, k, &k.title(), Says { bold: String::new(), text: t("Thanks for the information. We'll look into your request shortly."), back: None }).await
}
