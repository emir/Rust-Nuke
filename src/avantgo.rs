//! AvantGo: the latest stories without blocks, for small screens.
use crate::{ctx::Ctx, error::Result, i18n::filters, news::{self, Story, stories}, web};
use askama::Template;
use axum::{Router, extract::Path, response::{Html, IntoResponse}, routing::get};

const MODULE: &str = "AvantGo";

pub fn router() -> Router { Router::new().route("/avantgo", get(list)).route("/avantgo/{id}", get(story)) }

async fn enter(ctx: &Ctx) -> Result<()> { web::enter(ctx, MODULE).await?; web::enter(ctx, news::MODULE).await }

#[derive(Template)]
#[template(path = "avantgo/list.html")]
struct List<'a> { site: &'a str, slogan: &'a str, stories: Vec<Story> }
async fn list(ctx: Ctx) -> Result {
    enter(&ctx).await?;
    let stories = stories!("WHERE live ORDER BY published_at DESC, s.id DESC LIMIT 10").fetch_all(&ctx.app.db).await?;
    Ok(Html(List { site: &ctx.settings.site_name, slogan: &ctx.settings.slogan, stories }.render()?).into_response())
}

#[derive(Template)]
#[template(path = "avantgo/story.html")]
struct Page<'a> { site: &'a str, url: &'a str, s: Story }
async fn story(ctx: Ctx, Path(id): Path<i64>) -> Result {
    enter(&ctx).await?;
    let Some(s) = news::find(&ctx, id).await? else { return web::go("/avantgo") };
    Ok(Html(Page { site: &ctx.settings.site_name, url: ctx.settings.site_url.trim_end_matches('/'), s }.render()?).into_response())
}
