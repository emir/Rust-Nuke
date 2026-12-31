//! Members. Managed by Super Users and by administrators of the Your Account module.
use super::{denied, go};
use crate::{
    account::MODULE, auth, ctx::{Admin, AdminCtx, Ctx, Fields}, db::{self, now}, error::Result, i18n::{filters, t},
    members::{self, Member, account_problem, letter, valid_email}, web::{self, Notice},
};
use askama::Template;
use axum::{Router, extract::{Path, Query}, routing::{get, post}};
use std::collections::HashMap;

pub fn router() -> Router {
    Router::new()
        .route("/your-account", get(list).post(add))
        .route("/your-account/find", get(find))
        .route("/your-account/{id}", get(edit).post(save))
        .route("/your-account/{id}/delete", get(ask_delete).post(delete))
        .route("/your-account/{id}/karma", post(karma))
}

async fn allowed(ctx: &Ctx, me: &Admin) -> Result<()> {
    if me.manages(MODULE) { Ok(()) } else { Err(denied(ctx, Some("Your Account")).await?.into()) }
}

/// Accounts of administrators are only for Super Users, the owner's only for the owner. Otherwise
/// somebody who manages members could take over the site by changing a password or e-mail address.
async fn load(ctx: &Ctx, me: &Admin, id: i64) -> Result<(Member, bool)> {
    allowed(ctx, me).await?;
    let Some(m) = Member::load(&ctx.app.db, id).await? else { return Err(web::not_found(ctx).await?.into()) };
    let rank = sqlx::query_scalar!("SELECT is_owner FROM admins WHERE user_id = ?", id).fetch_optional(&ctx.app.db).await?;
    if rank == Some(true) && !me.is_owner || rank.is_some() && !me.is_super { return Err(denied(ctx, None).await?.into()) }
    Ok((m, rank == Some(true)))
}

async fn problem(ctx: &Ctx, text: String, back: &str) -> Result {
    let title = t("User's Administration");
    ctx.page(&title, Notice { title: &title, text, back }).await
}

#[derive(Template)]
#[template(path = "admin/users.html")]
struct List { m: Member }
async fn list(AdminCtx(ctx, me): AdminCtx) -> Result {
    allowed(&ctx, &me).await?;
    ctx.page(&t("User's Administration"), List { m: Member::default() }).await
}

async fn find(AdminCtx(ctx, me): AdminCtx, Query(q): Query<HashMap<String, String>>) -> Result {
    allowed(&ctx, &me).await?;
    let get = |name: &str| q.get(name).map_or("", |v| v.trim());
    match Member::find(&ctx.app.db, get("chng_uid")).await? {
        Some(m) => go(&format!("/admin/your-account/{}{}", m.id, if get("op") == "delete" { "/delete" } else { "" })),
        None => problem(&ctx, t("User Doesn't Exists!"), "/admin/your-account").await,
    }
}

async fn add(AdminCtx(ctx, me): AdminCtx, form: Fields) -> Result {
    allowed(&ctx, &me).await?;
    let (name, email, password) = (form.get("username"), form.get("user_email"), form.raw("user_password"));
    let back = "/admin/your-account";
    if let Some(text) = account_problem(&ctx, name, email, &password) { return problem(&ctx, text, back).await }
    let (hash, now) = (auth::hash_password(password).await?, now());
    let mut tx = db::write(&ctx.app.db).await?;
    if let Some(text) = members::taken(&mut tx, name, email).await? { drop(tx); return problem(&ctx, text, back).await }
    let id = sqlx::query!("INSERT INTO users (username, email, password_hash, created_at) VALUES (?, ?, ?, ?)", name, email, hash, now)
        .execute(&mut *tx).await?.last_insert_rowid();
    members::save_profile(&mut tx, id, &form).await?;
    tx.commit().await?;
    go(&format!("/admin/your-account/{id}"))
}

fn years() -> Vec<(i64, String)> {
    (0..=10).map(|n| (n, match n { 0 => t("None"), 1 => t("1 Year"), n => format!("{n} {}", t("Years")) })).collect()
}

#[derive(Template)]
#[template(path = "admin/user_edit.html")]
struct Edit { m: Member, years: Vec<(i64, String)> }
async fn edit(AdminCtx(ctx, me): AdminCtx, Path(id): Path<i64>) -> Result {
    let (m, _) = load(&ctx, &me, id).await?;
    ctx.page(&t("User's Administration"), Edit { m, years: years() }).await
}

