//! Surveys: creating, announcing, editing, deleting.
use super::{go, need, stories::{Draft, PollDraft}};
use crate::{ctx::{AdminCtx, Ctx, Fields}, db, error::Result, i18n::{filters, t}, surveys::{self, Choice, MODULE, Poll}, web};
use askama::Template;
use axum::{Router, extract::Path, routing::get};

pub fn router() -> Router {
    Router::new()
        .route("/surveys", get(create_form).post(create))
        .route("/surveys/edit", get(async |a: AdminCtx| choose(a, false).await))
        .route("/surveys/delete", get(async |a: AdminCtx| choose(a, true).await))
        .route("/surveys/{id}", get(edit).post(save))
        .route("/surveys/{id}/delete", get(ask_delete).post(delete))
}

#[derive(Template)]
#[template(path = "admin/survey_new.html")]
struct New { d: Draft, error: Option<String>, news: bool, topics: Vec<(i64, String)>, categories: Vec<(i64, String)> }

async fn new_page(ctx: &Ctx, d: Draft, error: Option<String>) -> Result {
    let page = New { d, error, news: ctx.manages("News"), topics: crate::news::topics::names(ctx).await?, categories: super::categories::names(ctx).await? };
    ctx.page(&t("Polls/Surveys Administration"), page).await
}
async fn create_form(AdminCtx(ctx, _): AdminCtx) -> Result {
    need(&ctx, MODULE).await?;
    new_page(&ctx, Draft::empty(), None).await
}
/// With a story text the survey is also announced in the news.
async fn create(AdminCtx(ctx, _): AdminCtx, form: Fields) -> Result {
    need(&ctx, MODULE).await?;
    let mut d = Draft::read(&form);
    d.program = false;
    let announce = ctx.manages("News") && !(d.title.is_empty() && d.intro.is_empty());
    let poll = std::mem::take(&mut d.poll); // it is not attached to the story
    let mut error = poll.problem();
    if error.is_none() && announce { error = d.problem(&ctx).await? }
    if error.is_some() { d.poll = poll; return new_page(&ctx, d, error).await }
    let mut tx = db::write(&ctx.app.db).await?;
    poll.create(&mut tx, None).await?;
    if announce {
        let user = ctx.user.as_ref().expect("administrators are signed in");
        d.publish(&ctx, &mut tx, Some(user.id), &user.username).await?;
    }
    tx.commit().await?;
    go("/admin")
}

#[derive(Template)]
#[template(path = "admin/survey_choose.html")]
struct Choose { polls: Vec<Poll>, delete: bool }
async fn choose(AdminCtx(ctx, _): AdminCtx, delete: bool) -> Result {
    need(&ctx, MODULE).await?;
    ctx.page(&t("Polls/Surveys Administration"), Choose { polls: surveys::all(&ctx).await?, delete }).await
}

async fn find(ctx: &Ctx, id: i64) -> Result<Poll> {
    need(ctx, MODULE).await?;
    match surveys::all(ctx).await?.into_iter().find(|p| p.id == id) { Some(p) => Ok(p), None => Err(web::not_found(ctx).await?.into()) }
}

#[derive(Template)]
#[template(path = "admin/survey_edit.html")]
struct Edit { p: Poll, rows: Vec<Choice>, error: Option<String> }
async fn edit_page(ctx: &Ctx, p: Poll, error: Option<String>) -> Result {
    let mut set = surveys::choices(ctx, p.id).await?;
    let rows = (1..=12).map(|n| match set.iter().position(|c| c.number == n) { Some(i) => set.swap_remove(i), None => Choice { number: n, text: String::new(), votes: 0 } }).collect();
    ctx.page(&t("Polls/Surveys Administration"), Edit { p, rows, error }).await
}
async fn edit(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    let p = find(&ctx, id).await?;
    edit_page(&ctx, p, None).await
}
async fn save(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>, form: Fields) -> Result {
    let p = find(&ctx, id).await?;
    let d = PollDraft::read(&form);
    if let Some(error) = d.problem() { return edit_page(&ctx, p, Some(error)).await }
    let mut tx = db::write(&ctx.app.db).await?;
    sqlx::query!("UPDATE polls SET title = ? WHERE id = ?", d.title, id).execute(&mut *tx).await?;
    d.save_options(&mut tx, id).await?;
    tx.commit().await?;
    go(&format!("/surveys/{id}/results"))
}

#[derive(Template)]
#[template(path = "admin/survey_delete.html")]
struct AskDelete { p: Poll }
async fn ask_delete(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    ctx.page(&t("Polls/Surveys Administration"), AskDelete { p: find(&ctx, id).await? }).await
}
async fn delete(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    find(&ctx, id).await?;
    sqlx::query!("DELETE FROM polls WHERE id = ?", id).execute(&ctx.app.db).await?;
    go("/admin/surveys/delete")
}
