//! Usergroups: joining, leaving and what their moderators do.
use super::{Board, Q, go, number, page, page_of, pages, profile};
use crate::{ctx::{Ctx, Fields}, db, error::Result, i18n::{filters, t}, members, web::path_part};
use askama::Template;
use axum::{Router, extract::{Path, Query}, http::StatusCode, routing::get};

pub fn router() -> Router { Router::new().route("/forums/groups", get(list)).route("/forums/groups/{id}", get(show).post(act)) }

pub const KINDS: [(i64, &str); 3] = [(0, "Open group"), (1, "Closed group"), (2, "Hidden group")];
const PAGE: i64 = 50;

#[derive(Template)]
#[template(path = "forums/groups.html")]
struct Groups<'a> { b: &'a Board, mine: Vec<(i64, String)>, pending: Vec<(i64, String)>, others: Vec<(i64, String)>, jump: String }

async fn list(ctx: Ctx, Query(q): Q) -> Result {
    if let id @ 1.. = number(&q, "g") { return go(&format!("/forums/groups/{id}")) }
    let b = Board::open(ctx, "groups", None).await?;
    let me = b.id();
    let rows = sqlx::query!(
        r#"SELECT g.id, g.name, g.kind, g.moderator_id IS ?1 AND ?1 IS NOT NULL AS "leads!: bool", m.pending AS "pending?" FROM usergroups g
           LEFT JOIN usergroup_members m ON m.group_id = g.id AND m.user_id = ?1 ORDER BY g.name"#, me
    ).fetch_all(b.db()).await?;
    let (mut mine, mut pending, mut others) = (vec![], vec![], vec![]);
    for g in rows {
        match g.pending {
            Some(true) => pending.push((g.id, g.name)),
            Some(false) => mine.push((g.id, g.name)),
            None if g.leads => mine.push((g.id, g.name)),
            None if g.kind < 2 || b.admin => others.push((g.id, g.name)),
            None => {}
        }
    }
    if mine.is_empty() && pending.is_empty() && others.is_empty() { return b.say(t("No Groups Exist"), &[]).await }
    let jump = b.jump(None)?;
    b.page(&t("Usergroups"), Groups { b: &b, mine, pending, others, jump }).await
}

struct Group { id: i64, name: String, description: String, kind: i64, moderator_id: Option<i64> }
struct Person { id: i64, name: String, posts: i64, location: String, email: Option<String>, url: String }
impl Person { fn page(&self) -> String { profile(&self.name) } }

#[derive(Template)]
#[template(path = "forums/group.html")]
struct Show<'a> {
    b: &'a Board, g: &'a Group, status: &'a str, action: &'a str, manages: bool, hidden: bool, moderator: Option<Person>, members: Vec<Person>, pending: Vec<Person>,
    pages: String, page_of: String, jump: String,
}

/// The group, whether the visitor leads it, and whether they belong to it (Some(true): not yet approved).
async fn find(b: &Board, id: i64) -> Result<(Group, bool, Option<bool>)> {
    let me = b.id();
    let g = sqlx::query_as!(Group, "SELECT id, name, description, kind, moderator_id FROM usergroups WHERE id = ?", id).fetch_optional(b.db()).await?;
    let Some(g) = g else { return Err(b.stop(StatusCode::NOT_FOUND, t("That user group does not exist")).await) };
    let pending = sqlx::query_scalar!("SELECT pending FROM usergroup_members WHERE group_id = ? AND user_id = ?", id, me).fetch_optional(b.db()).await?;
    let leads = b.admin || me.is_some() && me == g.moderator_id;
    Ok((g, leads, pending))
}

