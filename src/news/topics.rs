//! The list of topics.
use super::{Story, stories};
use crate::{ctx::Ctx, error::Result, i18n::{filters, t}, web};
use askama::Template;
use axum::{extract::Path, http::header, response::IntoResponse};

pub fn image_url(id: i64, image: &str) -> String {
    match image.strip_prefix("upload:") {
        Some(time) => format!("/topics/{id}/image?{time}"),
        None => format!("/static/images/topics/{image}"),
    }
}

/// A picture an administrator uploaded.
pub async fn image(ctx: Ctx, Path(id): Path<i64>) -> Result {
    let Some(i) = sqlx::query!("SELECT mime, image FROM topic_images WHERE topic_id = ?", id).fetch_optional(&ctx.app.db).await? else { return web::not_found(&ctx).await };
    Ok(([(header::CONTENT_TYPE, i.mime), (header::CACHE_CONTROL, "public, max-age=86400".into())], i.image).into_response())
}

/// Id and title of all topics, for menus.
pub async fn names(ctx: &Ctx) -> Result<Vec<(i64, String)>> {
    Ok(sqlx::query!("SELECT id, title FROM topics ORDER BY title COLLATE NOCASE").fetch_all(&ctx.app.db).await?.into_iter().map(|r| (r.id, r.title)).collect())
}

struct Topic { id: i64, title: String, image: String, news: i64, reads: i64, stories: Vec<Story> }
impl Topic { fn image_url(&self) -> String { image_url(self.id, &self.image) } }

#[derive(Template)]
#[template(path = "news/topics.html")]
struct Page { topics: Vec<Topic> }

pub async fn list(ctx: &Ctx) -> Result<String> {
    let db = &ctx.app.db;
    let rows = sqlx::query!(
        r#"SELECT t.id, t.title, t.image, COUNT(s.id) AS "news!: i64", COALESCE(SUM(s.reads), 0) AS "reads!: i64"
           FROM topics t LEFT JOIN stories s ON s.topic_id = t.id AND s.live GROUP BY t.id ORDER BY t.title COLLATE NOCASE"#
    ).fetch_all(db).await?;
    let mut topics = Vec::new();
    for r in rows {
        let stories = stories!("WHERE live AND topic_id = ? ORDER BY published_at DESC, s.id DESC LIMIT 10", r.id).fetch_all(db).await?;
        topics.push(Topic { id: r.id, title: r.title, image: r.image, news: r.news, reads: r.reads, stories });
    }
    Ok(Page { topics }.render()?)
}

pub async fn page(ctx: Ctx) -> Result {
    web::enter(&ctx, "Topics").await?;
    ctx.html(&t("Topics"), &list(&ctx).await?).await
}
