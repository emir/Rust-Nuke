//! Topics, their pictures and related links.
use super::{go, need};
use crate::{
    ctx::{AdminCtx, Ctx, Fields}, db::{self, now}, error::Result, i18n::{filters, t}, members::{clean_url, cut}, news::topics::image_url, web::{self, Assets, Notice},
};
use askama::Template;
use axum::{Router, extract::{DefaultBodyLimit, Multipart, Path}, routing::{get, post}};

const MODULE: &str = "Topics";
const IMAGE_BYTES: usize = 64 * 1024;
const IMAGE_SIDE: usize = 150;

pub fn router() -> Router {
    Router::new()
        .route("/topics", get(list).post(add))
        .route("/topics/{id}", get(edit).post(save))
        .route("/topics/{id}/delete", get(ask_delete).post(delete))
        .route("/topics/{id}/image", post(upload).layer(DefaultBodyLimit::max(IMAGE_BYTES + 4096)))
        .route("/topics/{id}/links/{link}", get(edit_link).post(save_link))
        .route("/topics/{id}/links/{link}/delete", post(delete_link))
}

struct Topic { id: i64, name: String, title: String, image: String }
impl Topic { fn image_url(&self) -> String { image_url(self.id, &self.image) } }
struct Link { id: i64, name: String, url: String }

async fn all(ctx: &Ctx) -> Result<Vec<Topic>> {
    Ok(sqlx::query_as!(Topic, "SELECT id, name, title, image FROM topics ORDER BY title COLLATE NOCASE").fetch_all(&ctx.app.db).await?)
}
async fn find(ctx: &Ctx, id: i64) -> Result<Topic> {
    need(ctx, MODULE).await?;
    match all(ctx).await?.into_iter().find(|t| t.id == id) { Some(t) => Ok(t), None => Err(web::not_found(ctx).await?.into()) }
}
async fn links(ctx: &Ctx, id: i64) -> Result<Vec<Link>> {
    Ok(sqlx::query_as!(Link, "SELECT id, name, url FROM topic_links WHERE topic_id = ? ORDER BY id", id).fetch_all(&ctx.app.db).await?)
}

/// The pictures that come with the program.
fn images() -> Vec<(String, String)> {
    let mut all: Vec<_> = Assets::iter().filter_map(|f| f.strip_prefix("images/topics/").map(|n| (n.to_owned(), n.to_owned()))).collect();
    all.sort();
    all
}

#[derive(Template)]
#[template(path = "admin/topics.html")]
struct List { topics: Vec<Topic>, images: Vec<(String, String)> }
async fn list(AdminCtx(ctx, _): AdminCtx) -> Result {
    need(&ctx, MODULE).await?;
    ctx.page(&t("Topics Manager"), List { topics: all(&ctx).await?, images: images() }).await
}

async fn problem(ctx: &Ctx, text: &str, back: &str) -> Result {
    let title = t("Topics Manager");
    ctx.page(&title, Notice { title: &title, text: t(text), back }).await
}
/// Name without spaces and title.
fn read(form: &Fields) -> Option<(String, String)> {
    let name = cut(&form.get("topicname").replace(char::is_whitespace, ""), 20);
    let title = cut(form.get("topictext"), 40);
    (!name.is_empty() && !title.is_empty()).then_some((name, title))
}

async fn add(AdminCtx(ctx, _): AdminCtx, form: Fields) -> Result {
    need(&ctx, MODULE).await?;
    let image = images().into_iter().map(|i| i.0).find(|i| i == form.get("topicimage")).unwrap_or_else(|| "AllTopics.gif".into());
    let Some((name, title)) = read(&form) else { return problem(&ctx, "You must complete all compulsory fields", "/admin/topics").await };
    let new = sqlx::query!("INSERT INTO topics (name, title, image) VALUES (?, ?, ?) ON CONFLICT DO NOTHING", name, title, image).execute(&ctx.app.db).await?.rows_affected() > 0;
    if !new { return problem(&ctx, "This topic already exists.", "/admin/topics").await }
    go("/admin/topics")
}

