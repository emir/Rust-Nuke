//! Stories Archive: every story by month.
use super::{Story, stories};
use crate::{ctx::Ctx, error::Result, i18n::{filters, t}, text, web};
use askama::Template;
use axum::extract::{Path, Query};
use chrono::NaiveDate;
use std::collections::HashMap;

const PER_PAGE: i64 = 250;

struct Month { year: i32, month: u32 }
impl Month { fn name(&self) -> String { text::month_name(self.month) } }

async fn all_months(ctx: &Ctx) -> Result<Vec<Month>> {
    let rows = sqlx::query_scalar!(
        r#"SELECT DISTINCT strftime('%Y-%m', published_at, 'unixepoch') AS "m!: String" FROM stories WHERE live ORDER BY 1 DESC"#
    ).fetch_all(&ctx.app.db).await?;
    Ok(rows.iter().filter_map(|m| { let (y, m) = m.rsplit_once('-')?; Some(Month { year: y.parse().ok()?, month: m.parse().ok()? }) }).collect())
}

#[derive(Template)]
#[template(path = "news/months.html")]
struct Months { months: Vec<Month> }
pub async fn months(ctx: &Ctx) -> Result<String> { Ok(Months { months: all_months(ctx).await? }.render()?) }

pub async fn page(ctx: Ctx) -> Result {
    web::enter(&ctx, "Stories_Archive").await?;
    ctx.html(&t("Stories Archive"), &months(&ctx).await?).await
}

#[derive(Template)]
#[template(path = "news/archive.html")]
struct Archive { title: String, stories: Vec<Story>, months: Vec<Month>, all: bool, member: bool, previous: Option<i64>, next: Option<i64> }

pub async fn month(ctx: Ctx, Path((year, month)): Path<(i32, u32)>) -> Result {
    web::enter(&ctx, "Stories_Archive").await?;
    let first = |y, m| NaiveDate::from_ymd_opt(y, m, 1).and_then(|d| d.and_hms_opt(0, 0, 0)).map(|d| d.and_utc().timestamp());
    let next = if month == 12 { first(year.saturating_add(1), 1) } else { first(year, month.saturating_add(1)) };
    let (Some(from), Some(until)) = (first(year, month), next) else { return web::not_found(&ctx).await };
    let stories = stories!("WHERE live AND published_at >= ? AND published_at < ? ORDER BY published_at DESC, s.id DESC", from, until).fetch_all(&ctx.app.db).await?;
    let title = format!("{}: {} {year}", ctx.settings.site_name, text::month_name(month));
    ctx.page(&t("Stories Archive"), Archive { title, stories, months: all_months(&ctx).await?, all: false, member: ctx.user.is_some(), previous: None, next: None }).await
}

pub async fn all(ctx: Ctx, Query(q): Query<HashMap<String, String>>) -> Result {
    web::enter(&ctx, "Stories_Archive").await?;
    let page = q.get("page").and_then(|p| p.parse::<i64>().ok()).unwrap_or(1).clamp(1, 1_000_000);
    let (skip, max) = ((page - 1) * PER_PAGE, PER_PAGE + 1);
    let mut stories = stories!("WHERE live ORDER BY published_at DESC, s.id DESC LIMIT ? OFFSET ?", max, skip).fetch_all(&ctx.app.db).await?;
    let more = stories.len() as i64 > PER_PAGE;
    stories.truncate(PER_PAGE as usize);
    let title = format!("{}: {}", ctx.settings.site_name, t("All Stories"));
    let page = Archive { title, stories, months: all_months(&ctx).await?, all: true, member: ctx.user.is_some(), previous: (page > 1).then_some(page - 1), next: more.then_some(page + 1) };
    ctx.page(&t("Stories Archive"), page).await
}
