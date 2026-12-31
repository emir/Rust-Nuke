//! Reviews: the texts of the first page, reviews waiting to be published, changes and covers.
use super::{Confirm, go, need};
use crate::{ctx::{AdminCtx, Ctx, Fields}, db::{self, now}, error::Result, i18n::{filters, t}, members::cut, reviews::{MODULE, Preview, Review, Thanks, reviews}, text, web::{self, Notice}};
use askama::Template;
use axum::{Router, extract::{DefaultBodyLimit, Multipart, Path}, routing::{get, post}};

const TITLE: &str = "Reviews Administration";
const HOME: &str = "/admin/reviews";
const COVER_BYTES: usize = 256 * 1024;
const COVER_SIDE: usize = 600;

pub fn router() -> Router {
    Router::new()
        .route("/reviews", get(main).post(save_texts))
        .route("/reviews/{id}", get(edit).post(save))
        .route("/reviews/{id}/add", post(publish))
        .route("/reviews/{id}/delete", get(ask_delete).post(delete))
        .route("/reviews/{id}/cover", post(upload).layer(DefaultBodyLimit::max(COVER_BYTES + 4096)))
        .route("/reviews/{id}/cover/delete", post(delete_cover))
}

async fn find(ctx: &Ctx, id: i64) -> Result<Review> {
    need(ctx, MODULE).await?;
    match reviews!("WHERE r.id = ?", id).fetch_optional(&ctx.app.db).await? { Some(r) => Ok(r), None => Err(web::not_found(ctx).await?.into()) }
}

#[derive(Template)]
#[template(path = "admin/reviews/main.html")]
struct Main<'a> { title: &'a str, text: &'a str, waiting: Vec<Review> }
async fn main(AdminCtx(ctx, _): AdminCtx) -> Result {
    need(&ctx, MODULE).await?;
    let waiting = reviews!("WHERE NOT approved ORDER BY r.id").fetch_all(&ctx.app.db).await?;
    ctx.page(&t(TITLE), Main { title: &ctx.settings.reviews_title, text: &ctx.settings.reviews_text, waiting }).await
}
async fn save_texts(AdminCtx(ctx, _): AdminCtx, form: Fields) -> Result {
    need(&ctx, MODULE).await?;
    let (title, text) = (cut(form.get("title"), 100), form.get("description").to_owned());
    ctx.app.change_settings(|s| { s.reviews_title = title; s.reviews_text = text }).await?;
    go(HOME)
}

async fn problems(ctx: &Ctx, problems: Vec<String>, back: &str) -> Result {
    ctx.page(&t(TITLE), Notice { title: &t(TITLE), text: problems.join("<br>"), back }).await
}
async fn store(ctx: &Ctx, id: i64, r: &Review, hits: i64, date: i64) -> Result<()> {
    sqlx::query!(
        "UPDATE reviews SET title = ?, body = ?, reviewer = ?, email = ?, score = ?, url = ?, url_title = ?, hits = ?, created_at = ?, approved = 1 WHERE id = ?",
        r.title, r.body, r.reviewer, r.email, r.score, r.url, r.url_title, hits, date, id
    ).execute(&ctx.app.db).await?;
    Ok(())
}
/// The day from the form; the time of day stays as long as the day does.
fn date(form: &Fields, old: i64) -> i64 {
    match text::read_date(form.get("date")) { Some(day) if day != old - old.rem_euclid(86400) => day, _ => old }
}
async fn publish(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>, form: Fields) -> Result {
    let old = find(&ctx, id).await?;
    let r = Review::read(&ctx, &form);
    let found = r.problems();
    if !found.is_empty() { return problems(&ctx, found, HOME).await }
    store(&ctx, id, &r, old.hits, date(&form, old.created_at)).await?;
    go(HOME)
}

#[derive(Template)]
#[template(path = "admin/reviews/edit.html")]
struct Edit { r: Review, date: String, side: usize, kb: usize }
async fn edit(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    let r = find(&ctx, id).await?;
    ctx.page(&t("Review Modification"), Edit { date: r.date(), r, side: COVER_SIDE, kb: COVER_BYTES / 1024 }).await
}
async fn save(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>, form: Fields) -> Result {
    let old = find(&ctx, id).await?;
    let mut r = Review::read(&ctx, &form);
    let hits = form.int("hits").max(0);
    let date = date(&form, old.created_at);
    (r.id, r.hits, r.created_at, r.cover) = (id, hits, date, old.cover);
    if form.get("op") == "no" { return ctx.page(&t("Review Modification"), Edit { date: r.date(), r, side: COVER_SIDE, kb: COVER_BYTES / 1024 }).await }
    let found = r.problems();
    if form.get("op") != "ok" || !found.is_empty() {
        return ctx.page(&t("Review Modification"), Preview { date: r.date(), r, problems: found, admin: true, change: true }).await;
    }
    store(&ctx, id, &r, hits, date).await?;
    ctx.page(&t("Review Modification"), Thanks { name: None, live: true }).await
}

async fn ask_delete(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    let r = find(&ctx, id).await?;
    let no = if r.approved { format!("/reviews/{id}") } else { HOME.into() };
    ctx.page(&t(TITLE), Confirm { head: TITLE, title: format!("{} {}", t("Delete Review:"), r.title), text: t("Are you sure you want to delete this review and its comments?"), no: &no, yes_first: false }).await
}
async fn delete(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    let r = find(&ctx, id).await?;
    sqlx::query!("DELETE FROM reviews WHERE id = ?", id).execute(&ctx.app.db).await?;
    go(if r.approved { "/reviews" } else { HOME })
}

async fn upload(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>, mut form: Multipart) -> Result {
    find(&ctx, id).await?;
    let back = format!("{HOME}/{id}");
    let mut image = None;
    while let Ok(Some(field)) = form.next_field().await {
        if field.name() == Some("image") { image = field.bytes().await.ok() }
    }
    let found = image.as_deref().filter(|i| i.len() <= COVER_BYTES).and_then(|i| Some((i, crate::account::image_type(i, COVER_SIDE)?)));
    let Some((image, mime)) = found else { return problems(&ctx, vec![t("The picture must be a small GIF, PNG or JPEG file.")], &back).await };
    let now = now();
    let mut tx = db::write(&ctx.app.db).await?;
    sqlx::query!(
        "INSERT INTO review_covers (review_id, mime, image, changed_at) VALUES (?, ?, ?, ?) ON CONFLICT (review_id) DO UPDATE SET mime = excluded.mime, image = excluded.image, changed_at = excluded.changed_at",
        id, mime, image, now
    ).execute(&mut *tx).await?;
    tx.commit().await?;
    go(&back)
}
async fn delete_cover(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    find(&ctx, id).await?;
    sqlx::query!("DELETE FROM review_covers WHERE review_id = ?", id).execute(&ctx.app.db).await?;
    go(&format!("{HOME}/{id}"))
}
