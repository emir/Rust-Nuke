//! Surveys: voting, results, and the voting booth in blocks and next to stories.
use crate::{
    comments::{self, Item}, ctx::{Ctx, Fields}, db::now, error::Result, i18n::{filters, t}, members::{self, Activity}, web,
};
use askama::Template;
use axum::{Router, extract::{Path, Query}, response::{IntoResponse, Redirect}, routing::{get, post}};
use std::collections::HashMap;

pub fn router() -> Router {
    Router::new()
        .route("/surveys", get(index))
        .route("/surveys/{id}", get(vote_page))
        .route("/surveys/{id}/vote", post(vote))
        .route("/surveys/{id}/results", get(results))
}

pub const MODULE: &str = "Surveys";

pub struct Poll { pub id: i64, pub title: String, pub story_id: Option<i64>, pub story: Option<String>, pub votes: i64 }

pub async fn all(ctx: &Ctx) -> Result<Vec<Poll>> {
    Ok(sqlx::query_as!(Poll,
        r#"SELECT p.id, p.title, p.story_id, s.title AS "story?", (SELECT COUNT(*) FROM poll_votes v WHERE v.poll_id = p.id) AS "votes!: i64"
           FROM polls p LEFT JOIN stories s ON s.id = p.story_id ORDER BY p.id DESC"#
    ).fetch_all(&ctx.app.db).await?)
}
/// The newest survey that does not belong to a story.
pub async fn current(ctx: &Ctx) -> Result<Option<i64>> {
    Ok(sqlx::query_scalar!(r#"SELECT id AS "id!" FROM polls WHERE story_id IS NULL ORDER BY id DESC LIMIT 1"#).fetch_optional(&ctx.app.db).await?)
}

pub struct Choice { pub number: i64, pub text: String, pub votes: i64 }
pub async fn choices(ctx: &Ctx, id: i64) -> Result<Vec<Choice>> {
    Ok(sqlx::query_as!(Choice,
        r#"SELECT number, text, (SELECT COUNT(*) FROM poll_votes v WHERE v.poll_id = o.poll_id AND v.number = o.number) AS "votes!: i64"
           FROM poll_options o WHERE poll_id = ? ORDER BY number"#, id
    ).fetch_all(&ctx.app.db).await?)
}

#[derive(Template)]
#[template(path = "surveys/list.html")]
struct List { past: Vec<Poll>, attached: Vec<Poll>, admin: bool }

pub async fn list(ctx: &Ctx) -> Result<String> {
    let (attached, past) = all(ctx).await?.into_iter().partition(|p| p.story_id.is_some());
    Ok(List { past, attached, admin: ctx.manages(MODULE) }.render()?)
}
async fn index(ctx: Ctx) -> Result {
    web::enter(&ctx, MODULE).await?;
    ctx.html(&t("Surveys"), &list(&ctx).await?).await
}

#[derive(Template)]
#[template(path = "surveys/booth.html")]
struct Booth { id: i64, title: String, choices: Vec<Choice>, votes: i64, comments: Option<i64>, article: bool }

/// The form to vote with. `article`: shown next to the story it belongs to.
pub async fn booth(ctx: &Ctx, id: i64, article: bool) -> Result<Option<String>> {
    let row = sqlx::query!(
        r#"SELECT title, (SELECT COUNT(*) FROM comments WHERE poll_id = p.id AND approved) AS "comments!: i64" FROM polls p WHERE id = ?"#, id
    ).fetch_optional(&ctx.app.db).await?;
    let Some(row) = row else { return Ok(None) };
    let choices = choices(ctx, id).await?;
    let votes = choices.iter().map(|c| c.votes).sum();
    Ok(Some(Booth { id, title: row.title, choices, votes, comments: ctx.settings.poll_comm.then_some(row.comments), article }.render()?))
}

#[derive(Template)]
#[template(path = "surveys/vote.html")]
struct VotePage { b: crate::blocks::Shown, current: bool }

async fn vote_page(ctx: Ctx, Path(id): Path<i64>) -> Result {
    web::enter(&ctx, MODULE).await?;
    let Some(html) = booth(&ctx, id, false).await? else { return web::not_found(&ctx).await };
    let b = crate::blocks::Shown { title: t("Survey"), position: String::new(), class: "p-px", html: Some(html) };
    ctx.page(&t("Survey"), VotePage { b, current: current(&ctx).await? == Some(id) }).await
}

/// Members vote once, guests once a day per address. Without a choice only the results are shown.
async fn vote(ctx: Ctx, Path(id): Path<i64>, form: Fields) -> Result {
    web::enter(&ctx, MODULE).await?;
    let (user, now, number) = (ctx.user.as_ref().map(|u| u.id), now(), form.int("voteID"));
    let day = now - 86400;
    let first = sqlx::query!(
        "INSERT INTO poll_votes (poll_id, number, user_id, ip, created_at) SELECT poll_id, number, ?3, ?4, ?5 FROM poll_options
         WHERE poll_id = ?1 AND number = ?2
           AND NOT EXISTS (SELECT 1 FROM poll_votes WHERE poll_id = ?1 AND CASE WHEN ?3 IS NULL THEN ip = ?4 AND created_at > ?6 ELSE user_id = ?3 END)",
        id, number, user, ctx.ip, now, day
    ).execute(&ctx.app.db).await?.rows_affected() > 0;
    if first { members::award(&ctx, Activity::PollVote).await? }
    Ok(Redirect::to(&format!("/surveys/{id}/results")).into_response())
}

struct Bar { text: String, votes: i64, percent: String, width: i64 }
#[derive(Template)]
#[template(path = "surveys/results.html")]
struct Results<'a> { p: &'a Poll, site: &'a str, bars: Vec<Bar>, last: Vec<&'a Poll>, admin: bool }

async fn results(ctx: Ctx, Path(id): Path<i64>, Query(q): Query<HashMap<String, String>>) -> Result {
    web::enter(&ctx, MODULE).await?;
    let polls = all(&ctx).await?;
    let Some(p) = polls.iter().find(|p| p.id == id) else { return web::not_found(&ctx).await };
    let bars = choices(&ctx, id).await?.into_iter().map(|c| {
        let hundredths = c.votes * 10_000 / p.votes.max(1);
        Bar { text: c.text, votes: c.votes, percent: format!("{}.{:02}", hundredths / 100, hundredths % 100), width: hundredths / 100 * 2 }
    }).collect();
    let last = polls.iter().filter(|o| o.id != id && o.story_id.is_none()).take(5).collect();
    let mut body = Results { p, site: &ctx.settings.site_name, bars, last, admin: ctx.manages(MODULE) }.render()?;
    if ctx.settings.poll_comm { body += &comments::show(&ctx, Item::Poll(id), &p.title, &q).await? }
    ctx.html(&t("Survey Results"), &body).await
}
