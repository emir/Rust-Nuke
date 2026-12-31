use super::go;
use crate::{
    blocks::{self as core, Block, FILES, Shown}, ctx::{Ctx, Fields, SuperCtx}, db::{self, Tx, now}, error::Result,
    i18n::{filters, t}, modules::Audience, web::{self, Notice},
};
use askama::Template;
use axum::{Router, extract::Path, routing::{get, post}};

pub fn router() -> Router {
    Router::new()
        .route("/blocks", get(list).post(add))
        .route("/blocks/fix", post(fix))
        .route("/blocks/{id}", get(edit).post(save))
        .route("/blocks/{id}/show", get(show))
        .route("/blocks/{id}/move", post(shift))
        .route("/blocks/{id}/status", get(ask_status).post(status))
        .route("/blocks/{id}/delete", get(ask_delete).post(delete))
        .route("/headlines", get(headlines).post(add_headline))
        .route("/headlines/{id}", get(edit_headline).post(save_headline))
        .route("/headlines/{id}/delete", get(ask_delete_headline).post(delete_headline))
}

const POSITIONS: &[(&str, &str)] = &[("left", "Left"), ("up", "Center Up"), ("down", "Center Down"), ("right", "Right")];
const VIEWS: &[(&str, &str)] = &[("all", "All Visitors"), ("members", "Registered Users Only"), ("admins", "Administrators Only"), ("guests", "Anonymous Users Only")];
const REFRESH: &[(i64, &str)] = &[(1800, "1/2 Hour"), (3600, "1 Hour"), (18000, "5 Hours"), (36000, "10 Hours"), (86400, "24 Hours")];
const EXPIRE: &[(&str, &str)] = &[("0", "Deactivate"), ("1", "Delete")];

struct Row { b: Block, first: bool, last: bool }
impl Row {
    fn kind(&self) -> &str { &self.b.kind }
    fn view(&self) -> &'static str { Audience::parse(&self.b.audience).label() }
}
struct Headline { id: i64, name: String, url: String }

#[derive(Template)]
#[template(path = "admin/blocks.html")]
struct List { rows: Vec<Row>, headlines: Vec<(i64, String)>, files: Vec<(&'static str, &'static str)> }

async fn find(ctx: &Ctx, id: i64) -> Result<Block> {
    match core::find(ctx, id).await? {
        Some(b) => Ok(b),
        None => Err(web::not_found(ctx).await?.into()),
    }
}
async fn all_headlines(ctx: &Ctx) -> Result<Vec<Headline>> {
    Ok(sqlx::query_as!(Headline, "SELECT id, name, url FROM headlines ORDER BY name COLLATE NOCASE").fetch_all(&ctx.app.db).await?)
}

async fn list(SuperCtx(ctx): SuperCtx) -> Result {
    let all = core::all(&ctx).await?;
    let place = |i: usize| all.get(i).map(|b| b.position.as_str());
    let rows = all.iter().enumerate().map(|(i, b)| Row {
        first: i == 0 || place(i - 1) != Some(&b.position), last: place(i + 1) != Some(&b.position), b: b.clone(),
    }).collect();
    let mut headlines = vec![(0, "Custom".to_owned())];
    headlines.extend(all_headlines(&ctx).await?.into_iter().map(|h| (h.id, h.name)));
    let files = [("", "None")].into_iter().chain(FILES.iter().copied()).collect();
    ctx.page(&t("Blocks Administration"), List { rows, headlines, files }).await
}

/// Weights of one position become 1, 2, 3...
async fn renumber(tx: &mut Tx, position: &str) -> Result<()> {
    sqlx::query!(
        "UPDATE blocks SET weight = n.w FROM (SELECT id, ROW_NUMBER() OVER (ORDER BY weight, id) AS w FROM blocks WHERE position = ?) n
         WHERE blocks.id = n.id", position
    ).execute(&mut **tx).await?;
    Ok(())
}

fn choose<'a>(options: &[(&'a str, &str)], value: &str) -> &'a str {
    options.iter().map(|o| o.0).find(|o| *o == value).unwrap_or(options[0].0)
}
fn days(form: &Fields, name: &str) -> i64 { form.int(name).clamp(0, 999) * 86400 }

/// An RSS block is only accepted when its feed can be read right now.
async fn feed(ctx: &Ctx, url: &str) -> Result<String> {
    match core::fetch_feed(&ctx.app.http, url).await {
        Ok(html) => Ok(html),
        Err(e) => {
            tracing::warn!("feed {url}: {e}");
            Err(ctx.page(&t("Blocks Administration"), RssFail).await?.into())
        }
    }
}
#[derive(Template)]
#[template(path = "admin/block_rssfail.html")]
struct RssFail;

