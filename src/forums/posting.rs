//! Writing, editing and deleting posts.
use super::{Board, Forum, Q, bbcode::Smiley, number, refused_account, rights::{self, Act}, sync, topic::Topic};
use crate::{
    ctx::{Ctx, Fields}, db::{self, Tx, now}, error::Result, i18n::{filters, t}, members::{self, Activity, cut},
};
use askama::Template;
use axum::{Router, extract::{Path, Query}, http::StatusCode, routing::get};

pub const LONGEST: usize = 60_000;

pub fn router() -> Router {
    Router::new()
        .route("/forums/{id}/new", get(new).post(send_new))
        .route("/forums/topic/{id}/reply", get(reply).post(send_reply))
        .route("/forums/post/{id}/edit", get(edit).post(send_edit))
        .route("/forums/post/{id}/delete", get(ask_delete).post(delete))
}

/// The part of the form that posts and private messages share.
#[derive(Clone, Default)]
pub struct Text { pub subject: String, pub body: String, pub html: bool, pub bbcode: bool, pub smilies: bool, pub signature: bool }
impl Text {
    /// An empty form with the member's own settings.
    pub fn new(b: &Board) -> Self {
        match &b.me {
            Some(m) => Self { html: m.allow_html, bbcode: m.allow_bbcode, smilies: m.allow_smile, signature: m.attach_sig, ..Self::default() },
            None => Self { html: true, bbcode: true, smilies: true, ..Self::default() },
        }
    }
    pub fn read(form: &Fields) -> Self {
        Self {
            subject: cut(form.get("subject"), 60), body: cut(form.get("message"), LONGEST).replace("\r\n", "\n"),
            html: !form.has("disable_html"), bbcode: !form.has("disable_bbcode"), smilies: !form.has("disable_smilies"), signature: form.has("attach_sig"),
        }
    }
    pub fn preview(&self, b: &Board) -> String {
        b.render(&self.body, self.html, self.bbcode, self.smilies) + &b.signature(self.signature, b.me.as_ref().map_or("", |m| &m.signature))
    }
}
/// The smilies beside the text box: each picture once, 20 at most, in rows of four.
pub fn smiley_rows(b: &Board, most: usize) -> Vec<Vec<&Smiley>> {
    let mut seen: Vec<&Smiley> = vec![];
    if !b.ctx.settings.forum_smilies { return vec![] }
    for s in b.smilies() { if seen.len() < most && !seen.iter().any(|x| x.url == s.url) { seen.push(s) } }
    seen.chunks(if most > 20 { 8 } else { 4 }).map(<[_]>::to_vec).collect()
}
pub fn quote(name: &str, body: &str) -> String { format!("[quote=\"{}\"]{body}[/quote]\n", name.replace(['"', ']', '['], "")) }

enum Target<'a> { New(&'a Forum), Reply(&'a Forum, Topic), Edit(&'a Forum, Topic, Post) }
struct Post { id: i64, user_id: Option<i64> }

struct Draft { name: String, text: Text, notify: bool, kind: i64, question: String, options: Vec<(i64, String)>, extra: String, days: i64 }

#[derive(Template)]
#[template(path = "forums/posting.html")]
struct Form<'a> {
    b: &'a Board, f: &'a Forum, title: &'a str, action: String, d: Draft, e: &'a Text, errors: Vec<String>, preview: Option<(String, String)>, rows: Vec<Vec<&'a Smiley>>,
    guest: bool, member: bool, kinds: Vec<(i64, &'static str)>, poll: bool, may_delete: bool, has_poll: bool, review: Vec<(String, String, String, String)>, jump: String, word: &'static str,
}

impl<'a> Target<'a> {
    fn forum(&self) -> &'a Forum { match self { Self::New(f) | Self::Reply(f, _) | Self::Edit(f, ..) => f } }
    /// Title, sort of topic and poll belong to the first post.
    fn starts_topic(&self) -> bool { match self { Self::New(_) => true, Self::Reply(..) => false, Self::Edit(_, t, p) => t.first_post == p.id } }