#[derive(Template)]
#[template(path = "admin/topic_edit.html")]
struct Edit { topic: Topic, images: Vec<(String, String)>, links: Vec<Link>, side: usize, kb: usize }
async fn edit(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    let topic = find(&ctx, id).await?;
    let mut images = images();
    if topic.image.starts_with("upload:") { images.insert(0, (topic.image.clone(), t("Uploaded picture"))) }
    ctx.page(&t("Topics Manager"), Edit { topic, images, links: links(&ctx, id).await?, side: IMAGE_SIDE, kb: IMAGE_BYTES / 1024 }).await
}
async fn save(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>, form: Fields) -> Result {
    let topic = find(&ctx, id).await?;
    let back = format!("/admin/topics/{id}");
    let Some((name, title)) = read(&form) else { return problem(&ctx, "You must complete all compulsory fields", &back).await };
    let image = images().into_iter().map(|i| i.0).find(|i| i == form.get("topicimage")).unwrap_or(topic.image);
    let (link, url) = (cut(form.get("name"), 30), clean_url(form.get("url")));
    let mut tx = db::write(&ctx.app.db).await?;
    if sqlx::query_scalar!(r#"SELECT EXISTS (SELECT 1 FROM topics WHERE name = ? AND id <> ?) AS "e!: bool""#, name, id).fetch_one(&mut *tx).await? {
        drop(tx); return problem(&ctx, "This topic already exists.", &back).await;
    }
    sqlx::query!("UPDATE topics SET name = ?, title = ?, image = ? WHERE id = ?", name, title, image, id).execute(&mut *tx).await?;
    if !link.is_empty() && !url.is_empty() {
        sqlx::query!("INSERT INTO topic_links (topic_id, name, url) VALUES (?, ?, ?)", id, link, url).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    go(&back)
}

async fn upload(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>, mut form: Multipart) -> Result {
    find(&ctx, id).await?;
    let back = format!("/admin/topics/{id}");
    let mut image = None;
    while let Ok(Some(field)) = form.next_field().await {
        if field.name() == Some("image") { image = field.bytes().await.ok() }
    }
    let found = image.as_deref().filter(|i| i.len() <= IMAGE_BYTES).and_then(|i| Some((i, crate::account::image_type(i, IMAGE_SIDE)?)));
    let Some((image, mime)) = found else { return problem(&ctx, "The picture must be a small GIF, PNG or JPEG file.", &back).await };
    let name = format!("upload:{}", now());
    let mut tx = db::write(&ctx.app.db).await?;
    sqlx::query!("INSERT INTO topic_images (topic_id, mime, image) VALUES (?, ?, ?) ON CONFLICT (topic_id) DO UPDATE SET mime = excluded.mime, image = excluded.image", id, mime, image)
        .execute(&mut *tx).await?;
    sqlx::query!("UPDATE topics SET image = ? WHERE id = ?", name, id).execute(&mut *tx).await?;
    tx.commit().await?;
    go(&back)
}

#[derive(Template)]
#[template(path = "admin/topic_delete.html")]
struct AskDelete { topic: Topic }
async fn ask_delete(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    ctx.page(&t("Topics Manager"), AskDelete { topic: find(&ctx, id).await? }).await
}
async fn delete(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    find(&ctx, id).await?;
    sqlx::query!("DELETE FROM topics WHERE id = ?", id).execute(&ctx.app.db).await?;
    go("/admin/topics")
}

#[derive(Template)]
#[template(path = "admin/topic_link.html")]
struct EditLink { topic: Topic, link: Link }
async fn edit_link(AdminCtx(ctx, _): AdminCtx, Path((id, link)): Path<(i64, i64)>) -> Result {
    let topic = find(&ctx, id).await?;
    let Some(link) = links(&ctx, id).await?.into_iter().find(|l| l.id == link) else { return web::not_found(&ctx).await };
    ctx.page(&t("Topics Manager"), EditLink { topic, link }).await
}
async fn save_link(AdminCtx(ctx, _): AdminCtx, Path((id, link)): Path<(i64, i64)>, form: Fields) -> Result {
    find(&ctx, id).await?;
    let (name, url) = (cut(form.get("name"), 30), clean_url(form.get("url")));
    if name.is_empty() || url.is_empty() { return problem(&ctx, "You must complete all compulsory fields", &format!("/admin/topics/{id}/links/{link}")).await }
    sqlx::query!("UPDATE topic_links SET name = ?, url = ? WHERE id = ? AND topic_id = ?", name, url, link, id).execute(&ctx.app.db).await?;
    go(&format!("/admin/topics/{id}"))
}
async fn delete_link(AdminCtx(ctx, _): AdminCtx, Path((id, link)): Path<(i64, i64)>) -> Result {
    find(&ctx, id).await?;
    sqlx::query!("DELETE FROM topic_links WHERE id = ? AND topic_id = ?", link, id).execute(&ctx.app.db).await?;
    go(&format!("/admin/topics/{id}"))
}
