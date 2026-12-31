//! Groups members reach with their points, and what earns points.
use super::go;
use crate::{ctx::{Ctx, Fields, SuperCtx}, db, error::Result, i18n::{filters, t}, members::{ACTIVITIES, cut}, web::{self, Notice}};
use askama::Template;
use axum::{Router, extract::Path, routing::{get, post}};
use std::collections::HashMap;

pub fn router() -> Router {
    Router::new()
        .route("/groups", get(list).post(add))
        .route("/groups/points", post(save_points))
        .route("/groups/{id}", get(edit).post(save))
        .route("/groups/{id}/delete", get(ask_delete).post(delete))
}

struct Group { id: i64, name: String, description: String, points: i64, members: i64 }
struct Row { key: &'static str, name: &'static str, description: &'static str, points: i64 }

async fn all(ctx: &Ctx) -> Result<Vec<Group>> {
    Ok(sqlx::query_as!(Group,
        r#"SELECT id, name, description, points, (SELECT COUNT(*) FROM users u WHERE u.points >= g.points) AS "members!: i64"
           FROM groups g ORDER BY points, name"#
    ).fetch_all(&ctx.app.db).await?)
}
async fn find(ctx: &Ctx, id: i64) -> Result<Group> {
    match all(ctx).await?.into_iter().find(|g| g.id == id) {
        Some(g) => Ok(g),
        None => Err(web::not_found(ctx).await?.into()),
    }
}

#[derive(Template)]
#[template(path = "admin/groups.html")]
struct List { groups: Vec<Group>, activities: Vec<Row> }
async fn list(SuperCtx(ctx): SuperCtx) -> Result {
    let set: HashMap<String, i64> = sqlx::query!("SELECT activity, points FROM activity_points").fetch_all(&ctx.app.db).await?
        .into_iter().map(|r| (r.activity, r.points)).collect();
    let activities = ACTIVITIES.iter().map(|&(_, key, name, description)| Row { key, name, description, points: set.get(key).copied().unwrap_or(0) }).collect();
    ctx.page(&t("Users Group Administration"), List { groups: all(&ctx).await?, activities }).await
}

fn number(text: &str) -> Option<i64> { text.parse().ok().filter(|n| (0..=1_000_000_000).contains(n)) }

/// Name, description and points, or the page that says what is wrong.
async fn read(ctx: &Ctx, form: &Fields, back: &str) -> Result<(String, String, i64)> {
    let error = if form.get("name").is_empty() { t("The Group Name is empty. Go back and fix it.") }
        else if let Some(points) = number(form.get("points")) { return Ok((cut(form.get("name"), 255), form.get("description").into(), points)) }
        else { t("The value of the Points isn't numeric. Go back and fix it.") };
    Err(ctx.page(&t("Users Group Administration"), Notice { title: &t("Group Creation Error!"), text: error, back }).await?.into())
}

async fn add(SuperCtx(ctx): SuperCtx, form: Fields) -> Result {
    let (name, description, points) = read(&ctx, &form, "/admin/groups").await?;
    sqlx::query!("INSERT INTO groups (name, description, points) VALUES (?, ?, ?)", name, description, points).execute(&ctx.app.db).await?;
    go("/admin/groups")
}

#[derive(Template)]
#[template(path = "admin/group_edit.html")]
struct Edit { g: Group }
async fn edit(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>) -> Result {
    ctx.page(&t("Users Group Administration"), Edit { g: find(&ctx, id).await? }).await
}
async fn save(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>, form: Fields) -> Result {
    find(&ctx, id).await?;
    let (name, description, points) = read(&ctx, &form, &format!("/admin/groups/{id}")).await?;
    sqlx::query!("UPDATE groups SET name = ?, description = ?, points = ? WHERE id = ?", name, description, points, id).execute(&ctx.app.db).await?;
    go("/admin/groups")
}

#[derive(Template)]
#[template(path = "admin/group_delete.html")]
struct AskDelete { g: Group, modules: Vec<String> }
async fn ask_delete(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>) -> Result {
    let g = find(&ctx, id).await?;
    let modules = sqlx::query_scalar!("SELECT title FROM modules WHERE group_id = ? ORDER BY title", id).fetch_all(&ctx.app.db).await?;
    ctx.page(&t("Users Group Administration"), AskDelete { g, modules }).await
}
async fn delete(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>) -> Result {
    sqlx::query!("DELETE FROM groups WHERE id = ?", id).execute(&ctx.app.db).await?;
    go("/admin/groups")
}

/// All rows are one form: every Update button saves whatever was changed.
async fn save_points(SuperCtx(ctx): SuperCtx, form: Fields) -> Result {
    let mut tx = db::write(&ctx.app.db).await?;
    for (_, key, ..) in ACTIVITIES {
        let Some(points) = number(form.get(key)) else { continue };
        sqlx::query!("INSERT INTO activity_points (activity, points) VALUES (?, ?) ON CONFLICT (activity) DO UPDATE SET points = excluded.points", key, points)
            .execute(&mut *tx).await?;
    }
    tx.commit().await?;
    go("/admin/groups")
}
