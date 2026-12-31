//! Private messages, in the look of the forums. A message waiting to be read is one row, in the inbox of
//! its receiver, and is shown as the sender's outbox; once read, the sender gets a copy for the sentbox.
use crate::{
    ctx::{Ctx, Fields}, db::{self, Tx, now}, error::Result,
    forums::{Board, PERIODS, Q, go, number, page, page_of, pages, period, posting::{Text, again, flood_text, quote, smiley_rows}, bbcode::Smiley, who}, i18n::{filters, t},
    members::{self, Member}, web,
};
use askama::Template;
use axum::{Router, extract::{Path, Query}, http::StatusCode, routing::get};

pub fn router() -> Router {
    Router::new()
        .route("/private-messages", get(async |c: Ctx, q: Q| folder(c, "inbox", q).await).post(async |c: Ctx, f: Fields| delete(c, "inbox", f).await))
        .route("/private-messages/sentbox", get(async |c: Ctx, q: Q| folder(c, "sentbox", q).await).post(async |c: Ctx, f: Fields| delete(c, "sentbox", f).await))
        .route("/private-messages/outbox", get(async |c: Ctx, q: Q| folder(c, "outbox", q).await).post(async |c: Ctx, f: Fields| delete(c, "outbox", f).await))
        .route("/private-messages/savebox", get(async |c: Ctx, q: Q| folder(c, "savebox", q).await).post(async |c: Ctx, f: Fields| delete(c, "savebox", f).await))
        .route("/private-messages/new", get(new).post(send_new))
        .route("/private-messages/popup", get(popup))
        .route("/private-messages/{id}", get(read).post(act))
        .route("/private-messages/{id}/edit", get(edit).post(send_edit))
}

const FOLDERS: [(&str, &str); 4] = [("inbox", "Inbox"), ("sentbox", "Sentbox"), ("outbox", "Outbox"), ("savebox", "Savebox")];
fn title(folder: &str) -> String { t(FOLDERS.iter().find(|f| f.0 == folder).map_or("", |f| f.1)) }
fn url(folder: &str) -> String { if folder == "inbox" { "/private-messages".into() } else { format!("/private-messages/{folder}") } }
const PAGE: i64 = 50;

/// Every page starts here.
async fn open(ctx: Ctx) -> Result<Board> {
    web::enter(&ctx, "Private_Messages").await?;
    let b = Board::load(ctx, "messages", None).await?;
    if !b.ctx.settings.pm_on && !b.admin { return Err(b.stop(StatusCode::FORBIDDEN, t("Private messaging has been disabled on this board")).await) }
    Ok(b)
}
fn limit(b: &Board, folder: &str) -> i64 {
    let s = &b.ctx.settings;
    match folder { "sentbox" => s.pm_sentbox, "savebox" => s.pm_savebox, _ => s.pm_inbox }
}

struct Nav<'a> { current: &'a str }
impl Nav<'_> { fn items(&self) -> Vec<(&'static str, String, String, bool)> { FOLDERS.iter().map(|f| (f.0, t(f.1), url(f.0), f.0 == self.current)).collect() } }

struct Row { id: i64, subject: String, unread: bool, other: String, when: String }
#[derive(Template)]
#[template(path = "private_messages/folder.html")]
struct Folder<'a> { b: &'a Board, nav: Nav<'a>, name: String, rows: Vec<Row>, full: Option<i64>, days: i64, pages: String, page_of: String, jump: String }

async fn folder(ctx: Ctx, folder: &'static str, Query(q): Q) -> Result {
    let b = open(ctx).await?;
    let me = b.member().await?.id;
    let (days, since) = period(&q);
    let all = sqlx::query_scalar!(
        r#"SELECT COUNT(*) AS "n!: i64" FROM private_messages WHERE CASE WHEN ?2 = 'outbox' THEN sender_id = ?1 AND box = 'inbox' AND unread ELSE owner_id = ?1 AND box = ?2 END"#, me, folder
    ).fetch_one(b.db()).await?;
    let total = sqlx::query_scalar!(
        r#"SELECT COUNT(*) AS "n!: i64" FROM private_messages WHERE CASE WHEN ?2 = 'outbox' THEN sender_id = ?1 AND box = 'inbox' AND unread ELSE owner_id = ?1 AND box = ?2 END AND created_at >= ?3"#,
        me, folder, since
    ).fetch_one(b.db()).await?;
    let page = page(&q, total, PAGE);
    let skip = (page - 1) * PAGE;
    let rows = sqlx::query!(
        r#"SELECT id, subject, unread, sender_id, receiver_id, sender, receiver, created_at FROM private_messages
           WHERE CASE WHEN ?2 = 'outbox' THEN sender_id = ?1 AND box = 'inbox' AND unread ELSE owner_id = ?1 AND box = ?2 END AND created_at >= ?3
           ORDER BY id DESC LIMIT ?4 OFFSET ?5"#, me, folder, since, PAGE, skip
    ).fetch_all(b.db()).await?;
    let rows = rows.into_iter().map(|m| {
        let (id, name) = if matches!(folder, "inbox" | "savebox") { (m.sender_id, m.sender) } else { (m.receiver_id, m.receiver) };
        Row { id: m.id, subject: b.censor(&m.subject), unread: m.unread && folder == "inbox", other: who(id, &name).replace("<a ", "<a class=\"name\" "), when: b.date(m.created_at) }
    }).collect();
    let link = format!("{}?{}page=", url(folder), if days > 0 { format!("days={days}&") } else { String::new() });
    let view = Folder {
        nav: Nav { current: folder }, name: title(folder), rows, full: (folder != "outbox").then(|| (all * 100 / limit(&b, folder).max(1)).min(100)), days,
        pages: pages(total, PAGE, page, &link), page_of: page_of(total, PAGE, page), jump: b.jump(None)?, b: &b,
    };
    b.page(&title(folder), view).await
}

