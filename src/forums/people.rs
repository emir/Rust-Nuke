//! Members as the forums show them, who is online, and the pages that explain.
use super::{Board, Forum, bbcode::Smiley, go, posting::smiley_rows, rank_of, ranks, rights::Act, who};
use crate::{ctx::{Ctx, Fields}, db::now, error::Result, i18n::{filters, t}, members::{Member, avatar_url, cut}, text::short_date, web::path_part};
use askama::Template;
use axum::{Router, extract::Path, http::{StatusCode, header}, response::IntoResponse, routing::get};

pub fn router() -> Router {
    Router::new()
        .route("/forums/user/{name}", get(show))
        .route("/forums/email/{name}", get(email).post(send_email))
        .route("/forums/online", get(online))
        .route("/forums/faq", get(faq))
        .route("/forums/bbcode", get(bbcode))
        .route("/forums/smilies", get(smilies))
        .route("/forums/login", get(login))
        .route("/forums/image/{id}", get(image))
}

async fn login(ctx: Ctx) -> Result {
    let mut b = Board::load(ctx, "index", None).await?;
    if b.me.is_some() { return go("/forums") }
    b.ctx.path = "/forums".into();
    let (_, body) = b.login().await?.into_parts();
    Ok((StatusCode::OK, [(header::CONTENT_TYPE, "text/html; charset=utf-8")], body).into_response())
}

/// Pictures for ranks and smilies that an administrator added.
async fn image(ctx: Ctx, Path(id): Path<i64>) -> Result {
    let Some(i) = sqlx::query!("SELECT mime, image FROM forum_images WHERE id = ?", id).fetch_optional(&ctx.app.db).await? else { return Ok(StatusCode::NOT_FOUND.into_response()) };
    Ok(([(header::CONTENT_TYPE, i.mime), (header::CACHE_CONTROL, "public, max-age=86400".into())], i.image).into_response())
}

#[derive(Template)]
#[template(path = "forums/profile.html")]
struct Profile<'a> {
    b: &'a Board, u: &'a Member, avatar: Option<String>, rank: String, joined: String, posts: i64, share: String, daily: String, email: Option<String>, jump: String,
}

async fn find(b: &Board, name: &str) -> Result<Member> {
    match Member::find(b.db(), name).await? { Some(u) => Ok(u), None => Err(b.stop(StatusCode::NOT_FOUND, t("Sorry but that user does not exist")).await) }
}

async fn show(ctx: Ctx, Path(name): Path<String>) -> Result {
    let b = Board::open(ctx, "profile", None).await?;
    let u = find(&b, &name).await?;
    let c = sqlx::query!(
        r#"SELECT (SELECT COUNT(*) FROM forum_posts WHERE user_id = u.id) AS "own!: i64", (SELECT COUNT(*) FROM forum_posts) AS "all!: i64", rank_id, created_at FROM users u WHERE id = ?"#, u.id
    ).fetch_one(b.db()).await?;
    let days = ((now() - c.created_at) as f64 / 86400.0).max(1.0);
    let ranks = ranks(b.db()).await?;
    let view = Profile {
        avatar: (!u.avatar.is_empty() && u.avatar != "blank.gif").then(|| avatar_url(u.id, &u.avatar)),
        rank: rank_of(&ranks, c.rank_id, c.own).map(|r| r.title.clone()).unwrap_or_default(), joined: short_date(c.created_at, "%d %b %Y"), posts: c.own,
        share: format!("{:.2}", c.own as f64 * 100.0 / c.all.max(1) as f64), daily: format!("{:.2}", c.own as f64 / days),
        email: (u.show_email || b.admin).then(|| if b.ctx.settings.forum_email { format!("/forums/email/{}", path_part(&u.username)) } else { format!("mailto:{}", u.email) }),
        jump: b.jump(None)?, u: &u, b: &b,
    };
    b.page(&format!("{} {}", t("Viewing profile"), u.username), view).await
}

#[derive(Template)]
#[template(path = "forums/email.html")]
struct Email<'a> { b: &'a Board, to: &'a str, subject: &'a str, message: &'a str, copy: bool, errors: Vec<String>, jump: String }

