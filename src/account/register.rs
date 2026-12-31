//! Registration, activation and forgotten passwords.
use super::{MODULE, go, notice, status, too_many};
use crate::{
    auth, ctx::{Ctx, Fields}, db::{self, now}, error::Result, i18n::{filters, t}, members::{self, Member, taken, valid_email}, web,
};
use askama::Template;
use axum::{extract::Path, http::StatusCode};

/// Activation links work this long.
const DAY: i64 = 86400;
const CODE_LIFE: i64 = 3600;

#[derive(Template)]
#[template(path = "account/new.html")]
struct New;
pub async fn form(ctx: Ctx) -> Result {
    web::enter(&ctx, MODULE).await?;
    if ctx.user.is_some() { return go("/your-account") }
    ctx.page(&t("New User Registration"), New).await
}

#[derive(Template)]
#[template(path = "account/error.html")]
struct Problem { text: String }
async fn problem(ctx: &Ctx, text: String) -> Result {
    let page = ctx.page(&t("Registration Error!"), Problem { text }).await?;
    Ok(status(StatusCode::BAD_REQUEST, page))
}

fn reserved(ctx: &Ctx, name: &str) -> bool {
    let list = ["root", "adm", "linux", "webmaster", "admin", "god", "administrator", "nobody", "anonymous", "operator"];
    list.iter().any(|r| name.eq_ignore_ascii_case(r)) || name.to_lowercase() == ctx.settings.anonymous.to_lowercase()
}

#[derive(Template)]
#[template(path = "account/confirm.html")]
struct Confirm<'a> { site: &'a str, username: &'a str, email: &'a str, token: String }

/// First step: check everything and let the visitor look at it once more.
pub async fn confirm(ctx: Ctx, form: Fields) -> Result {
    web::enter(&ctx, MODULE).await?;
    if ctx.user.is_some() { return go("/your-account") }
    // People do not see this field; programs fill it in.
    if !form.get("website").is_empty() { return problem(&ctx, t("ERROR: Invalid Nickname")).await }
    if ctx.app.mail_limiter.blocked(&ctx.ip) { return problem(&ctx, too_many()).await }
    let (username, email) = (form.get("username"), form.get("user_email"));
    let (password, again) = (form.raw("user_password"), form.raw("user_password2"));
    if !valid_email(email) { return problem(&ctx, t("ERROR: Invalid Email")).await }
    if !auth::valid_username(username) { return problem(&ctx, t("ERROR: Invalid Nickname")).await }
    if reserved(&ctx, username) { return problem(&ctx, t("ERROR: This Name is Reserved")).await }
    if let Some(text) = crate::forums::refused_account(&ctx.app.db, username, email).await? { return problem(&ctx, text).await }
    if password != again { return problem(&ctx, t("Both passwords are different. They need to be identical.")).await }
    let mut hash = String::new(); // left empty, one is made up in the second step
    if !password.is_empty() {
        if let Some(text) = auth::password_problem(&password, ctx.settings.min_pass) { return problem(&ctx, text).await }
        ctx.app.mail_limiter.hit(&ctx.ip);
        hash = auth::hash_password(password).await?;
    }
    let mut tx = db::write(&ctx.app.db).await?;
    if let Some(text) = taken(&mut tx, username, email).await? { drop(tx); return problem(&ctx, text).await }
    let (token, now) = (auth::random_text(43)?, now());
    let token_hash = auth::token_hash(&token);
    sqlx::query!("INSERT INTO pending_users (username, email, password_hash, token_hash, created_at) VALUES (?, ?, ?, ?, ?)", username, email, hash, token_hash, now)
        .execute(&mut *tx).await?;
    tx.commit().await?;
    ctx.page(&t("New User Registration"), Confirm { site: &ctx.settings.site_name, username, email, token }).await
}

#[derive(Template)]
#[template(path = "account/finish.html")]
struct Finish<'a> { site: &'a str }

/// Second step: reserve the nickname and send the activation link.
pub async fn finish(ctx: Ctx, form: Fields) -> Result {
    web::enter(&ctx, MODULE).await?;
    if ctx.app.mail_limiter.blocked(&ctx.ip) { return problem(&ctx, too_many()).await }
    ctx.app.mail_limiter.hit(&ctx.ip);
    let old = auth::token_hash(form.get("token"));
    // Hashing is slow, so it is done before the database is locked.
    let password = auth::random_text(12)?;
    let generated = auth::hash_password(password.clone()).await?;
    // The link gets a token of its own: the one on the page must not activate anything.
    let (token, now) = (auth::random_text(43)?, now());
    let (token_hash, since) = (auth::token_hash(&token), now - DAY);

    let mut tx = db::write(&ctx.app.db).await?;
    let row = sqlx::query!("SELECT id, username, email, password_hash FROM pending_users WHERE token_hash = ? AND NOT mailed AND created_at > ?", old, since)
        .fetch_optional(&mut *tx).await?;
    let Some(p) = row else { drop(tx); return go("/your-account/new") };
    if let Some(text) = taken(&mut tx, &p.username, &p.email).await? { drop(tx); return problem(&ctx, text).await }
    let made_up = p.password_hash.is_empty();
    let hash = if made_up { generated } else { p.password_hash };
    sqlx::query!("UPDATE pending_users SET mailed = 1, token_hash = ?, password_hash = ?, created_at = ? WHERE id = ?", token_hash, hash, now, p.id)
        .execute(&mut *tx).await?;
    tx.commit().await?;

    let site = &ctx.settings;
    let mut text = t("Welcome to {site}!\n\nYou or someone else has used your email account ({email}) to register an account at {site}.\n\nTo finish the registration process you should visit the following link in the next 24 hours to activate your user account, otherwise the information will be automatically deleted by the system and you should apply again:\n\n{link}\n\nNickname: {name}")
        .replace("{site}", &site.site_name).replace("{email}", &p.email).replace("{name}", &p.username)
        .replace("{link}", &link(&ctx, &format!("activate/{token}")));
    if made_up { text += &format!("\n{} {password}", t("Password:")) }
    ctx.app.mail(&p.email, t("New User Account Activation"), text);
    ctx.page(&t("New User Registration"), Finish { site: &site.site_name }).await
}