/// Members of a group; `pending`: those waiting; `only`: just this member, in the group or not.
async fn people(b: &Board, group: i64, pending: bool, only: Option<i64>, limit: i64, skip: i64) -> Result<Vec<Person>> {
    let rows = sqlx::query!(
        r#"SELECT u.id, u.username, u.location, u.email, u.show_email, u.url, (SELECT COUNT(*) FROM forum_posts WHERE user_id = u.id) AS "posts!: i64" FROM users u
           WHERE CASE WHEN ?3 IS NULL THEN u.id IN (SELECT user_id FROM usergroup_members WHERE group_id = ?1 AND pending = ?2 AND user_id IS NOT (SELECT moderator_id FROM usergroups WHERE id = ?1)) ELSE u.id = ?3 END
           ORDER BY u.username LIMIT ?4 OFFSET ?5"#, group, pending, only, limit, skip
    ).fetch_all(b.db()).await?;
    Ok(rows.into_iter().map(|u| Person {
        email: (u.show_email || b.admin).then(|| if b.ctx.settings.forum_email { format!("/forums/email/{}", path_part(&u.username)) } else { format!("mailto:{}", u.email) }),
        id: u.id, name: u.username, posts: u.posts, location: b.censor(&u.location), url: u.url,
    }).collect())
}

