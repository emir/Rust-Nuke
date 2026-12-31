//! Administrators. They are members with extra rights: removing the rights keeps the account.
use super::{account_problem, clean_url, go, valid_email};
use crate::{auth, ctx::{Admin, AdminCtx, Ctx, Fields, SuperCtx}, db::{self, Tx}, error::Result, i18n::{filters, t}, modules::{self, Module}, web::{self, Notice}};
use askama::Template;
use axum::{Router, extract::Path, routing::get};

pub fn router() -> Router {
    Router::new()
        .route("/authors", get(list).post(add))
        .route("/authors/{id}", get(edit).post(save))
        .route("/authors/{id}/delete", get(ask_delete).post(delete))
}

struct Author { id: i64, username: String, name: String, email: String, url: String, is_super: bool, is_owner: bool }

async fn all(ctx: &Ctx) -> Result<Vec<Author>> {
    Ok(sqlx::query_as!(Author,
        "SELECT u.id, u.username, u.name, u.email, u.url, a.is_super, a.is_owner FROM admins a JOIN users u ON u.id = a.user_id
         ORDER BY a.is_owner DESC, u.username"
    ).fetch_all(&ctx.app.db).await?)
}
/// The owner's account is off limits for other Super Users.
async fn find(ctx: &Ctx, me: &Admin, id: i64) -> Result<Author> {
    match all(ctx).await?.into_iter().find(|a| a.id == id) {
        Some(a) if a.is_owner && !me.is_owner => Err(super::denied(ctx, None).await?.into()),
        Some(a) => Ok(a),
        None => Err(web::not_found(ctx).await?.into()),
    }
}

fn rights() -> impl Iterator<Item = &'static Module> { modules::ALL.iter().filter(|m| m.panel.is_some()) }

