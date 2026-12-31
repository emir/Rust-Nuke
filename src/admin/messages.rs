use super::go;
use crate::{ctx::{Ctx, Fields, SuperCtx}, db::now, error::Result, i18n::{filters, t}, modules::Audience, web};
use askama::Template;
use axum::{Router, extract::Path, routing::get};

pub fn router() -> Router {
    Router::new()
        .route("/messages", get(list).post(add))
        .route("/messages/{id}", get(edit).post(save))
        .route("/messages/{id}/delete", get(ask_delete).post(delete))
}

struct Message { id: i64, title: String, content: String, active: bool, audience: String, lifetime: i64 }
impl Message {
    fn visible_to(&self) -> &'static str { Audience::parse(&self.audience).label() }
}

async fn all(ctx: &Ctx) -> Result<Vec<Message>> {
    Ok(sqlx::query_as!(Message, "SELECT id, title, content, active, audience, lifetime FROM messages ORDER BY id").fetch_all(&ctx.app.db).await?)
}
async fn find(ctx: &Ctx, id: i64) -> Result<Message> {
    match all(ctx).await?.into_iter().find(|m| m.id == id) {
        Some(m) => Ok(m),
        None => Err(web::not_found(ctx).await?.into()),
    }
}

const DAY: i64 = 86400;
const LIFETIMES: &[(i64, &str)] = &[(DAY, "1 Day"), (2 * DAY, "2 days"), (5 * DAY, "5 days"), (15 * DAY, "15 days"), (30 * DAY, "30 days"), (0, "Unlimited")];
const VIEWS: &[(&str, &str)] = &[
    ("all", "All Visitors"), ("guests", "Anonymous Users Only"), ("members", "Registered Users Only"),
    ("admins", "Administrators Only"), ("subscribers", "Subscribed Users Only"),
];

#[derive(Template)]
#[template(path = "admin/messages.html")]
struct List { messages: Vec<Message>, error: bool }
async fn list(SuperCtx(ctx): SuperCtx) -> Result { ctx.page(&t("Messages Administration"), List { messages: all(&ctx).await?, error: false }).await }

/// Title, content, lifetime, active, audience; `None` if a required one is missing.
fn read(form: &Fields) -> Option<(&str, &str, i64, bool, &'static str)> {
    let (title, content) = (form.get("title"), form.get("content"));
    let lifetime = LIFETIMES.iter().map(|l| l.0).find(|l| *l == form.int("expire"))?;
    let audience = VIEWS.iter().map(|v| v.0).find(|v| *v == form.get("view"))?;
    (!title.is_empty() && !content.is_empty()).then_some((title, content, lifetime, form.yes("active"), audience))
}

async fn add(SuperCtx(ctx): SuperCtx, form: Fields) -> Result {
    let Some((title, content, lifetime, active, audience)) = read(&form) else {
        return ctx.page(&t("Messages Administration"), List { messages: all(&ctx).await?, error: true }).await;
    };
    let now = now();
    sqlx::query!(
        "INSERT INTO messages (title, content, created_at, lifetime, active, audience) VALUES (?, ?, ?, ?, ?, ?)",
        title, content, now, lifetime, active, audience
    ).execute(&ctx.app.db).await?;
    go("/admin/messages")
}

#[derive(Template)]
#[template(path = "admin/message_edit.html")]
struct Edit { m: Message, error: bool }
async fn edit(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>) -> Result {
    ctx.page(&t("Messages Administration"), Edit { m: find(&ctx, id).await?, error: false }).await
}

async fn save(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>, form: Fields) -> Result {
    let old = find(&ctx, id).await?;
    let Some((title, content, lifetime, active, audience)) = read(&form) else {
        return ctx.page(&t("Messages Administration"), Edit { m: old, error: true }).await;
    };
    // Without a new start date, an expired message would switch itself off again at once.
    let restart = form.yes("chng_date") || (active && !old.active);
    let now = now();
    sqlx::query!(
        "UPDATE messages SET title = ?, content = ?, lifetime = ?, active = ?, audience = ?,
         created_at = CASE WHEN ? THEN ? ELSE created_at END WHERE id = ?",
        title, content, lifetime, active, audience, restart, now, id
    ).execute(&ctx.app.db).await?;
    go("/admin/messages")
}

#[derive(Template)]
#[template(path = "admin/message_delete.html")]
struct AskDelete;
async fn ask_delete(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>) -> Result {
    find(&ctx, id).await?;
    ctx.page(&t("Messages Administration"), AskDelete).await
}
async fn delete(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>) -> Result {
    sqlx::query!("DELETE FROM messages WHERE id = ?", id).execute(&ctx.app.db).await?;
    go("/admin/messages")
}