    /// The kinds of topic the writer may choose from.
    fn kinds(&self, b: &Board) -> Vec<(i64, &'static str)> {
        let f = self.forum();
        let mut kinds = vec![(0, "Normal")];
        if self.starts_topic() {
            if b.may(f, Act::Sticky) { kinds.push((1, "Sticky")) }
            if b.may(f, Act::Announce) { kinds.push((2, "Announcement")) }
        }
        kinds
    }
    /// A poll can be changed until the first vote; moderators always can.
    async fn may_poll(&self, b: &Board) -> Result<bool> {
        let f = self.forum();
        if !self.starts_topic() || !b.may(f, Act::Poll) { return Ok(false) }
        let Self::Edit(_, topic, _) = self else { return Ok(true) };
        Ok(b.moderates(f) || !sqlx::query_scalar!(r#"SELECT EXISTS (SELECT 1 FROM forum_poll_votes WHERE topic_id = ?) AS "e!: bool""#, topic.id).fetch_one(b.db()).await?)
    }

    async fn show(&self, b: &Board, d: Draft, errors: Vec<String>, preview: bool) -> Result {
        let f = self.forum();
        let (title, action) = match self {
            Self::New(f) => (t("Post a new topic"), format!("/forums/{}/new", f.id)),
            Self::Reply(_, topic) => (t("Post a reply"), format!("/forums/topic/{}/reply", topic.id)),
            Self::Edit(_, _, p) => (t("Edit post"), format!("/forums/post/{}/edit", p.id)),
        };
        let mut review = vec![];
        if let Self::Reply(_, topic) = self {
            let size = b.ctx.settings.forum_posts;
            let posts = sqlx::query!(
                r#"SELECT COALESCE(u.username, p.name) AS "name!", p.subject, p.body, p.html, p.bbcode, p.smilies, p.created_at FROM forum_posts p LEFT JOIN users u ON u.id = p.user_id
                   WHERE topic_id = ? ORDER BY p.id DESC LIMIT ?"#, topic.id, size
            ).fetch_all(b.db()).await?;
            review = posts.into_iter().map(|p| (if p.name.is_empty() { t("Guest") } else { p.name }, b.date(p.created_at), b.censor(&p.subject), b.render(&p.body, p.html, p.bbcode, p.smilies))).collect();
        }
        let preview = preview.then(|| (b.censor(&d.text.subject), d.text.preview(b)));
        let has_poll = matches!(self, Self::Edit(_, t, _) if t.poll);
        let text = d.text.clone();
        let form = Form {
            b, f, title: &title, action, e: &text, d, errors, preview, rows: smiley_rows(b, 20), guest: b.me.is_none() && !matches!(self, Self::Edit(..)), member: b.me.is_some(),
            kinds: self.kinds(b), poll: self.may_poll(b).await?, may_delete: matches!(self, Self::Edit(_, t, p) if b.moderates(f) || t.last_post == p.id && b.may(f, Act::Delete)),
            has_poll, review, jump: b.jump(Some(f.id))?, word: "post",
        };
        b.page(&title, form).await
    }

    async fn send(self, b: &Board, form: Fields) -> Result {
        if form.has_trap() { return super::go("/forums") }
        let f = self.forum();
        let (op, most) = (form.get("op"), b.ctx.settings.forum_poll_options);
        let mut d = Draft {
            name: cut(form.get("username"), 25), text: Text::read(&form), notify: form.has("notify"), kind: form.int("topictype"), question: cut(form.get("poll_title"), 255),
            options: form.all("poll_option_id").map(|i| i.parse().unwrap_or(0)).zip(form.all("poll_option_text").map(|o| cut(o.trim(), 255))).filter(|o| !o.1.is_empty()).collect(),
            extra: cut(form.get("add_poll_option_text"), 255), days: form.int("poll_length").clamp(0, 9999),
        };
        let (starts, poll) = (self.starts_topic(), self.may_poll(b).await?);
        if let Some(n) = op.strip_prefix("drop-").and_then(|n| n.parse::<usize>().ok()) {
            if n < d.options.len() { d.options.remove(n); }
            return self.show(b, d, vec![], false).await;
        }
        if !d.extra.is_empty() && matches!(op, "add" | "post" | "") { let extra = std::mem::take(&mut d.extra); d.options.push((0, extra)) }
        let mut errors = vec![];
        if !self.kinds(b).iter().any(|k| k.0 == d.kind) { d.kind = 0 }
        if poll && d.options.len() as i64 > most { errors.push(t("You have tried to enter too many poll options")) }
        if matches!(op, "add" | "update") { return self.show(b, d, errors, false).await }
        if starts && d.text.subject.is_empty() { errors.push(t("You must specify a subject when posting a new topic")) }
        if d.text.body.is_empty() { errors.push(t("You must enter a message when posting")) }
        let wants_poll = poll && !form.has("poll_delete") && !(d.question.is_empty() && d.options.is_empty());
        if wants_poll && d.question.is_empty() { errors.push(t("You must enter a title for your poll")) }
        if wants_poll && d.options.len() < 2 { errors.push(t("You must enter at least two poll options")) }
        if b.me.is_none() && !matches!(self, Self::Edit(..)) && !d.name.is_empty() {
            let taken = sqlx::query_scalar!(r#"SELECT EXISTS (SELECT 1 FROM users WHERE username = ?) AS "e!: bool""#, d.name).fetch_one(b.db()).await?;
            if taken || refused_account(b.db(), &d.name, "").await?.is_some() { errors.push(t("Sorry, this username has already been taken")) }
        }
        if op == "preview" || !errors.is_empty() {
            let preview = op == "preview" && errors.is_empty();
            return self.show(b, d, errors, preview).await;
        }

        let (db, now, me) = (b.db(), now(), b.id());
        let x = &d.text;
        let mut tx = db::write(db).await?;
        if !matches!(self, Self::Edit(..)) && flooding(&mut tx, b).await? {
            drop(tx);
            return b.say(flood_text(), &[]).await;
        }
        let topic = match &self {
            Self::New(f) => sqlx::query!("INSERT INTO forum_topics (forum_id, title, kind) VALUES (?, ?, ?)", f.id, x.subject, d.kind).execute(&mut *tx).await?.last_insert_rowid(),
            Self::Reply(_, topic) | Self::Edit(_, topic, _) => topic.id,
        };
        let post = if let Self::Edit(_, topic, p) = &self {
            // Moderators' changes and those nobody could have answered yet are not mentioned.
            let count = p.user_id == me && topic.last_post != p.id;
            sqlx::query!(
                "UPDATE forum_posts SET subject = ?, body = ?, html = ?, bbcode = ?, smilies = ?, signature = ?, edits = edits + ?, edited_at = CASE WHEN ? THEN ? ELSE edited_at END WHERE id = ?",
                x.subject, x.body, x.html, x.bbcode, x.smilies, x.signature, count, count, now, p.id
            ).execute(&mut *tx).await?;
            if starts { sqlx::query!("UPDATE forum_topics SET title = ? WHERE id = ? OR moved_to = ?", x.subject, topic.id, topic.id).execute(&mut *tx).await?; }
            // Who may not choose this kind did not get it on the form and does not change it.
            if starts && (d.kind != topic.kind) && self.kinds(b).iter().any(|k| k.0 == topic.kind) {
                sqlx::query!("UPDATE forum_topics SET kind = ? WHERE id = ?", d.kind, topic.id).execute(&mut *tx).await?;
            }
            p.id
        } else {
            let signature = x.signature && me.is_some();
            sqlx::query!(
                "INSERT INTO forum_posts (topic_id, user_id, name, ip, subject, body, html, bbcode, smilies, signature, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                topic, me, d.name, b.ctx.ip, x.subject, x.body, x.html, x.bbcode, x.smilies, signature, now
            ).execute(&mut *tx).await?.last_insert_rowid()
        };
        if poll { save_poll(&mut tx, topic, &d, wants_poll, now).await? }
        if let Some(me) = me && !matches!(&self, Self::Edit(_, _, p) if p.user_id != Some(me)) {
            if d.notify { sqlx::query!("INSERT INTO forum_watches (topic_id, user_id) VALUES (?, ?) ON CONFLICT DO NOTHING", topic, me).execute(&mut *tx).await?; }
            else { sqlx::query!("DELETE FROM forum_watches WHERE topic_id = ? AND user_id = ?", topic, me).execute(&mut *tx).await?; }
        }
        sync(&mut tx, topic).await?;
        tx.commit().await?;
        match &self {
            Self::New(_) => members::award(&b.ctx, Activity::ForumTopic).await?,
            Self::Reply(f, old) => { members::award(&b.ctx, Activity::ForumReply).await?; tell_watchers(b, f, topic, &old.title).await? }
            Self::Edit(..) => {}
        }
        b.say(t("Your message has been entered successfully"), &[
            ("Click %Here% to view your message", format!("/forums/post/{post}")), ("Click %Here% to return to the forum", format!("/forums/{}", f.id)),
        ]).await
    }
}

pub fn flood_text() -> String { t("You cannot make another post so soon after your last, please try again in a short while") }
/// Did this visitor write only a moment ago?
async fn flooding(tx: &mut Tx, b: &Board) -> Result<bool> {
    let (me, since) = (b.id(), now() - b.ctx.settings.forum_flood);
    Ok(sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM forum_posts WHERE user_id = ?1 AND created_at > ?2) OR ?1 IS NULL AND EXISTS (SELECT 1 FROM forum_posts WHERE user_id IS NULL AND ip = ?3 AND created_at > ?2) AS "e!: bool""#,
        me, since, b.ctx.ip
    ).fetch_one(&mut **tx).await?)
}

/// Options that stay keep their votes.
async fn save_poll(tx: &mut Tx, topic: i64, d: &Draft, wanted: bool, now: i64) -> Result<()> {
    if !wanted {
        sqlx::query!("DELETE FROM forum_polls WHERE topic_id = ?", topic).execute(&mut **tx).await?;
        return Ok(());
    }
    sqlx::query!("INSERT INTO forum_polls (topic_id, question, started, days) VALUES (?, ?, ?, ?) ON CONFLICT (topic_id) DO UPDATE SET question = excluded.question, days = excluded.days",
        topic, d.question, now, d.days).execute(&mut **tx).await?;
    let keep = serde_json::to_string(&d.options.iter().map(|o| o.0).collect::<Vec<_>>()).expect("numbers");
    sqlx::query!("DELETE FROM forum_poll_options WHERE topic_id = ? AND id NOT IN (SELECT value FROM json_each(?))", topic, keep).execute(&mut **tx).await?;
    for (id, text) in &d.options {
        if sqlx::query!("UPDATE forum_poll_options SET text = ? WHERE id = ? AND topic_id = ?", text, id, topic).execute(&mut **tx).await?.rows_affected() == 0 {
            sqlx::query!("INSERT INTO forum_poll_options (topic_id, text) VALUES (?, ?)", topic, text).execute(&mut **tx).await?;
        }
    }
    Ok(())
}

/// One mail per member until they come back, and only while they may still read the forum.
async fn tell_watchers(b: &Board, f: &Forum, topic: i64, title: &str) -> Result<()> {
    let (db, me) = (b.db(), b.id().unwrap_or(0));
    let list = sqlx::query!(
        r#"SELECT u.id, u.username, u.email, EXISTS (SELECT 1 FROM admins a WHERE a.user_id = u.id AND (a.is_super OR EXISTS (SELECT 1 FROM admin_modules m WHERE m.user_id = u.id AND m.module = 'Forums'))) AS "admin!: bool"
           FROM forum_watches w JOIN users u ON u.id = w.user_id
           WHERE w.topic_id = ? AND NOT w.mailed AND u.id <> ? AND NOT EXISTS (SELECT 1 FROM forum_bans WHERE user_id = u.id)"#, topic, me
    ).fetch_all(db).await?;
    let site = &b.ctx.settings;
    for u in list {
        let access = rights::of_member(db, u.id).await?.get(&f.id).copied().unwrap_or_default();
        if !rights::allows(&f.levels, Act::View, true, access, u.admin) || !rights::allows(&f.levels, Act::Read, true, access, u.admin) { continue }
        sqlx::query!("UPDATE forum_watches SET mailed = 1 WHERE topic_id = ? AND user_id = ?", topic, u.id).execute(db).await?;
        let text = t("You are receiving this email because you are watching the topic, \"{topic}\" at {site}. This topic has received a reply since your last visit. You can use the following link to view the replies made, no more notifications will be sent until you visit the topic.\n\n{link}\n\nIf you no longer wish to watch this topic you can click the \"Stop watching this topic\" link found at the bottom of the topic above.")
            .replace("{topic}", title).replace("{site}", &site.site_name).replace("{link}", &format!("{}/forums/topic/{topic}/unread", site.site_url.trim_end_matches('/')));
        b.ctx.app.mail(&u.email, format!("{} - {title}", t("Topic Reply Notification")), members::letter(&b.ctx.app, &u.username, &text));
    }
    Ok(())
}

async fn draft(b: &Board, topic: Option<i64>) -> Result<Draft> {
    let mut notify = b.me.as_ref().is_some_and(|m| m.notify_reply);
    if let (Some(topic), Some(me), false) = (topic, b.id(), notify) {
        notify = sqlx::query_scalar!(r#"SELECT EXISTS (SELECT 1 FROM forum_watches WHERE topic_id = ? AND user_id = ?) AS "e!: bool""#, topic, me).fetch_one(b.db()).await?;
    }
    Ok(Draft { name: String::new(), text: Text::new(b), notify, kind: 0, question: String::new(), options: vec![], extra: String::new(), days: 0 })
}

async fn unlocked(b: &Board, f: &Forum, topic: Option<&Topic>) -> Result<()> {
    if b.moderates(f) { return Ok(()) }
    let text = if f.locked { "This forum is locked you cannot post, reply to or edit topics" }
        else if topic.is_some_and(|t| t.locked) { "This topic is locked you cannot edit posts or make replies" } else { return Ok(()) };
    Err(b.stop(StatusCode::FORBIDDEN, t(text)).await)
}

async fn target_new(b: &Board, id: i64) -> Result<Target<'_>> {
    let f = b.forum(id).await?;
    b.need(f, Act::Post).await?;
    unlocked(b, f, None).await?;
    Ok(Target::New(f))
}
async fn new(ctx: Ctx, Path(id): Path<i64>) -> Result {
    let b = Board::open(ctx, "posting", Some(id)).await?;
    target_new(&b, id).await?.show(&b, draft(&b, None).await?, vec![], false).await
}
async fn send_new(ctx: Ctx, Path(id): Path<i64>, form: Fields) -> Result {
    let b = Board::open(ctx, "posting", Some(id)).await?;
    target_new(&b, id).await?.send(&b, form).await
}

async fn target_reply(b: &Board, id: i64) -> Result<Target<'_>> {
    let (topic, f) = b.topic(id).await?;
    b.need(f, Act::Reply).await?;
    unlocked(b, f, Some(&topic)).await?;
    Ok(Target::Reply(f, topic))
}
async fn reply(ctx: Ctx, Path(id): Path<i64>, Query(q): Q) -> Result {
    let b = Board::open(ctx, "posting", None).await?;
    let target = target_reply(&b, id).await?;
    let mut d = draft(&b, Some(id)).await?;
    let quoted = number(&q, "quote");
    if quoted > 0 && let Some(p) = sqlx::query!(
        r#"SELECT COALESCE(u.username, p.name) AS "name!", p.subject, p.body FROM forum_posts p LEFT JOIN users u ON u.id = p.user_id WHERE p.id = ? AND topic_id = ?"#, quoted, id
    ).fetch_optional(b.db()).await? {
        d.text.body = quote(if p.name.is_empty() { "Guest" } else { &p.name }, &b.censor(&p.body));
        if !p.subject.is_empty() { d.text.subject = again(&b.censor(&p.subject)) }
    }
    target.show(&b, d, vec![], false).await
}
/// "Re: " once.
pub fn again(subject: &str) -> String { if subject.starts_with("Re: ") { subject.into() } else { cut(&format!("Re: {subject}"), 60) } }
async fn send_reply(ctx: Ctx, Path(id): Path<i64>, form: Fields) -> Result {
    let b = Board::open(ctx, "posting", None).await?;
    target_reply(&b, id).await?.send(&b, form).await
}