async fn show(ctx: Ctx, Path(id): Path<i64>, Query(q): Q) -> Result {
    let b = Board::open(ctx, "groups", None).await?;
    let (g, manages, member) = find(&b, id).await?;
    let (status, action) = match (b.id(), member, g.kind) {
        (None, ..) => ("Login to join or manage group memberships", ""),
        (me, ..) if me == g.moderator_id => ("You are the group moderator", ""),
        (_, Some(true), _) => ("Your membership of this group is pending", "leave"),
        (_, Some(false), _) => ("You are a member of this group", "leave"),
        (_, None, 0) => ("This is an open group, click to request membership", "join"),
        (_, None, 1) => ("This is a closed group, no more users accepted", ""),
        _ => ("This is a hidden group, automatic user addition is not allowed", ""),
    };
    let hidden = g.kind == 2 && !manages && member != Some(false);
    let total = sqlx::query_scalar!(r#"SELECT COUNT(*) AS "n!: i64" FROM usergroup_members WHERE group_id = ? AND NOT pending AND user_id IS NOT ?"#, id, g.moderator_id).fetch_one(b.db()).await?;
    let page = if hidden { 1 } else { page(&q, total, PAGE) };
    let total = if hidden { 0 } else { total };
    let view = Show {
        moderator: if g.moderator_id.is_some() && !hidden { people(&b, id, false, g.moderator_id, 1, 0).await?.pop() } else { None },
        members: if hidden { vec![] } else { people(&b, id, false, None, PAGE, (page - 1) * PAGE).await? },
        pending: if manages { people(&b, id, true, None, 500, 0).await? } else { vec![] },
        pages: pages(total, PAGE, page, &format!("/forums/groups/{id}?page=")), page_of: page_of(total, PAGE, page), jump: b.jump(None)?, status, action, manages, hidden, g: &g, b: &b,
    };
    b.page(&g.name, view).await
}

async fn act(ctx: Ctx, Path(id): Path<i64>, form: Fields) -> Result {
    let b = Board::open(ctx, "groups", None).await?;
    let (g, manages, member) = find(&b, id).await?;
    let me = b.member().await?;
    let (app, db) = (&b.ctx.app, b.db());
    let here = format!("/forums/groups/{id}");
    let links = [("Click %Here% to return to group information", here.clone()), ("Click %Here% to return to the Index", "/forums".to_owned())];
    let site = &b.ctx.settings.site_name;
    match form.get("op") {
        "join" => {
            if member.is_some() || g.moderator_id == Some(me.id) { return b.say(t("You are already a member of this group"), &links).await }
            if g.kind != 0 { return b.say(t("This is a closed group, no more users accepted"), &links).await }
            sqlx::query!("INSERT INTO usergroup_members (group_id, user_id, pending) VALUES (?, ?, 1) ON CONFLICT DO NOTHING", id, me.id).execute(db).await?;
            if let Some(leader) = g.moderator_id && let Some(m) = members::Member::load(db, leader).await? {
                let text = t("A user has requested to join a group you moderate on {site}. To approve or deny this request visit the following link:").replace("{site}", site)
                    + &format!("\n\n{}{here}", b.ctx.settings.site_url.trim_end_matches('/'));
                app.mail(&m.email, t("A request to join your group has been made"), members::letter(app, &m.username, &text));
            }
            b.say(t("You have successfully subscribed to this group<br>You will be notified when your subscription is approved by the group moderator"), &links).await
        }
        "leave" => {
            if !form.yes("confirm") {
                let text = t(if member == Some(true) { "Are you sure you want to un-subscribe from this pending group membership?" } else { "Are you sure you want to un-subscribe from this group?" });
                return b.confirm(text, here.clone(), vec![("op", "leave".into())], here).await;
            }
            sqlx::query!("DELETE FROM usergroup_members WHERE group_id = ? AND user_id = ?", id, me.id).execute(db).await?;
            b.say(t("You have been un-subscribed from this group."), &links).await
        }
        _ if !manages => b.say(t("You are not this groups moderator therefor you cannot preform that action."), &links).await,
        "type" => {
            let kind = form.int("group_type").clamp(0, 2);
            sqlx::query!("UPDATE usergroups SET kind = ? WHERE id = ?", kind, id).execute(db).await?;
            b.say(t("Successfully updated group type"), &links).await
        }
        "add" => {
            let name = form.get("username");
            let user = sqlx::query!("SELECT id, username, email FROM users WHERE username = ?", name).fetch_optional(db).await?;
            let Some(u) = user else { return b.say(t("The user you selected does not exist"), &links).await };
            let there = sqlx::query_scalar!("SELECT pending FROM usergroup_members WHERE group_id = ? AND user_id = ?", id, u.id).fetch_optional(db).await?;
            if there == Some(false) { return b.say(t("User is already a member of this group"), &links).await }
            sqlx::query!("INSERT INTO usergroup_members (group_id, user_id, pending) VALUES (?, ?, 0) ON CONFLICT (group_id, user_id) DO UPDATE SET pending = 0", id, u.id).execute(db).await?;
            tell(&b, &g, &u.username, &u.email, false);
            go(&here)
        }
        op @ ("remove" | "approve" | "deny") => {
            let ids: Vec<i64> = form.all("members").filter_map(|i| i.parse().ok()).collect();
            let list = serde_json::to_string(&ids).expect("numbers");
            let mut tx = db::write(db).await?;
            if op == "approve" {
                let people = sqlx::query!(
                    "SELECT u.username, u.email FROM usergroup_members m JOIN users u ON u.id = m.user_id WHERE m.group_id = ? AND m.pending AND u.id IN (SELECT value FROM json_each(?))", id, list
                ).fetch_all(&mut *tx).await?;
                sqlx::query!("UPDATE usergroup_members SET pending = 0 WHERE group_id = ? AND user_id IN (SELECT value FROM json_each(?))", id, list).execute(&mut *tx).await?;
                tx.commit().await?;
                for u in people { tell(&b, &g, &u.username, &u.email, true) }
            } else {
                let pending = op == "deny";
                sqlx::query!("DELETE FROM usergroup_members WHERE group_id = ? AND pending = ? AND user_id IN (SELECT value FROM json_each(?))", id, pending, list).execute(&mut *tx).await?;
                tx.commit().await?;
            }
            go(&here)
        }
        _ => go(&here),
    }
}

/// A mail to somebody who belongs to the group from now on.
fn tell(b: &Board, g: &Group, name: &str, email: &str, asked: bool) {
    let s = &b.ctx.settings;
    let text = t(if asked { "Congratulations, your request to join the \"{group}\" group on {site} has been approved.\nClick on the following link to see your group membership." }
        else { "Congratulations, you have been added to the \"{group}\" group on {site}.\nThis action was done by the group moderator or the site administrator, contact them for more information.\n\nYou can view your groups information here:" })
        .replace("{group}", &g.name).replace("{site}", &s.site_name) + &format!("\n\n{}/forums/groups/{}", s.site_url.trim_end_matches('/'), g.id);
    b.ctx.app.mail(email, t(if asked { "Your request has been approved" } else { "You have been added to this usergroup" }), members::letter(&b.ctx.app, name, &text));
}