async fn add(SuperCtx(ctx): SuperCtx, form: Fields) -> Result {
    let (mut title, mut url) = (form.get("title").to_owned(), form.get("url").to_owned());
    if let Some(h) = all_headlines(&ctx).await?.into_iter().find(|h| h.id == form.int("headline")) {
        if title.is_empty() { title = h.name }
        url = h.url;
    }
    let file = FILES.iter().find(|f| f.0 == form.get("blockfile"));
    if let Some((_, label)) = file && title.is_empty() { title = (*label).into() }
    if title.is_empty() {
        return ctx.page(&t("Blocks Administration"), Notice { title: &t("Blocks Administration"), text: t("The block needs a title"), back: "/admin/blocks" }).await;
    }
    let (kind, file, content) = match file {
        Some((name, _)) => { url.clear(); ("file", *name, String::new()) }
        None if !url.is_empty() => ("rss", "", feed(&ctx, &url).await?),
        None => ("html", "", form.get("content").to_owned()),
    };
    let (position, audience) = (choose(POSITIONS, form.get("bposition")), choose(VIEWS, form.get("view")));
    let refresh = REFRESH.iter().map(|r| r.0).find(|r| *r == form.int("refresh")).unwrap_or(3600);
    let (now, active, subscribers, expire_delete) = (now(), form.yes("active"), form.yes("subscription"), form.yes("action"));
    let expires = Some(days(&form, "expire")).filter(|d| *d > 0).map(|d| now + d);
    let mut tx = db::write(&ctx.app.db).await?;
    sqlx::query!(
        "INSERT INTO blocks (kind, file, title, content, url, position, weight, active, audience, subscribers, refresh, fetched_at, expires_at, expire_delete)
         VALUES (?, ?, ?, ?, ?, ?, 1000000, ?, ?, ?, ?, ?, ?, ?)",
        kind, file, title, content, url, position, active, audience, subscribers, refresh, now, expires, expire_delete
    ).execute(&mut *tx).await?;
    renumber(&mut tx, position).await?;
    tx.commit().await?;
    go("/admin/blocks")
}