#[derive(Template)]
#[template(path = "admin/authors.html")]
struct List { authors: Vec<Author>, me_owner: bool, modules: Vec<&'static Module> }
async fn list(_: SuperCtx, AdminCtx(ctx, me): AdminCtx) -> Result {
    ctx.page(&t("Author's Administration"), List { authors: all(&ctx).await?, me_owner: me.is_owner, modules: rights().collect() }).await
}

async fn problem(ctx: &Ctx, text: String, back: &str) -> Result {
    ctx.page(&t("Author's Administration"), Notice { title: &t("Author's Creation Error"), text, back }).await
}

async fn grant(tx: &mut Tx, id: i64, form: &Fields) -> Result<()> {
    sqlx::query!("DELETE FROM admin_modules WHERE user_id = ?", id).execute(&mut **tx).await?;
    for m in rights().filter(|m| form.all("right").any(|r| r == m.name)) {
        sqlx::query!("INSERT INTO admin_modules (user_id, module) VALUES (?, ?)", id, m.name).execute(&mut **tx).await?;
    }
    Ok(())
}

async fn add(SuperCtx(ctx): SuperCtx, form: Fields) -> Result {
    let (nick, email, name, url) = (form.get("nickname"), form.get("email"), form.get("name"), clean_url(form.get("url")));
    let password = form.raw("pwd");
    let member = sqlx::query_scalar!("SELECT id FROM users WHERE username = ?", nick).fetch_optional(&ctx.app.db).await?;
    // An existing member only gets rights. A new account needs everything.
    let hash = if member.is_some() { String::new() } else {
        if let Some(text) = account_problem(&ctx, nick, email, &password) { return problem(&ctx, text, "/admin/authors").await }
        auth::hash_password(password).await?
    };
    let mut tx = db::write(&ctx.app.db).await?;
    let id = match member {
        Some(id) => id,
        None => {
            let now = db::now();
            sqlx::query!(
                "INSERT INTO users (username, email, name, url, password_hash, created_at) VALUES (?, ?, ?, ?, ?, ?)", nick, email, name, url, hash, now
            ).execute(&mut *tx).await?.last_insert_rowid()
        }
    };
    let is_super = form.yes("super");
    let new = sqlx::query!("INSERT INTO admins (user_id, is_super) VALUES (?, ?) ON CONFLICT DO NOTHING", id, is_super).execute(&mut *tx).await?;
    if new.rows_affected() == 0 { return problem(&ctx, t("This member is an administrator already"), "/admin/authors").await }
    grant(&mut tx, id, &form).await?;
    tx.commit().await?;
    go("/admin/authors")
}

struct Granted(Vec<String>);
impl Granted {
    fn contains(&self, module: &str) -> bool { self.0.iter().any(|m| m == module) }
}

#[derive(Template)]
#[template(path = "admin/author_edit.html")]
struct Edit { a: Author, granted: Granted, modules: Vec<&'static Module> }
async fn edit(_: SuperCtx, AdminCtx(ctx, me): AdminCtx, Path(id): Path<i64>) -> Result {
    let a = find(&ctx, &me, id).await?;
    let granted = sqlx::query_scalar!("SELECT module FROM admin_modules WHERE user_id = ?", id).fetch_all(&ctx.app.db).await?;
    ctx.page(&t("Author's Administration"), Edit { a, granted: Granted(granted), modules: rights().collect() }).await
}

async fn save(_: SuperCtx, AdminCtx(ctx, me): AdminCtx, Path(id): Path<i64>, form: Fields) -> Result {
    let a = find(&ctx, &me, id).await?;
    let back = format!("/admin/authors/{id}");
    let (nick, email, name, url) = (form.get("nickname"), form.get("email"), form.get("name"), clean_url(form.get("url")));
    if !auth::valid_username(nick) { return problem(&ctx, t("ERROR: Invalid Nickname"), &back).await }
    if !valid_email(email) { return problem(&ctx, t("ERROR: Invalid Email"), &back).await }
    let taken = sqlx::query_scalar!("SELECT id FROM users WHERE username = ? AND id <> ?", nick, id).fetch_optional(&ctx.app.db).await?;
    if taken.is_some() { return problem(&ctx, t("ERROR: Nickname taken"), &back).await }
    let (password, again) = (form.raw("pwd"), form.raw("pwd2"));
    let mut hash = None;
    if !password.is_empty() || !again.is_empty() {
        if password != again { return problem(&ctx, t("Sorry, the new passwords do not match. Go back and try again"), &back).await }
        if let Some(text) = auth::password_problem(&password, ctx.settings.min_pass) { return problem(&ctx, text, &back).await }
        hash = Some(auth::hash_password(password).await?);
    }
    let mut tx = db::write(&ctx.app.db).await?;
    sqlx::query!("UPDATE users SET username = ?, email = ?, name = ?, url = ? WHERE id = ?", nick, email, name, url, id).execute(&mut *tx).await?;
    if let Some(hash) = hash {
        sqlx::query!("UPDATE users SET password_hash = ? WHERE id = ?", hash, id).execute(&mut *tx).await?;
        // A new password signs the account out everywhere else.
        let current = ctx.token.as_deref().map(auth::token_hash);
        sqlx::query!("DELETE FROM sessions WHERE user_id = ? AND token_hash IS NOT ?", id, current).execute(&mut *tx).await?;
    }
    if !a.is_owner {
        let is_super = form.yes("super");
        sqlx::query!("UPDATE admins SET is_super = ? WHERE user_id = ?", is_super, id).execute(&mut *tx).await?;
        grant(&mut tx, id, &form).await?;
    }
    tx.commit().await?;
    go("/admin/authors")
}

#[derive(Template)]
#[template(path = "admin/author_delete.html")]
struct AskDelete { a: Author }
async fn ask_delete(_: SuperCtx, AdminCtx(ctx, me): AdminCtx, Path(id): Path<i64>) -> Result {
    let a = find(&ctx, &me, id).await?;
    ctx.page(&t("Author's Administration"), AskDelete { a }).await
}
async fn delete(_: SuperCtx, AdminCtx(ctx, me): AdminCtx, Path(id): Path<i64>) -> Result {
    find(&ctx, &me, id).await?;
    sqlx::query!("DELETE FROM admins WHERE user_id = ? AND NOT is_owner", id).execute(&ctx.app.db).await?;
    go("/admin/authors")
}
