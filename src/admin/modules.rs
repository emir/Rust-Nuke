use super::go;
use crate::{ctx::{Ctx, Fields, SuperCtx}, error::Result, i18n::{filters, t}, modules::{self as registry, Audience}, web};
use askama::Template;
use axum::{Router, extract::Path, routing::{get, post}};

pub fn router() -> Router {
    Router::new()
        .route("/modules", get(list))
        .route("/modules/{name}", get(edit).post(save))
        .route("/modules/{name}/status", post(status))
        .route("/modules/{name}/home", get(ask_home).post(set_home))
}

struct Row { name: String, title: String, active: bool, audience: Audience, in_menu: bool, group_id: Option<i64>, home: bool }

async fn rows(ctx: &Ctx) -> Result<Vec<Row>> {
    let rows = sqlx::query!("SELECT name, title, active, audience, in_menu, group_id FROM modules ORDER BY name COLLATE NOCASE").fetch_all(&ctx.app.db).await?;
    Ok(rows.into_iter().filter(|r| registry::by_name(&r.name).is_some()).map(|r| Row {
        home: r.name == ctx.settings.home_module, audience: Audience::parse(&r.audience),
        name: r.name, title: r.title, active: r.active, in_menu: r.in_menu, group_id: r.group_id,
    }).collect())
}
async fn row(ctx: &Ctx, name: &str) -> Result<Row> {
    match rows(ctx).await?.into_iter().find(|r| r.name == name) {
        Some(r) => Ok(r),
        None => Err(web::not_found(ctx).await?.into()),
    }
}

#[derive(Template)]
#[template(path = "admin/modules.html")]
struct List { rows: Vec<Row> }
async fn list(SuperCtx(ctx): SuperCtx) -> Result { ctx.page(&t("Modules Administration"), List { rows: rows(&ctx).await? }).await }

#[derive(Template)]
#[template(path = "admin/module_edit.html")]
struct Edit { m: Row, groups: Vec<(i64, String)> }
const VIEWS: &[(&str, &str)] = &[("all", "All Visitors"), ("members", "Registered Users Only"), ("admins", "Administrators Only"), ("subscribers", "Subscribed Users")];

async fn edit(SuperCtx(ctx): SuperCtx, Path(name): Path<String>) -> Result {
    let m = row(&ctx, &name).await?;
    let mut groups = vec![(0, t("None"))];
    groups.extend(sqlx::query!("SELECT id, name FROM groups ORDER BY points, name").fetch_all(&ctx.app.db).await?.into_iter().map(|g| (g.id, g.name)));
    ctx.page(&t("Modules Edit"), Edit { m, groups }).await
}

async fn save(SuperCtx(ctx): SuperCtx, Path(name): Path<String>, form: Fields) -> Result {
    let m = row(&ctx, &name).await?;
    let title = Some(form.get("custom_title")).filter(|t| !t.is_empty()).unwrap_or(&m.title);
    if m.home {
        // The homepage module stays open to everyone; only its name can change.
        sqlx::query!("UPDATE modules SET title = ? WHERE name = ?", title, name).execute(&ctx.app.db).await?;
    } else {
        let audience = VIEWS.iter().map(|v| v.0).find(|v| *v == form.get("view")).unwrap_or(m.audience.as_str());
        let (in_menu, group) = (form.yes("inmenu"), form.int("mod_group"));
        sqlx::query!(
            "UPDATE modules SET title = ?, audience = ?, in_menu = ?, group_id = (SELECT id FROM groups WHERE id = ?) WHERE name = ?",
            title, audience, in_menu, group, name
        ).execute(&ctx.app.db).await?;
    }
    go("/admin/modules")
}

async fn status(SuperCtx(ctx): SuperCtx, Path(name): Path<String>, form: Fields) -> Result {
    let m = row(&ctx, &name).await?;
    let active = form.yes("active");
    if !m.home {
        sqlx::query!("UPDATE modules SET active = ? WHERE name = ?", active, name).execute(&ctx.app.db).await?;
    }
    go("/admin/modules")
}

#[derive(Template)]
#[template(path = "admin/module_home.html")]
struct AskHome<'a> { old: &'a str, new: &'a str }
async fn ask_home(SuperCtx(ctx): SuperCtx, Path(name): Path<String>) -> Result {
    let m = row(&ctx, &name).await?;
    ctx.page(&t("Home Configuration"), AskHome { old: &ctx.settings.home_module, new: &m.name }).await
}
async fn set_home(SuperCtx(ctx): SuperCtx, Path(name): Path<String>) -> Result {
    let m = row(&ctx, &name).await?;
    sqlx::query!("UPDATE modules SET active = 1, audience = 'all', group_id = NULL WHERE name = ?", name).execute(&ctx.app.db).await?;
    ctx.app.change_settings(|s| s.home_module = m.name).await?;
    go("/admin/modules")
}
