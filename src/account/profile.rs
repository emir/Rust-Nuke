//! What members change about themselves.
use super::{go, member, notice};
use crate::{
    auth, ctx::{Ctx, Fields}, db::{self, now}, error::Result, i18n::{filters, t},
    members::{self, GALLERY, Member, cut, valid_email}, web,
};
use askama::Template;
use axum::{extract::{Multipart, Path}, http::{StatusCode, header}, response::{IntoResponse, Response}};

pub const AVATAR_BYTES: usize = 64 * 1024;
const AVATAR_SIDE: usize = 80;

struct Zone(i64);
impl std::fmt::Display for Zone {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        if self.0 == 0 { f.write_str("GMT") } else { write!(f, "GMT {:+} {}", self.0, t("Hours")) }
    }
}
fn zones() -> Vec<(i64, Zone)> { (-12..=12).map(|z| (z, Zone(z))).collect() }

#[derive(Template)]
#[template(path = "account/edit.html")]
struct Edit { m: Member, zones: Vec<(i64, Zone)>, side: usize, kb: usize }
pub async fn edit(ctx: Ctx) -> Result {
    let m = member(&ctx).await?;
    ctx.page(&t("Personal Information"), Edit { m, zones: zones(), side: AVATAR_SIDE, kb: AVATAR_BYTES / 1024 }).await
}

pub async fn save(ctx: Ctx, form: Fields) -> Result {
    let m = member(&ctx).await?;
    let refuse = async |text: String| notice(&ctx, &t("Personal Information"), text, "/your-account/edit").await;
    let email = form.get("user_email");
    if !valid_email(email) { return refuse(t("ERROR: Invalid Email")).await }
    let (password, again) = (form.raw("user_password"), form.raw("vpass"));
    let mut hash = None;
    if !password.is_empty() || !again.is_empty() {
        if password != again { return refuse(t("Both passwords are different. They need to be identical.")).await }
        if let Some(text) = auth::password_problem(&password, ctx.settings.min_pass) { return refuse(text).await }
        hash = Some(auth::hash_password(password).await?);
    }
    let bio = cut(form.get("bio"), 255);
    let (hide, reply, pm, popup) = (form.yes("user_hide_online"), form.yes("user_notify"), form.yes("user_notify_pm"), form.yes("user_popup_pm"));
    let (sig, bbcode, html, smile) = (form.yes("user_attachsig"), form.yes("user_allowbbcode"), form.yes("user_allowhtml"), form.yes("user_allowsmile"));
    let (zone, date) = (form.int("user_timezone").clamp(-12, 12), cut(form.get("user_dateformat"), 14));
    let mut tx = db::write(&ctx.app.db).await?;
    if !email.eq_ignore_ascii_case(&m.email) && members::taken(&mut tx, "", email).await?.is_some() {
        drop(tx);
        return refuse(t("ERROR: Email address already registered")).await;
    }
    members::save_profile(&mut tx, m.id, &form).await?;
    sqlx::query!(
        "UPDATE users SET bio = ?, hide_online = ?, notify_reply = ?, notify_pm = ?, popup_pm = ?, attach_sig = ?, allow_bbcode = ?, allow_html = ?,
         allow_smile = ?, timezone = ?, date_format = ? WHERE id = ?", bio, hide, reply, pm, popup, sig, bbcode, html, smile, zone, date, m.id
    ).execute(&mut *tx).await?;
    if let Some(hash) = hash { auth::set_password(&mut tx, m.id, &hash, ctx.token.as_deref()).await? }
    tx.commit().await?;
    go("/your-account")
}

#[derive(Template)]
#[template(path = "account/edit_home.html")]
struct EditHome { m: Member, news: bool, broadcast: bool }
pub async fn edit_home(ctx: Ctx) -> Result {
    let m = member(&ctx).await?;
    ctx.page(&t("Home Configuration"), EditHome { m, news: ctx.settings.user_news, broadcast: ctx.settings.broadcast_msg }).await
}
pub async fn save_home(ctx: Ctx, form: Fields) -> Result {
    let m = member(&ctx).await?;
    // Parts an administrator switched off are not on the form and keep their value.
    let news = if form.has("storynum") { form.int("storynum").clamp(1, 127) } else { m.news_num };
    let broadcast = if form.has("broadcast") { form.yes("broadcast") } else { m.broadcast };
    let (on, custom) = (form.yes("ublockon"), cut(form.get("ublock"), 5000));
    sqlx::query!("UPDATE users SET news_num = ?, broadcast = ?, custom_box_on = ?, custom_box = ? WHERE id = ?", news, broadcast, on, custom, m.id)
        .execute(&ctx.app.db).await?;
    go("/your-account")
}

const MODES: &[(&str, &str)] = &[("nocomments", "No Comments"), ("nested", "Nested"), ("flat", "Flat"), ("thread", "Thread")];
const ORDERS: &[(i64, &str)] = &[(0, "Oldest First"), (1, "Newest First"), (2, "Highest Scores First")];
const THRESHOLDS: &[(i64, &str)] = &[(-1, "-1: Uncut and Raw"), (0, "0: Almost Everything"), (1, "1: Filter Most Anonymous"),
    (2, "2: Score +2"), (3, "3: Score +3"), (4, "4: Score +4"), (5, "5: Score +5")];

