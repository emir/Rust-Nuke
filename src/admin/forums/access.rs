//! Usergroups, and what groups and single members may do in the forums.
use super::{MODULE, Q, done, find_user, go, manage::Choose, need, page, problem};
use crate::{
    ctx::{AdminCtx, Ctx, Fields}, db, error::Result, forums::{self, Forum, all_forums, groups::KINDS, rights::{self, ACTS, Access, FULL}}, i18n::{filters, t}, members::cut, web,
};
use askama::Template;
use axum::{Router, extract::{Path, Query}, routing::get};
use std::collections::HashMap;

pub fn router() -> Router {
    Router::new()
        .route("/forums/groups", get(choose_group))
        .route("/forums/groups/new", get(new_group).post(create_group))
        .route("/forums/groups/{id}", get(edit_group).post(save_group))
        .route("/forums/groupperms", get(choose_group_access))
        .route("/forums/groupperms/{id}", get(async |c: AdminCtx, id: Path<i64>, q: Q| show(c.0, Who::Group(id.0), q).await)
            .post(async |c: AdminCtx, id: Path<i64>, form: Fields| save(c.0, Who::Group(id.0), form).await))
        .route("/forums/userperms", get(choose_user_access))
        .route("/forums/userperms/{id}", get(async |c: AdminCtx, id: Path<i64>, q: Q| show(c.0, Who::User(id.0), q).await)
            .post(async |c: AdminCtx, id: Path<i64>, form: Fields| save(c.0, Who::User(id.0), form).await))
}

pub async fn groups(ctx: &Ctx) -> Result<Vec<(i64, String)>> {
    let rows = sqlx::query!("SELECT id, name FROM usergroups ORDER BY name COLLATE NOCASE").fetch_all(&ctx.app.db).await?;
    Ok(rows.into_iter().map(|g| (g.id, g.name)).collect())
}

// ---- usergroups

const GROUPS: (&str, &str) = ("/admin/forums/groups", "Group Administration");

async fn choose_group(AdminCtx(ctx, _): AdminCtx, Query(q): Q) -> Result {
    need(&ctx, MODULE).await?;
    if q.contains_key("id") { return go(&format!("/admin/forums/groups/{}", forums::number(&q, "id"))) }
    page(&ctx, GROUPS.1, "From this panel you can administer all your usergroups, you can; delete, create and edit existing groups. You may choose moderators, toggle open/closed group status and set the group name and description",
        Choose { head: "Select a group", label: "Group", button: "Look up group", options: groups(&ctx).await?, new: Some(("/admin/forums/groups/new", "Create new group")) }).await
}

struct Group { id: i64, name: String, description: String, kind: i64, moderator_id: Option<i64>, moderator: String }
#[derive(Template)]
#[template(path = "admin/forums/group.html")]
struct EditGroup { g: Group }
async fn load(ctx: &Ctx, id: i64) -> Result<Group> {
    need(ctx, MODULE).await?;
    let g = sqlx::query_as!(Group,
        r#"SELECT g.id, g.name, g.description, g.kind, g.moderator_id, COALESCE(u.username, '') AS "moderator!: String" FROM usergroups g LEFT JOIN users u ON u.id = g.moderator_id WHERE g.id = ?"#, id
    ).fetch_optional(&ctx.app.db).await?;
    match g { Some(g) => Ok(g), None => Err(web::not_found(ctx).await?.into()) }
}
async fn new_group(AdminCtx(ctx, _): AdminCtx) -> Result {
    need(&ctx, MODULE).await?;
    page(&ctx, GROUPS.1, "", EditGroup { g: Group { id: 0, name: String::new(), description: String::new(), kind: 0, moderator_id: None, moderator: String::new() } }).await
}
async fn edit_group(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    let g = load(&ctx, id).await?;
    page(&ctx, GROUPS.1, "", EditGroup { g }).await
}

