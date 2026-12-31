//! Stories sent by visitors, waiting for a decision.
use super::{go, need, stories::{Draft, Purpose, Sender, form, reward}};
use crate::{ctx::{AdminCtx, Ctx, Fields}, db, error::Result, i18n::{filters, t}, news::MODULE, text, web};
use askama::Template;
use axum::{Router, extract::Path, routing::{get, post}};

pub fn router() -> Router {
    Router::new()
        .route("/submissions", get(list))
        .route("/submissions/delete", get(ask_delete_all).post(delete_all))
        .route("/submissions/{id}", get(view).post(decide))
        .route("/submissions/{id}/delete", post(delete))
}

struct Submission { id: i64, user_id: Option<i64>, name: String, email: String, topic_id: Option<i64>, title: String, intro: String, body: String, created_at: i64 }
impl Submission { fn when(&self) -> String { text::short_date(self.created_at, "%Y-%m-%d@%H:%M:%S") } }

async fn all(ctx: &Ctx) -> Result<Vec<Submission>> {
    Ok(sqlx::query_as!(Submission,
        r#"SELECT s.id, user_id, COALESCE(u.username, s.name) AS "name!: String", COALESCE(u.email, '') AS "email!: String", topic_id, title, intro, body, s.created_at
           FROM submissions s LEFT JOIN users u ON u.id = s.user_id ORDER BY s.id"#
    ).fetch_all(&ctx.app.db).await?)
}
async fn find(ctx: &Ctx, id: i64) -> Result<Submission> {
    match all(ctx).await?.into_iter().find(|s| s.id == id) { Some(s) => Ok(s), None => Err(web::not_found(ctx).await?.into()) }
}

#[derive(Template)]
#[template(path = "admin/submissions.html")]
struct List { waiting: Vec<Submission> }
async fn list(AdminCtx(ctx, _): AdminCtx) -> Result {
    need(&ctx, MODULE).await?;
    ctx.page(&t("Stories Submissions Administration"), List { waiting: all(&ctx).await? }).await
}

async fn view(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    need(&ctx, MODULE).await?;
    let s = find(&ctx, id).await?;
    let sender = Sender { name: s.name, email: s.email };
    let d = Draft { title: s.title, topic: s.topic_id.unwrap_or(0), intro: s.intro, body: s.body, ..Draft::empty() };
    form(&ctx, Purpose::Submission, d, Some(sender), None, true).await
}

async fn decide(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>, fields: Fields) -> Result {
    need(&ctx, MODULE).await?;
    let s = find(&ctx, id).await?;
    if fields.get("op") == "delete" { return remove(&ctx, id).await }
    let d = Draft::read(&fields);
    let error = if fields.get("op") == "post" { d.problem(&ctx).await? } else { None };
    if error.is_some() || fields.get("op") != "post" {
        return form(&ctx, Purpose::Submission, d, Some(Sender { name: s.name, email: s.email }), error, true).await;
    }
    let mut tx = db::write(&ctx.app.db).await?;
    // Two administrators may be at it: only the first one publishes.
    if sqlx::query!("DELETE FROM submissions WHERE id = ?", id).execute(&mut *tx).await?.rows_affected() > 0 {
        d.publish(&ctx, &mut tx, s.user_id, &s.name).await?;
        tx.commit().await?;
        reward(&ctx, s.user_id).await?;
    }
    go("/admin/submissions")
}

async fn remove(ctx: &Ctx, id: i64) -> Result {
    sqlx::query!("DELETE FROM submissions WHERE id = ?", id).execute(&ctx.app.db).await?;
    go("/admin/submissions")
}
async fn delete(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    need(&ctx, MODULE).await?;
    remove(&ctx, id).await
}

#[derive(Template)]
#[template(path = "admin/submissions_delete.html")]
struct AskDeleteAll { count: usize }
async fn ask_delete_all(AdminCtx(ctx, _): AdminCtx) -> Result {
    need(&ctx, MODULE).await?;
    ctx.page(&t("Stories Submissions Administration"), AskDeleteAll { count: all(&ctx).await?.len() }).await
}
async fn delete_all(AdminCtx(ctx, _): AdminCtx) -> Result {
    need(&ctx, MODULE).await?;
    sqlx::query!("DELETE FROM submissions").execute(&ctx.app.db).await?;
    go("/admin/submissions")
}