/// Deletes the marked messages or the whole folder, after asking. Unread mail can be taken back from the outbox.
async fn delete(ctx: Ctx, folder: &'static str, form: Fields) -> Result {
    let b = open(ctx).await?;
    let me = b.member().await?.id;
    let all = form.get("op") == "all";
    let marked: Vec<i64> = form.all("mark").filter_map(|i| i.parse().ok()).collect();
    if marked.is_empty() && !all { return go(&url(folder)) }
    if !form.yes("confirm") {
        let text = t(if marked.len() == 1 && !all { "Are you sure you want to delete this message?" } else { "Are you sure you want to delete these messages?" });
        let mut fields = vec![("op", if all { "all".to_owned() } else { "marked".into() })];
        if !all { fields.extend(marked.iter().map(|i| ("mark", i.to_string()))) }
        return b.confirm(text, url(folder), fields, url(folder)).await;
    }
    let list = serde_json::to_string(&marked).expect("numbers");
    sqlx::query!(
        "DELETE FROM private_messages WHERE CASE WHEN ?2 = 'outbox' THEN sender_id = ?1 AND box = 'inbox' AND unread ELSE owner_id = ?1 AND box = ?2 END
           AND (?3 OR id IN (SELECT value FROM json_each(?4)))", me, folder, all, list
    ).execute(b.db()).await?;
    go(&url(folder))
}