async fn create_group(AdminCtx(ctx, _): AdminCtx, form: Fields) -> Result { need(&ctx, MODULE).await?; store(&ctx, None, &form).await }
async fn save_group(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>, form: Fields) -> Result {
    let old = load(&ctx, id).await?;
    if form.yes("delete") {
        sqlx::query!("DELETE FROM usergroups WHERE id = ?", id).execute(&ctx.app.db).await?;
        return done(&ctx, GROUPS.1, "You have successfully deleted this usergroup", GROUPS).await;
    }
    store(&ctx, Some(old), &form).await
}
async fn store(ctx: &Ctx, old: Option<Group>, form: &Fields) -> Result {
    let (name, description, kind) = (cut(form.get("group_name"), 40), cut(form.get("group_description"), 1000), form.int("group_type"));
    if name.is_empty() { return problem(ctx, GROUPS.1, "You must specify a name for this usergroup", GROUPS).await }
    if !KINDS.iter().any(|k| k.0 == kind) { return problem(ctx, GROUPS.1, "You must select a mode for this group, open or closed", GROUPS).await }
    if form.get("username").is_empty() { return problem(ctx, GROUPS.1, "You must specify a moderator for this usergroup", GROUPS).await }
    let Some(moderator) = find_user(ctx, form.get("username")).await? else { return problem(ctx, GROUPS.1, "Sorry, but that user does not exist", GROUPS).await };
    let mut tx = db::write(&ctx.app.db).await?;
    let id = if let Some(g) = &old {
        sqlx::query!("UPDATE usergroups SET name = ?, description = ?, kind = ?, moderator_id = ? WHERE id = ?", name, description, kind, moderator, g.id).execute(&mut *tx).await?;
        if form.yes("delete_old_moderator") && g.moderator_id != Some(moderator) {
            sqlx::query!("DELETE FROM usergroup_members WHERE group_id = ? AND user_id = ?", g.id, g.moderator_id).execute(&mut *tx).await?;
        }
        g.id
    } else {
        sqlx::query!("INSERT INTO usergroups (name, description, kind, moderator_id) VALUES (?, ?, ?, ?)", name, description, kind, moderator).execute(&mut *tx).await?.last_insert_rowid()
    };
    // Who leads a group belongs to it.
    sqlx::query!("INSERT INTO usergroup_members (group_id, user_id, pending) VALUES (?, ?, 0) ON CONFLICT (group_id, user_id) DO UPDATE SET pending = 0", id, moderator).execute(&mut *tx).await?;
    tx.commit().await?;
    done(ctx, GROUPS.1, if old.is_some() { "You have successfully updated the group" } else { "You have successfully created a new usergroup" }, GROUPS).await
}

// ---- access

#[derive(Clone, Copy)]
enum Who { Group(i64), User(i64) }
impl Who {
    fn ids(self) -> (Option<i64>, Option<i64>) { match self { Who::Group(id) => (Some(id), None), Who::User(id) => (None, Some(id)) } }
    fn back(self) -> (&'static str, &'static str) {
        match self { Who::Group(_) => ("/admin/forums/groupperms", "Group Permissions"), Who::User(_) => ("/admin/forums/userperms", "User Permissions") }
    }
    fn title(self) -> &'static str { match self { Who::Group(_) => GROUP_TITLE, Who::User(_) => USER_TITLE } }
}
const GROUP_TITLE: &str = "Group Permissions Control";
const USER_TITLE: &str = "User Permissions Control";
const GROUP_INTRO: &str = "Here you can alter the permissions and moderator status assigned to each user group. Do not forget when changing group permissions that individual user permissions may still allow the user entry to forums, etc. You will be warned if this is the case.";
const USER_INTRO: &str = "Here you can alter the permissions and moderator status assigned to each individual user. Do not forget when changing user permissions that group permissions may still allow the user entry to forums, etc. You will be warned if this is the case.";

async fn choose_group_access(AdminCtx(ctx, _): AdminCtx, Query(q): Q) -> Result {
    need(&ctx, MODULE).await?;
    if q.contains_key("id") { return go(&format!("/admin/forums/groupperms/{}", forums::number(&q, "id"))) }
    page(&ctx, GROUP_TITLE, GROUP_INTRO, Choose { head: "Select a Group", label: "Group", button: "Look up Group", options: groups(&ctx).await?, new: None }).await
}
async fn choose_user_access(AdminCtx(ctx, _): AdminCtx, Query(q): Q) -> Result {
    need(&ctx, MODULE).await?;
    let back = ("/admin/forums/userperms", "User Permissions");
    let Some(name) = q.get("username") else { return page(&ctx, USER_TITLE, USER_INTRO, super::FindUser { action: back.0, head: "Select a User" }).await };
    match find_user(&ctx, name.trim()).await? {
        Some(id) => go(&format!("/admin/forums/userperms/{id}")),
        None => problem(&ctx, USER_TITLE, "Sorry, but that user does not exist", back).await,
    }
}