/// An address for mails. Built from the preferences, never from what a browser sent.
fn link(ctx: &Ctx, page: &str) -> String { format!("{}/your-account/{page}", ctx.settings.site_url.trim_end_matches('/')) }

#[derive(Template)]
#[template(path = "account/activate.html")]
struct Activated { username: Option<String> }

pub async fn activate(ctx: Ctx, Path(token): Path<String>) -> Result {
    let (hash, now) = (auth::token_hash(&token), now());
    let since = now - DAY;
    let mut tx = db::write(&ctx.app.db).await?;
    // Somebody may have been given the same nickname by an administrator meanwhile.
    let made = sqlx::query!(
        "INSERT INTO users (username, email, password_hash, created_at, last_ip)
         SELECT username, email, password_hash, ?, ? FROM pending_users WHERE token_hash = ? AND mailed AND created_at > ? ON CONFLICT DO NOTHING",
        now, ctx.ip, hash, since
    ).execute(&mut *tx).await?.rows_affected() > 0;
    let gone = sqlx::query!("DELETE FROM pending_users WHERE token_hash = ? AND mailed RETURNING username", hash).fetch_optional(&mut *tx).await?;
    tx.commit().await?;
    let username = gone.filter(|_| made).map(|g| g.username);
    let (title, code) = if username.is_some() { (t("New User Activation"), StatusCode::OK) } else { (t("New User Activation Error"), StatusCode::NOT_FOUND) };
    Ok(status(code, ctx.page(&title, Activated { username }).await?))
}

#[derive(Template)]
#[template(path = "account/lost.html")]
struct Lost;
pub async fn lost_form(ctx: Ctx) -> Result {
    web::enter(&ctx, MODULE).await?;
    ctx.page(&t("Lost your Password?"), Lost).await
}

/// Without a code: mail one. With the right code: mail a new password.
pub async fn lost(ctx: Ctx, form: Fields) -> Result {
    web::enter(&ctx, MODULE).await?;
    let (title, back) = (t("Lost your Password?"), "/your-account/lost-password");
    let app = &ctx.app;
    let (code, now) = (form.get("code").to_lowercase(), now());
    if app.mail_limiter.blocked(&ctx.ip) || (!code.is_empty() && app.limiter.blocked(&ctx.ip)) { return notice(&ctx, &title, too_many(), back).await }
    let Some(m) = Member::find(&app.db, form.get("username")).await? else {
        app.mail_limiter.hit(&ctx.ip);
        return notice(&ctx, &title, t("Sorry, no corresponding user info was found"), back).await;
    };
    let site = &ctx.settings.site_name;
    let intro = t("The user account '{name}' at {site} has this email associated with it. A Web user from {ip} has just requested")
        .replace("{name}", &m.username).replace("{site}", site).replace("{ip}", &ctx.ip);
    if code.is_empty() {
        app.mail_limiter.hit(&ctx.ip);
        // Nobody's mailbox is flooded: one code per account in 5 minutes.
        let (code, recent) = (auth::random_text(10)?, now - 300);
        let hash = auth::token_hash(&code);
        let new = sqlx::query!(
            "INSERT INTO password_codes (user_id, code_hash, created_at) VALUES (?, ?, ?)
             ON CONFLICT (user_id) DO UPDATE SET code_hash = excluded.code_hash, created_at = excluded.created_at WHERE created_at < ?", m.id, hash, now, recent
        ).execute(&app.db).await?.rows_affected() > 0;
        if new {
            app.mail(&m.email, t("Confirmation Code for {name}").replace("{name}", &m.username), format!(
                "{intro} {}\n\n{} {code}\n\n{}\n{}\n\n{}", t("a Confirmation Code to change the password."), t("Your Confirmation Code is:"),
                t("With this code you can assign a new password within an hour at"), link(&ctx, "lost-password"),
                t("If you didn't ask for this, don't worry. Just delete this Email.")));
        }
        return notice(&ctx, &title, t("Confirmation Code for {name} Mailed.").replace("{name}", &m.username), back).await;
    }
    let (hash, since) = (auth::token_hash(&code), now - CODE_LIFE);
    let mut tx = db::write(&app.db).await?;
    let right = sqlx::query!("DELETE FROM password_codes WHERE user_id = ? AND code_hash = ? AND created_at > ?", m.id, hash, since)
        .execute(&mut *tx).await?.rows_affected() > 0;
    if !right {
        drop(tx);
        app.limiter.hit(&ctx.ip);
        return notice(&ctx, &title, t("This Confirmation Code is wrong or too old."), back).await;
    }
    tx.commit().await?;
    let password = auth::random_text(12)?;
    let hash = auth::hash_password(password.clone()).await?;
    let mut tx = db::write(&app.db).await?;
    auth::set_password(&mut tx, m.id, &hash, None).await?;
    tx.commit().await?;
    app.mail(&m.email, t("User Password for {name}").replace("{name}", &m.username), members::letter(app, &m.username, &format!(
        "{intro} {}\n\n{} {password}\n\n{} {}", t("that a password be sent."), t("Your new Password is:"),
        t("You can change it after you login at"), link(&ctx, "edit"))));
    notice(&ctx, &title, t("Password for {name} Mailed.").replace("{name}", &m.username), "/your-account").await
}