#[derive(Template)]
#[template(path = "account/edit_comments.html")]
struct EditComments { m: Member }
pub async fn edit_comments(ctx: Ctx) -> Result {
    let m = member(&ctx).await?;
    ctx.page(&t("Comments Configuration"), EditComments { m }).await
}
pub async fn save_comments(ctx: Ctx, form: Fields) -> Result {
    let m = member(&ctx).await?;
    let mode = MODES.iter().map(|o| o.0).find(|o| *o == form.get("umode")).unwrap_or(&m.comment_mode);
    let (order, threshold) = (form.int("uorder").clamp(0, 2), form.int("thold").clamp(-1, 5));
    let (hide, max) = (form.yes("noscore"), form.int("commentmax").clamp(0, 1_000_000));
    sqlx::query!("UPDATE users SET comment_mode = ?, comment_order = ?, threshold = ?, hide_scores = ?, comment_max = ? WHERE id = ?",
        mode, order, threshold, hide, max, m.id).execute(&ctx.app.db).await?;
    go("/your-account")
}

#[derive(Template)]
#[template(path = "account/theme.html")]
struct Theme;
/// There is one theme; the page is kept for the day there is a second.
pub async fn theme(ctx: Ctx) -> Result {
    member(&ctx).await?;
    ctx.page(&t("Theme Selection"), Theme).await
}

// ---- avatars

#[derive(Template)]
#[template(path = "account/avatars.html")]
struct Gallery { files: Vec<String> }
pub async fn gallery(ctx: Ctx) -> Result {
    member(&ctx).await?;
    ctx.page(&t("Avatar Gallery"), Gallery { files: files() }).await
}
fn files() -> Vec<String> {
    let folder = GALLERY.trim_start_matches("/static/");
    let mut all: Vec<_> = web::Assets::iter().filter_map(|f| f.strip_prefix(folder).map(str::to_owned))
        .filter(|f| f.ends_with(".gif") && f != "blank.gif").collect();
    all.sort();
    all
}

#[derive(Template)]
#[template(path = "account/avatar_saved.html")]
struct Saved { m: Member }
async fn saved(ctx: &Ctx, id: i64) -> Result {
    let m = Member::load(&ctx.app.db, id).await?.unwrap_or_default();
    ctx.page(&t("Avatar Selection Successful!"), Saved { m }).await
}

pub async fn choose_avatar(ctx: Ctx, form: Fields) -> Result {
    let m = member(&ctx).await?;
    let Some(file) = files().into_iter().find(|f| f == form.get("avatar")) else { return go("/your-account/avatars") };
    let mut tx = db::write(&ctx.app.db).await?;
    sqlx::query!("DELETE FROM avatars WHERE user_id = ?", m.id).execute(&mut *tx).await?;
    sqlx::query!("UPDATE users SET avatar = ? WHERE id = ?", file, m.id).execute(&mut *tx).await?;
    tx.commit().await?;
    saved(&ctx, m.id).await
}

/// The type the bytes really have, whatever the file was called, if it may be an avatar.
/// The type of a GIF, PNG or JPEG picture that is not larger than `side` x `side`.
pub fn image_type(image: &[u8], side: usize) -> Option<&'static str> {
    let size = imagesize::blob_size(image).ok()?;
    if size.width > side || size.height > side || size.width * size.height == 0 { return None }
    match imagesize::image_type(image).ok()? {
        imagesize::ImageType::Gif => Some("image/gif"),
        imagesize::ImageType::Png => Some("image/png"),
        imagesize::ImageType::Jpeg => Some("image/jpeg"),
        _ => None,
    }
}

pub async fn upload_avatar(ctx: Ctx, mut form: Multipart) -> Result {
    let m = member(&ctx).await?;
    let mut image = None;
    while let Ok(Some(field)) = form.next_field().await {
        if field.name() == Some("avatar") { image = field.bytes().await.ok() }
    }
    let found = image.as_deref().filter(|i| i.len() <= AVATAR_BYTES).and_then(|i| Some((i, image_type(i, AVATAR_SIDE)?)));
    let Some((image, mime)) = found else {
        let text = t("The avatar must be a GIF, PNG or JPEG picture of at most {side} x {side} pixels and {kb} Kb.")
            .replace("{side}", &AVATAR_SIDE.to_string()).replace("{kb}", &(AVATAR_BYTES / 1024).to_string());
        return notice(&ctx, &t("Avatar control panel"), text, "/your-account/edit").await;
    };
    let name = format!("upload:{}", now());
    let mut tx = db::write(&ctx.app.db).await?;
    sqlx::query!("INSERT INTO avatars (user_id, mime, image) VALUES (?, ?, ?) ON CONFLICT (user_id) DO UPDATE SET mime = excluded.mime, image = excluded.image", m.id, mime, image)
        .execute(&mut *tx).await?;
    sqlx::query!("UPDATE users SET avatar = ? WHERE id = ?", name, m.id).execute(&mut *tx).await?;
    tx.commit().await?;
    saved(&ctx, m.id).await
}

pub async fn avatar(ctx: Ctx, Path(id): Path<i64>) -> Result<Response> {
    let row = sqlx::query!("SELECT mime, image FROM avatars WHERE user_id = ?", id).fetch_optional(&ctx.app.db).await?;
    let Some(a) = row else { return Ok(StatusCode::NOT_FOUND.into_response()) };
    Ok(([(header::CONTENT_TYPE, a.mime), (header::CACHE_CONTROL, "public, max-age=86400".into())], a.image).into_response())
}