async fn save(AdminCtx(ctx, me): AdminCtx, Path(id): Path<i64>, form: Fields) -> Result {
    let (m, _) = load(&ctx, &me, id).await?;
    let back = format!("/admin/your-account/{id}");
    let (name, email) = (form.get("username"), form.get("user_email"));
    if name.is_empty() || email.is_empty() { return problem(&ctx, t("You need to complete all required fields"), &back).await }
    if name != m.username && !auth::valid_username(name) { return problem(&ctx, t("ERROR: Invalid Nickname"), &back).await }
    if !valid_email(email) { return problem(&ctx, t("ERROR: Invalid Email"), &back).await }
    let (password, again) = (form.raw("user_password"), form.raw("vpass"));
    let mut hash = None;
    if !password.is_empty() || !again.is_empty() {
        if password != again { return problem(&ctx, t("Sorry, the new passwords do not match. Go back and try again"), &back).await }
        if let Some(text) = auth::password_problem(&password, ctx.settings.min_pass) { return problem(&ctx, text, &back).await }
        hash = Some(auth::hash_password(password).await?);
    }
    let mut tx = db::write(&ctx.app.db).await?;
    // Only what changes is checked, or everybody would collide with themselves.
    let new = |a: &str, b: &str| if a.to_lowercase() == b.to_lowercase() { String::new() } else { a.to_owned() };
    if let Some(text) = members::taken(&mut tx, &new(name, &m.username), &new(email, &m.email)).await? { drop(tx); return problem(&ctx, text, &back).await }
    members::save_profile(&mut tx, id, &form).await?;
    sqlx::query!("UPDATE users SET username = ? WHERE id = ?", name, id).execute(&mut *tx).await?;
    if let Some(hash) = hash {
        let keep = ctx.token.as_deref().filter(|_| ctx.user.as_ref().is_some_and(|u| u.id == id));
        auth::set_password(&mut tx, id, &hash, keep).await?;
    }
    let letter = subscription(&ctx, &mut tx, &m, &form).await?;
    tx.commit().await?;
    if let Some((subject, text)) = letter { ctx.app.mail(email, subject, text) }
    go(&back)
}

/// Starts, extends or ends the subscription; returns the mail that says so.
async fn subscription(ctx: &Ctx, tx: &mut db::Tx, m: &Member, form: &Fields) -> Result<Option<(String, String)>> {
    let years = form.int("subscription_expire").clamp(0, 10);
    let site = &ctx.settings.site_name;
    let (subject, text) = if m.subscribed_until.is_some() && form.yes("unsubscribe") {
        sqlx::query!("DELETE FROM subscriptions WHERE user_id = ?", m.id).execute(&mut **tx).await?;
        let mut text = t("This is an automated email to let you know that your subscription to {site} has been cancelled.");
        if !form.get("reason").is_empty() { text += &format!("\n\n{}\n{}", t("Reason:"), form.get("reason")) }
        (t("Subscription Cancelled"), text)
    } else if years > 0 && (m.subscribed_until.is_some() || form.yes("subscription")) {
        let until = m.subscribed_until.unwrap_or_else(now) + years * 365 * 86400;
        sqlx::query!("INSERT INTO subscriptions (user_id, expires_at) VALUES (?, ?) ON CONFLICT (user_id) DO UPDATE SET expires_at = excluded.expires_at", m.id, until)
            .execute(&mut **tx).await?;
        if m.subscribed_until.is_some() {
            (t("Subscription Updated"), t("This is an automated email to let you know that your subscription to {site} has been updated and we added {n} year(s) to your account."))
        } else {
            (t("Subscription Activated"), t("This is an automated email to let you know that your subscription to {site} has been activated starting from now and will be valid for {n} year(s)."))
        }
    } else {
        return Ok(None);
    };
    let text = text.replace("{site}", site).replace("{n}", &years.to_string());
    Ok(Some((format!("{site}: {subject}"), letter(&ctx.app, &m.username, &text))))
}

#[derive(Template)]
#[template(path = "admin/user_delete.html")]
struct AskDelete { m: Member }
async fn ask_delete(AdminCtx(ctx, me): AdminCtx, Path(id): Path<i64>) -> Result {
    let (m, owner) = load(&ctx, &me, id).await?;
    if owner { return problem(&ctx, t("*(GOD account can't be deleted)"), "/admin/your-account").await }
    ctx.page(&t("User's Administration"), AskDelete { m }).await
}
async fn delete(AdminCtx(ctx, me): AdminCtx, Path(id): Path<i64>) -> Result {
    let (_, owner) = load(&ctx, &me, id).await?;
    if !owner { sqlx::query!("DELETE FROM users WHERE id = ?", id).execute(&ctx.app.db).await?; }
    go("/admin/your-account")
}

async fn karma(AdminCtx(ctx, me): AdminCtx, Path(id): Path<i64>, form: Fields) -> Result {
    let (m, _) = load(&ctx, &me, id).await?;
    let karma = form.int("karma").clamp(0, 3);
    if form.has("karma") { sqlx::query!("UPDATE users SET karma = ? WHERE id = ?", karma, id).execute(&ctx.app.db).await?; }
    go(&format!("/your-account/user/{}", web::path_part(&m.username)))
}