#[derive(Template)]
#[template(path = "admin/block_edit.html")]
struct Edit { b: Block, files: &'static [(&'static str, &'static str)], left: Option<(i64, i64)> }
async fn edit(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>) -> Result {
    let b = find(&ctx, id).await?;
    let left = b.expires_at.map(|t| (t - now()).max(0)).map(|s| ((s + 3599) / 3600, (s + 86399) / 86400));
    ctx.page(&t("Edit Block"), Edit { b, files: FILES, left }).await
}

async fn save(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>, form: Fields) -> Result {
    let mut b = find(&ctx, id).await?;
    if !form.get("title").is_empty() { b.title = form.get("title").into() }
    match b.kind.as_str() {
        "html" => b.content = form.get("content").into(),
        "file" => b.file = FILES.iter().find(|f| f.0 == form.get("blockfile")).map_or(b.file, |f| f.0.into()),
        "rss" => {
            b.refresh = REFRESH.iter().map(|r| r.0).find(|r| *r == form.int("refresh")).unwrap_or(b.refresh);
            if form.get("url") != b.url { b.url = form.get("url").into(); b.content = feed(&ctx, &b.url).await? }
        }
        _ => {}
    }
    let (old, position) = (b.position, choose(POSITIONS, form.get("bposition")));
    let weight = if old == position { b.weight } else { 1_000_000 };
    // The Administration block stays visible to administrators only.
    let audience = if b.file == "admin" { "admins" } else { choose(VIEWS, form.get("view")) };
    let (active, subscribers, expire_delete, more) = (form.yes("active"), form.yes("subscription"), form.yes("action"), days(&form, "moretime"));
    if more > 0 && b.kind != "system" { b.expires_at = Some(b.expires_at.unwrap_or(0).max(now()) + more) }
    let mut tx = db::write(&ctx.app.db).await?;
    sqlx::query!(
        "UPDATE blocks SET title = ?, content = ?, url = ?, file = ?, position = ?, weight = ?, active = ?, audience = ?,
         subscribers = ?, refresh = ?, expires_at = ?, expire_delete = ? WHERE id = ?",
        b.title, b.content, b.url, b.file, position, weight, active, audience, subscribers, b.refresh, b.expires_at, expire_delete, id
    ).execute(&mut *tx).await?;
    renumber(&mut tx, &old).await?;
    renumber(&mut tx, position).await?;
    tx.commit().await?;
    go("/admin/blocks")
}

/// One step up or down among the blocks of the same position.
async fn shift(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>, form: Fields) -> Result {
    let b = find(&ctx, id).await?;
    let mut tx = db::write(&ctx.app.db).await?;
    renumber(&mut tx, &b.position).await?;
    let step = if form.get("to") == "up" { -1 } else { 1 };
    let place = sqlx::query_scalar!("SELECT weight FROM blocks WHERE id = ?", id).fetch_one(&mut *tx).await?;
    let target = place + step;
    let swapped = sqlx::query!("UPDATE blocks SET weight = ? WHERE position = ? AND weight = ?", place, b.position, target).execute(&mut *tx).await?;
    if swapped.rows_affected() > 0 { sqlx::query!("UPDATE blocks SET weight = ? WHERE id = ?", target, id).execute(&mut *tx).await?; }
    tx.commit().await?;
    go("/admin/blocks")
}

async fn fix(SuperCtx(ctx): SuperCtx) -> Result {
    let mut tx = db::write(&ctx.app.db).await?;
    for (position, _) in POSITIONS { renumber(&mut tx, position).await? }
    tx.commit().await?;
    go("/admin/blocks")
}

#[derive(Template)]
#[template(path = "admin/block_show.html")]
struct Show { b: Block, shown: Shown, ask: bool }
async fn show(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>) -> Result {
    let b = find(&ctx, id).await?;
    let shown = core::show(&ctx, &b).await?;
    ctx.page(&t("Blocks Administration"), Show { b, shown, ask: false }).await
}
async fn ask_status(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>) -> Result {
    let b = find(&ctx, id).await?;
    let shown = core::show(&ctx, &b).await?;
    ctx.page(&t("Block Activation"), Show { b, shown, ask: true }).await
}
async fn status(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>, form: Fields) -> Result {
    let active = form.yes("active");
    sqlx::query!("UPDATE blocks SET active = ? WHERE id = ?", active, id).execute(&ctx.app.db).await?;
    go("/admin/blocks")
}

#[derive(Template)]
#[template(path = "admin/block_delete.html")]
struct AskDelete { b: Block }
async fn ask_delete(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>) -> Result {
    let b = find(&ctx, id).await?;
    if b.kind == "system" { return go("/admin/blocks") }
    ctx.page(&t("Blocks Administration"), AskDelete { b }).await
}
async fn delete(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>) -> Result {
    let b = find(&ctx, id).await?;
    let mut tx = db::write(&ctx.app.db).await?;
    sqlx::query!("DELETE FROM blocks WHERE id = ? AND kind <> 'system'", id).execute(&mut *tx).await?;
    renumber(&mut tx, &b.position).await?;
    tx.commit().await?;
    go("/admin/blocks")
}

// ---- Headline sites offered when adding an RSS block

#[derive(Template)]
#[template(path = "admin/headlines.html")]
struct Headlines { list: Vec<Headline> }
#[derive(Template)]
#[template(path = "admin/headline_edit.html")]
struct EditHeadline { h: Headline }
#[derive(Template)]
#[template(path = "admin/headline_delete.html")]
struct AskDeleteHeadline { h: Headline }

async fn headline(ctx: &Ctx, id: i64) -> Result<Headline> {
    match all_headlines(ctx).await?.into_iter().find(|h| h.id == id) {
        Some(h) => Ok(h),
        None => Err(web::not_found(ctx).await?.into()),
    }
}
async fn headlines(SuperCtx(ctx): SuperCtx) -> Result {
    ctx.page(&t("Headlines Administration"), Headlines { list: all_headlines(&ctx).await? }).await
}
async fn add_headline(SuperCtx(ctx): SuperCtx, form: Fields) -> Result {
    let (name, url) = (form.get("name"), form.get("url"));
    if !name.is_empty() && core::web_url(url) {
        sqlx::query!("INSERT INTO headlines (name, url) VALUES (?, ?)", name, url).execute(&ctx.app.db).await?;
    }
    go("/admin/headlines")
}
async fn edit_headline(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>) -> Result {
    ctx.page(&t("Headlines Administration"), EditHeadline { h: headline(&ctx, id).await? }).await
}
async fn save_headline(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>, form: Fields) -> Result {
    let (name, url) = (form.get("name"), form.get("url"));
    if !name.is_empty() && core::web_url(url) {
        sqlx::query!("UPDATE headlines SET name = ?, url = ? WHERE id = ?", name, url, id).execute(&ctx.app.db).await?;
    }
    go("/admin/headlines")
}
async fn ask_delete_headline(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>) -> Result {
    ctx.page(&t("Headlines Administration"), AskDeleteHeadline { h: headline(&ctx, id).await? }).await
}
async fn delete_headline(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>) -> Result {
    sqlx::query!("DELETE FROM headlines WHERE id = ?", id).execute(&ctx.app.db).await?;
    go("/admin/headlines")
}