/// The post, if the visitor may change it with this right.
async fn target_edit(b: &Board, id: i64, act: Act) -> Result<Target<'_>> {
    let (topic, f) = b.topic_of(id).await?;
    let post = sqlx::query_as!(Post, "SELECT id, user_id FROM forum_posts WHERE id = ?", id)
        .fetch_one(b.db()).await?;
    if !b.moderates(f) {
        let me = b.member().await?.id;
        b.need(f, act).await?;
        if post.user_id != Some(me) {
            return Err(b.stop(StatusCode::FORBIDDEN, t(if act == Act::Delete { "Sorry but you can only delete your own posts" } else { "Sorry but you can only edit your own posts" })).await);
        }
        unlocked(b, f, Some(&topic)).await?;
        if act == Act::Delete && topic.last_post != id { return Err(b.stop(StatusCode::FORBIDDEN, t("Sorry but you may not delete posts that have been replied to")).await) }
    }
    Ok(Target::Edit(f, topic, post))
}
async fn edit(ctx: Ctx, Path(id): Path<i64>) -> Result {
    let b = Board::open(ctx, "posting", None).await?;
    let target = target_edit(&b, id, Act::Edit).await?;
    let Target::Edit(_, topic, _) = &target else { unreachable!() };
    let mut d = draft(&b, Some(topic.id)).await?;
    let p = sqlx::query!("SELECT subject, body, html, bbcode, smilies, signature FROM forum_posts WHERE id = ?", id).fetch_one(b.db()).await?;
    d.text = Text { subject: p.subject, body: p.body, html: p.html, bbcode: p.bbcode, smilies: p.smilies, signature: p.signature };
    d.kind = topic.kind;
    if topic.poll && target.starts_topic() {
        let poll = sqlx::query!("SELECT question, days FROM forum_polls WHERE topic_id = ?", topic.id).fetch_one(b.db()).await?;
        (d.question, d.days) = (poll.question, poll.days);
        d.options = sqlx::query!("SELECT id, text FROM forum_poll_options WHERE topic_id = ? ORDER BY id", topic.id).fetch_all(b.db()).await?.into_iter().map(|o| (o.id, o.text)).collect();
    }
    target.show(&b, d, vec![], false).await
}
async fn send_edit(ctx: Ctx, Path(id): Path<i64>, form: Fields) -> Result {
    if form.has("delete") { return super::go(&format!("/forums/post/{id}/delete")) }
    let b = Board::open(ctx, "posting", None).await?;
    target_edit(&b, id, Act::Edit).await?.send(&b, form).await
}