async fn recipient(b: &Board, name: &str) -> Result<Member> {
    b.member().await?;
    let u = find(b, name).await?;
    if b.ctx.settings.forum_email && (u.show_email || b.admin) { return Ok(u) }
    Err(b.stop(StatusCode::FORBIDDEN, t("This user does not wish to receive email. Try sending them a private message")).await)
}
async fn email(ctx: Ctx, Path(name): Path<String>) -> Result {
    let b = Board::open(ctx, "profile", None).await?;
    let u = recipient(&b, &name).await?;
    let jump = b.jump(None)?;
    b.page(&t("Send email"), Email { b: &b, to: &u.username, subject: "", message: "", copy: true, errors: vec![], jump }).await
}
async fn send_email(ctx: Ctx, Path(name): Path<String>, form: Fields) -> Result {
    let b = Board::open(ctx, "profile", None).await?;
    let u = recipient(&b, &name).await?;
    let me = b.member().await?;
    let (subject, message, copy) = (cut(form.get("subject"), 100), cut(form.get("message"), 10_000), form.has("cc_email"));
    let mut errors = vec![];
    if subject.is_empty() { errors.push(t("You must specify a subject for the email")) }
    if message.is_empty() { errors.push(t("You must enter a message to be emailed")) }
    if !errors.is_empty() {
        let jump = b.jump(None)?;
        return b.page(&t("Send email"), Email { b: &b, to: &u.username, subject: &subject, message: &message, copy, errors, jump }).await;
    }
    let app = &b.ctx.app;
    if app.mail_limiter.blocked(&b.ctx.ip) { return b.say(t("You cannot send another email at this time, try again later"), &[]).await }
    app.mail_limiter.hit(&b.ctx.ip);
    let text = t("The following is an email sent to you by {name} ({email}) via your account on {site}. If this message is spam, contains abusive or other comments you find offensive please contact the webmaster of the board. Answer to the address above.\n\nMessage sent to you follows\n~~~~~~~~~~~~~~~~~~~~~~~~~~~\n\n{text}")
        .replace("{name}", &me.username).replace("{email}", &me.email).replace("{site}", &b.ctx.settings.site_name).replace("{text}", &message);
    app.mail(&u.email, subject.clone(), text.clone());
    if copy { app.mail(&me.email, subject, text) }
    b.say(t("The email has been sent"), &[("Click %Here% to return to the Index", "/forums".into())]).await
}

type Seen = (String, String, String, String);
#[derive(Template)]
#[template(path = "forums/online.html")]
struct Online<'a> { b: &'a Board, head: String, guest_head: String, members: Vec<Seen>, guests: Vec<Seen>, jump: String }

/// Where somebody is, as an address and a name. Forums the visitor may not see are not told.
pub fn place(b: &Board, place: &str, forum: Option<&Forum>) -> (String, String) {
    let there = forum.filter(|f| b.may(f, Act::View)).map(|f| format!("/forums/{}", f.id)).unwrap_or_else(|| "/forums".into());
    match place {
        "forum" => (there.clone(), forum.filter(|f| b.may(f, Act::View)).map_or_else(|| t("Forum index"), |f| f.name.clone())),
        "posting" => (there, t("Posting a message")),
        "moderating" => (there, t("Moderator Control Panel")),
        "search" => ("/forums/search".into(), t("Searching forums")),
        "groups" => ("/forums/groups".into(), t("Usergroups")),
        "profile" => ("/forums".into(), t("Viewing profile")),
        "online" => ("/forums/online".into(), t("Viewing who is online")),
        "faq" => ("/forums/faq".into(), t("Viewing FAQ")),
        "messages" => ("/private-messages".into(), t("Viewing private messages")),
        _ => ("/forums".into(), t("Forum index")),
    }
}

async fn online(ctx: Ctx) -> Result {
    let b = Board::open(ctx, "online", None).await?;
    let since = now() - super::ONLINE;
    let rows = sqlx::query!(
        r#"SELECT o.forum_seen, o.forum_place, o.forum_id, u.id AS "id?", u.username AS "username?", COALESCE(u.hide_online, 0) AS "hidden!: bool"
           FROM online o LEFT JOIN users u ON u.id = o.user_id WHERE o.forum_seen > ? ORDER BY o.forum_seen DESC LIMIT 500"#, since
    ).fetch_all(b.db()).await?;
    let (mut members, mut guests, mut hidden, mut registered) = (vec![], vec![], 0, 0);
    for r in rows {
        let (url, place) = place(&b, &r.forum_place, b.forums.iter().find(|f| Some(f.id) == r.forum_id));
        let when = b.date(r.forum_seen);
        match r.username {
            Some(name) => {
                if r.hidden { hidden += 1 } else { registered += 1 }
                if r.hidden && !b.admin { continue }
                let link = who(r.id, &name).replace("<a ", "<a class=\"gen\" ");
                members.push((if r.hidden { format!("<i>{link}</i>") } else { link }, when, url, place));
            }
            None => guests.push((t("Guest"), when, url, place)),
        }
    }
    let view = Online {
        head: t("There are {n} Registered users and {h} Hidden users online").replace("{n}", &registered.to_string()).replace("{h}", &hidden.to_string()),
        guest_head: t("There are {n} Guest users online").replace("{n}", &guests.len().to_string()), members, guests, jump: b.jump(None)?, b: &b,
    };
    b.page(&t("Who is Online"), view).await
}

#[derive(Template)]
#[template(path = "forums/faq.html")]
struct Faq<'a> { b: &'a Board, jump: String }
async fn faq(ctx: Ctx) -> Result {
    let b = Board::open(ctx, "faq", None).await?;
    let jump = b.jump(None)?;
    b.page(&t("Forum FAQ"), Faq { b: &b, jump }).await
}
#[derive(Template)]
#[template(path = "forums/bbcode.html")]
struct Guide<'a> { b: &'a Board, jump: String }
async fn bbcode(ctx: Ctx) -> Result {
    let b = Board::open(ctx, "faq", None).await?;
    let jump = b.jump(None)?;
    b.page(&t("BBCode Guide"), Guide { b: &b, jump }).await
}

#[derive(Template)]
#[template(path = "forums/smilies.html")]
struct Smilies<'a> { rows: Vec<Vec<&'a Smiley>> }
async fn smilies(ctx: Ctx) -> Result {
    let b = Board::load(ctx, "popup", None).await?;
    b.popup(&t("Emoticons"), Smilies { rows: smiley_rows(&b, 500) })
}