struct Row { id: i64, name: String, access: Access, bits: Vec<(usize, &'static str, bool)> }
#[derive(Template)]
#[template(path = "admin/forums/access.html")]
struct Page { head: String, level: Option<&'static str>, others: Vec<(i64, String)>, others_at: &'static str, others_label: &'static str, intro: &'static str, rows: Vec<Row>, advanced: bool }

/// What was given to this group or member itself.
async fn given(ctx: &Ctx, who: Who) -> Result<HashMap<i64, Access>> {
    let (group, user) = who.ids();
    let rows = sqlx::query!("SELECT forum_id, allowed, moderator FROM forum_access WHERE group_id IS ? AND user_id IS ?", group, user).fetch_all(&ctx.app.db).await?;
    Ok(rows.into_iter().map(|r| (r.forum_id, Access { allowed: r.allowed, moderator: r.moderator })).collect())
}
async fn name(ctx: &Ctx, who: Who) -> Result<String> {
    need(ctx, MODULE).await?;
    let name = match who {
        Who::Group(id) => sqlx::query_scalar!("SELECT name FROM usergroups WHERE id = ?", id).fetch_optional(&ctx.app.db).await?,
        Who::User(id) => sqlx::query_scalar!("SELECT username FROM users WHERE id = ?", id).fetch_optional(&ctx.app.db).await?,
    };
    match name { Some(n) => Ok(n), None => Err(web::not_found(ctx).await?.into()) }
}

async fn show(ctx: Ctx, who: Who, Query(q): Q) -> Result {
    let name = name(&ctx, who).await?;
    let db = &ctx.app.db;
    let given = given(&ctx, who).await?;
    let rows: Vec<_> = all_forums(db).await?.into_iter().map(|f| {
        let access = given.get(&f.id).copied().unwrap_or_default();
        Row { id: f.id, name: f.name, access, bits: ACTS.iter().enumerate().map(|(i, a)| (i, a.1, access.allowed & (1 << i) != 0)).collect() }
    }).collect();
    let advanced = q.get("mode").map_or(rows.iter().any(|r| r.access.allowed != 0 && r.access.allowed != FULL), |m| m == "advanced");
    let view = match who {
        Who::Group(id) => {
            let people = sqlx::query!("SELECT u.id, u.username FROM usergroup_members m JOIN users u ON u.id = m.user_id WHERE m.group_id = ? AND NOT m.pending ORDER BY u.username LIMIT 200", id).fetch_all(db).await?;
            Page {
                head: format!("{}: {name}", t("Group name")), level: None, others: people.into_iter().map(|u| (u.id, u.username)).collect(), others_at: "/admin/forums/userperms",
                others_label: "This group has the following members", intro: GROUP_INTRO, rows, advanced,
            }
        }
        Who::User(id) => {
            let mine = sqlx::query!("SELECT g.id, g.name FROM usergroup_members m JOIN usergroups g ON g.id = m.group_id WHERE m.user_id = ? AND NOT m.pending ORDER BY g.name", id).fetch_all(db).await?;
            let admin = sqlx::query_scalar!(r#"SELECT EXISTS (SELECT 1 FROM admins WHERE user_id = ?) AS "e!: bool""#, id).fetch_one(db).await?;
            Page {
                head: format!("{}: {name}", t("Username")), level: Some(if admin { "Administrator" } else { "User" }), others: mine.into_iter().map(|g| (g.id, g.name)).collect(),
                others_at: "/admin/forums/groupperms", others_label: "Usergroup memberships", intro: USER_INTRO, rows, advanced,
            }
        }
    };
    page(&ctx, who.title(), "", view).await
}

async fn save(ctx: Ctx, who: Who, form: Fields) -> Result {
    name(&ctx, who).await?;
    let (group, user) = who.ids();
    let forums = all_forums(&ctx.app.db).await?;
    let mut closed: Vec<&Forum> = vec![];
    let mut tx = db::write(&ctx.app.db).await?;
    // Forums made while the form was open are not in it.
    for f in forums.iter().filter(|f| form.has(&format!("moderator{}", f.id))) {
        let allowed = if form.has(&format!("access{}", f.id)) { if form.yes(&format!("access{}", f.id)) { FULL } else { 0 } }
            else { (0..ACTS.len()).filter(|i| form.yes(&format!("access{}_{i}", f.id))).map(|i| 1 << i).sum() };
        let access = Access { allowed, moderator: form.yes(&format!("moderator{}", f.id)) };
        rights::give(&mut tx, f.id, group, user, access).await?;
        if !access.moderator && allowed == 0 && f.levels.contains('2') { closed.push(f) }
    }
    tx.commit().await?;
    let left = still_open(&ctx, who, &closed).await?;
    let mut text = t(if user.is_some() { "User permissions have been successfully updated" } else { "Group permissions have been successfully updated" });
    if !left.is_empty() {
        let why = if user.is_some() { "This user can still enter these forums because of a usergroup: {forums}" } else { "Members of this group can still enter these forums because of their own permissions: {forums}" };
        let names: Vec<_> = left.iter().map(|n| forums::bbcode::esc(n)).collect();
        text += &format!("<br><br>{}", t(why).replace("{forums}", &names.join(", ")));
    }
    done(&ctx, who.title(), &text, who.back()).await
}

/// Forums that were closed here but stay open in the other way.
async fn still_open(ctx: &Ctx, who: Who, closed: &[&Forum]) -> Result<Vec<String>> {
    let open = match who {
        Who::User(id) => sqlx::query_scalar!(
            "SELECT DISTINCT forum_id FROM forum_access WHERE group_id IN (SELECT group_id FROM usergroup_members WHERE user_id = ? AND NOT pending)", id).fetch_all(&ctx.app.db).await?,
        Who::Group(id) => sqlx::query_scalar!(
            "SELECT DISTINCT forum_id FROM forum_access WHERE user_id IN (SELECT user_id FROM usergroup_members WHERE group_id = ? AND NOT pending)", id).fetch_all(&ctx.app.db).await?,
    };
    Ok(closed.iter().filter(|f| open.contains(&f.id)).map(|f| f.name.clone()).collect())
}