async fn ask_delete(ctx: Ctx, Path(id): Path<i64>) -> Result {
    let b = Board::open(ctx, "posting", None).await?;
    target_edit(&b, id, Act::Delete).await?;
    b.confirm(t("Are you sure you want to delete this post?"), format!("/forums/post/{id}/delete"), vec![], format!("/forums/post/{id}")).await
}
async fn delete(ctx: Ctx, Path(id): Path<i64>) -> Result {
    let b = Board::open(ctx, "posting", None).await?;
    let Target::Edit(f, topic, _) = target_edit(&b, id, Act::Delete).await? else { unreachable!() };
    let mut tx = db::write(b.db()).await?;
    // Somebody may have answered since the page was opened.
    let last = sqlx::query_scalar!(r#"SELECT MAX(id) AS "id: i64" FROM forum_posts WHERE topic_id = ?"#, topic.id).fetch_one(&mut *tx).await?;
    if !b.moderates(f) && last != Some(id) {
        drop(tx);
        return Err(b.stop(StatusCode::FORBIDDEN, t("Sorry but you may not delete posts that have been replied to")).await);
    }
    sqlx::query!("DELETE FROM forum_posts WHERE id = ?", id).execute(&mut *tx).await?;
    sync(&mut tx, topic.id).await?;
    let left = sqlx::query_scalar!(r#"SELECT EXISTS (SELECT 1 FROM forum_topics WHERE id = ?) AS "e!: bool""#, topic.id).fetch_one(&mut *tx).await?;
    tx.commit().await?;
    let mut links = vec![("Click %Here% to return to the forum", format!("/forums/{}", f.id))];
    if left { links.insert(0, ("Click %Here% to return to the topic", format!("/forums/topic/{}", topic.id))) }
    b.say(t("Your message has been deleted successfully"), &links).await
}