struct Message {
    id: i64, owner_id: i64, r#box: String, sender_id: Option<i64>, sender: String, receiver: String, subject: String, body: String,
    html: bool, bbcode: bool, smilies: bool, signature: bool, unread: bool, created_at: i64,
}
/// The message and the folder in which this member sees it.
async fn find(b: &Board, id: i64) -> Result<(Message, &'static str)> {
    let me = b.member().await?.id;
    let m = sqlx::query_as!(Message,
        r#"SELECT id, owner_id, box, sender_id, sender, receiver, subject, body, html, bbcode, smilies, signature, unread, created_at FROM private_messages
           WHERE id = ?1 AND (owner_id = ?2 OR sender_id = ?2 AND box = 'inbox' AND unread)"#, id, me
    ).fetch_optional(b.db()).await?;
    let Some(m) = m else { return Err(b.stop(StatusCode::NOT_FOUND, t("The message you requested does not exist")).await) };
    let folder = if m.owner_id != me { "outbox" } else { FOLDERS.iter().find(|f| f.0 == m.r#box).map_or("inbox", |f| f.0) };
    Ok((m, folder))
}

/// Removes the oldest messages above the size of a folder.
async fn shrink(tx: &mut Tx, owner: i64, folder: &str, size: i64) -> sqlx::Result<()> {
    sqlx::query!("DELETE FROM private_messages WHERE id IN (SELECT id FROM private_messages WHERE owner_id = ? AND box = ? ORDER BY id DESC LIMIT -1 OFFSET ?)", owner, folder, size)
        .execute(&mut **tx).await?;
    Ok(())
}

#[derive(Template)]
#[template(path = "private_messages/read.html")]
struct Read<'a> { b: &'a Board, nav: Nav<'a>, folder: &'a str, name: String, m: &'a Message, subject: String, when: String, body: String, contact: Option<crate::forums::Contact>, jump: String }

async fn read(ctx: Ctx, Path(id): Path<i64>) -> Result {
    let mut b = open(ctx).await?;
    let (m, folder) = find(&b, id).await?;
    if folder == "inbox" && m.unread {
        let mut tx = db::write(b.db()).await?;
        let first = sqlx::query!("UPDATE private_messages SET unread = 0, announced = 1 WHERE id = ? AND unread", id).execute(&mut *tx).await?.rows_affected() > 0;
        if first && let Some(sender) = m.sender_id {
            sqlx::query!(
                "INSERT INTO private_messages (owner_id, box, sender_id, receiver_id, sender, receiver, subject, body, html, bbcode, smilies, signature, unread, announced, created_at)
                 SELECT sender_id, 'sentbox', sender_id, receiver_id, sender, receiver, subject, body, html, bbcode, smilies, signature, 0, 1, created_at FROM private_messages WHERE id = ?", id
            ).execute(&mut *tx).await?;
            shrink(&mut tx, sender, "sentbox", limit(&b, "sentbox")).await?;
        }
        tx.commit().await?;
        b.unread = (b.unread - 1).max(0);
    }
    let writer = match m.sender_id { Some(id) => Member::load(b.db(), id).await?, None => None };
    let body = b.render(&m.body, m.html, m.bbcode, m.smilies) + &b.signature(m.signature, writer.as_ref().map_or("", |w| &w.signature));
    let contact = writer.map(|w| crate::forums::Contact::new(&b, &w.username, &w.email, w.show_email, &w.url, &w.icq, &w.aim, &w.yim, &w.msnm));
    let view = Read { nav: Nav { current: "" }, folder, name: title(folder), subject: b.censor(&m.subject), when: b.date(m.created_at), body, contact, jump: b.jump(None)?, m: &m, b: &b };
    b.page(&m.subject, view).await
}

async fn act(ctx: Ctx, Path(id): Path<i64>, form: Fields) -> Result {
    let b = open(ctx).await?;
    let (m, folder) = find(&b, id).await?;
    if form.get("op") == "save" && matches!(folder, "inbox" | "sentbox") {
        let mut tx = db::write(b.db()).await?;
        sqlx::query!("UPDATE private_messages SET box = 'savebox', unread = 0, announced = 1 WHERE id = ?", id).execute(&mut *tx).await?;
        shrink(&mut tx, m.owner_id, "savebox", limit(&b, "savebox")).await?;
        tx.commit().await?;
        return go(&url("savebox"));
    }
    // The question is asked by the folder.
    b.confirm(t("Are you sure you want to delete this message?"), url(folder), vec![("mark", id.to_string())], format!("/private-messages/{id}")).await
}

#[derive(Template)]
#[template(path = "private_messages/write.html")]
struct Write<'a> { b: &'a Board, nav: Nav<'a>, heading: String, action: String, to: &'a str, e: &'a Text, errors: Vec<String>, preview: Option<(String, String)>, rows: Vec<Vec<&'a Smiley>>, jump: String }

async fn form(b: &Board, heading: &str, action: String, to: &str, e: &Text, errors: Vec<String>, preview: bool) -> Result {
    let preview = preview.then(|| (b.censor(&e.subject), e.preview(b)));
    let view = Write { b, nav: Nav { current: "" }, heading: t(heading), action, to, e, errors, preview, rows: smiley_rows(b, 20), jump: b.jump(None)? };
    b.page(&t(heading), view).await
}
async fn may_send(b: &Board) -> Result<&Member> {
    let me = b.member().await?;
    if b.admin || sqlx::query_scalar!("SELECT allow_pm FROM users WHERE id = ?", me.id).fetch_one(b.db()).await? { return Ok(me) }
    Err(b.stop(StatusCode::FORBIDDEN, t("Sorry but the administrator has prevented you from sending private messages")).await)
}
const NEW: &str = "Send a new private message";
const REPLY: &str = "Reply to a private message";

async fn new(ctx: Ctx, Query(q): Q) -> Result {
    let b = open(ctx).await?;
    may_send(&b).await?;
    let mut e = Text::new(&b);
    let (quoted, reply) = (number(&q, "quote"), number(&q, "reply"));
    if quoted > 0 || reply > 0 {
        let (m, _) = find(&b, if quoted > 0 { quoted } else { reply }).await?;
        e.subject = again(&b.censor(&m.subject));
        if quoted > 0 { e.body = quote(&m.sender, &b.censor(&m.body)) }
        return form(&b, REPLY, "/private-messages/new".into(), &m.sender, &e, vec![], false).await;
    }
    form(&b, NEW, "/private-messages/new".into(), q.get("to").map_or("", |n| n), &e, vec![], false).await
}
async fn send_new(ctx: Ctx, f: Fields) -> Result { send(open(ctx).await?, None, f).await }

/// A message can be changed until it is read.
async fn unread_of_mine(b: &Board, id: i64) -> Result<Message> {
    may_send(b).await?;
    let (m, _) = find(b, id).await?;
    if m.sender_id == b.id() && m.unread { return Ok(m) }
    Err(b.stop(StatusCode::FORBIDDEN, t("Sorry but you can only edit your own posts")).await)
}
async fn edit(ctx: Ctx, Path(id): Path<i64>) -> Result {
    let b = open(ctx).await?;
    let m = unread_of_mine(&b, id).await?;
    let e = Text { subject: m.subject, body: m.body, html: m.html, bbcode: m.bbcode, smilies: m.smilies, signature: m.signature };
    form(&b, "Edit a private message", format!("/private-messages/{id}/edit"), &m.receiver, &e, vec![], false).await
}
async fn send_edit(ctx: Ctx, Path(id): Path<i64>, f: Fields) -> Result {
    let b = open(ctx).await?;
    let m = unread_of_mine(&b, id).await?;
    send(b, Some(m), f).await
}

async fn send(b: Board, old: Option<Message>, f: Fields) -> Result {
    let me = may_send(&b).await?;
    let e = Text::read(&f);
    let to = old.as_ref().map_or(f.get("username"), |m| &m.receiver).to_owned();
    let mut errors = vec![];
    if to.is_empty() { errors.push(t("You must specify a username to send this message")) }
    if e.subject.is_empty() { errors.push(t("You must specify a subject when posting a new topic")) }
    if e.body.is_empty() { errors.push(t("You must enter a message when posting")) }
    let receiver = Member::find(b.db(), &to).await?;
    if errors.is_empty() && receiver.is_none() { errors.push(t("Sorry but no such user exists")) }
    let preview = f.get("op") == "preview" && errors.is_empty();
    let receiver = match receiver { Some(r) if errors.is_empty() && !preview => r, _ => {
        let (heading, action) = match &old { Some(m) => ("Edit a private message", format!("/private-messages/{}/edit", m.id)), None => (NEW, "/private-messages/new".into()) };
        return form(&b, heading, action, &to, &e, errors, preview).await;
    } };
    let (now, since) = (now(), now() - b.ctx.settings.forum_flood);
    let mut tx = db::write(b.db()).await?;
    if let Some(m) = &old {
        // Read in the meantime: nothing changes any more.
        sqlx::query!("UPDATE private_messages SET subject = ?, body = ?, html = ?, bbcode = ?, smilies = ?, signature = ? WHERE id = ? AND unread",
            e.subject, e.body, e.html, e.bbcode, e.smilies, e.signature, m.id).execute(&mut *tx).await?;
        tx.commit().await?;
    } else {
        let soon = sqlx::query_scalar!(r#"SELECT EXISTS (SELECT 1 FROM private_messages WHERE sender_id = ? AND created_at > ? AND box <> 'sentbox') AS "e!: bool""#, me.id, since).fetch_one(&mut *tx).await?;
        if soon { drop(tx); return b.say(flood_text(), &[]).await }
        sqlx::query!(
            "INSERT INTO private_messages (owner_id, box, sender_id, receiver_id, sender, receiver, subject, body, html, bbcode, smilies, signature, unread, created_at)
             VALUES (?1, 'inbox', ?2, ?1, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 1, ?11)",
            receiver.id, me.id, me.username, receiver.username, e.subject, e.body, e.html, e.bbcode, e.smilies, e.signature, now
        ).execute(&mut *tx).await?;
        shrink(&mut tx, receiver.id, "inbox", limit(&b, "inbox")).await?;
        tx.commit().await?;
        if receiver.notify_pm {
            let (app, s) = (&b.ctx.app, &b.ctx.settings);
            let text = t("You have received a new private message on your account on \"{site}\" and you have requested that you be notified on this event. You can view your new message by clicking on the following link:\n\n{link}\n\nRemember that you can always choose not to be notified of new messages by changing the appropriate setting in your profile.")
                .replace("{site}", &s.site_name).replace("{link}", &format!("{}/private-messages", s.site_url.trim_end_matches('/')));
            app.mail(&receiver.email, t("New Private Message has arrived"), members::letter(app, &receiver.username, &text));
        }
    }
    b.say(t("Your message has been sent"), &[("Click %Here% to return to your Inbox", "/private-messages".into()), ("Click %Here% to return to the Index", "/forums".into())]).await
}

#[derive(Template)]
#[template(path = "private_messages/popup.html")]
struct Popup { member: bool, unread: i64 }
async fn popup(ctx: Ctx) -> Result {
    web::enter(&ctx, "Private_Messages").await?;
    let b = Board::load(ctx, "popup", None).await?;
    b.popup(&t("Private Messaging"), Popup { member: b.me.is_some(), unread: b.unread })
}
