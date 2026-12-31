//! Reading a topic, voting, watching.
use super::{Board, Forum, PERIODS, Q, bbcode::esc, go, page, page_count, page_of, pages, period, profile, rank_of, ranks, rights::{self, Act}};
use crate::{ctx::{Ctx, Fields}, db::{self, now}, error::Result, i18n::{filters, t}, members::avatar_url, web::path_part};
use askama::Template;
use axum::{Router, extract::{Path, Query}, http::StatusCode, routing::{get, post}};

pub fn router() -> Router {
    Router::new()
        .route("/forums/topic/{id}", get(view))
        .route("/forums/topic/{id}/unread", get(unread))
        .route("/forums/topic/{id}/next", get(async |c: Ctx, id: Path<i64>| beside(c, id.0, true).await))
        .route("/forums/topic/{id}/previous", get(async |c: Ctx, id: Path<i64>| beside(c, id.0, false).await))
        .route("/forums/topic/{id}/vote", post(vote))
        .route("/forums/topic/{id}/watch", post(watch))
        .route("/forums/post/{id}", get(to_post))
}

pub struct Topic { pub id: i64, pub forum_id: i64, pub title: String, pub kind: i64, pub locked: bool, pub first_post: i64, pub last_post: i64, pub last_at: i64, pub poll: bool }

impl Board {
    /// A topic the visitor may read, and its forum. Signs to moved topics are not topics.
    pub async fn topic(&self, id: i64) -> Result<(Topic, &Forum)> {
        let found = sqlx::query_as!(Topic,
            r#"SELECT id, forum_id, title, kind, locked, COALESCE(first_post, 0) AS "first_post!: i64", COALESCE(last_post, 0) AS "last_post!: i64", last_at,
                 EXISTS (SELECT 1 FROM forum_polls WHERE topic_id = t.id) AS "poll!: bool"
               FROM forum_topics t WHERE id = ? AND moved_to IS NULL"#, id
        ).fetch_optional(self.db()).await?;
        if let Some(topic) = found && let Some(f) = self.forums.iter().find(|f| f.id == topic.forum_id && self.may(f, Act::View)) {
            self.need(f, Act::Read).await?;
            return Ok((topic, f));
        }
        Err(self.stop(StatusCode::NOT_FOUND, t("The topic or post you requested does not exist")).await)
    }
    pub async fn topic_of(&self, post: i64) -> Result<(Topic, &Forum)> {
        let id = sqlx::query_scalar!("SELECT topic_id FROM forum_posts WHERE id = ?", post).fetch_optional(self.db()).await?;
        self.topic(id.unwrap_or(0)).await
    }
}

/// What stands beside a post or private message about its writer.
pub struct Contact { pub icons: Vec<(String, &'static str, &'static str)> }
impl Contact {
    #[allow(clippy::too_many_arguments)]
    pub fn new(b: &Board, name: &str, email: &str, show_email: bool, url: &str, icq: &str, aim: &str, yim: &str, msnm: &str) -> Self {
        let page = profile(name);
        let mut icons = vec![(page.clone(), "icon_profile.gif", "View users profile"), (format!("/private-messages/new?to={}", path_part(name)), "icon_pm.gif", "Send private message")];
        if show_email || b.admin {
            let to = if b.ctx.settings.forum_email { format!("/forums/email/{}", path_part(name)) } else { format!("mailto:{email}") };
            icons.push((to, "icon_email.gif", "Send email to user"));
        }
        if !url.is_empty() { icons.push((url.into(), "icon_www.gif", "Visit posters website")) }
        for (value, icon, alt) in [(icq, "icon_icq_add.gif", "ICQ Number"), (aim, "icon_aim.gif", "AIM Address"), (yim, "icon_yim.gif", "Yahoo Messenger"), (msnm, "icon_msnm.gif", "MSN Messenger")] {
            if !value.is_empty() { icons.push((page.clone(), icon, alt)) }
        }
        Self { icons }
    }
}

struct PostView {
    id: i64, writer: String, rank: Option<(String, String)>, avatar: Option<String>, joined: Option<String>, posts: i64, location: String, when: String, subject: String,
    body: String, edited: Option<String>, contact: Option<Contact>, quote: bool, edit: bool, delete: bool,
}
struct PollView { question: String, options: Vec<(i64, String, i64, i64)>, total: i64, form: bool }

const ORDERS: [(&str, &str); 2] = [("asc", "Oldest First"), ("desc", "Newest First")];
#[derive(Template)]
#[template(path = "forums/viewtopic.html")]
struct View<'a> {
    b: &'a Board, f: &'a Forum, topic: &'a Topic, title: String, posts: Vec<PostView>, poll: Option<PollView>, days: i64, order: &'a str, pages: String, page_of: String,
    rights: String, jump: String, moderator: bool, watching: bool,
}

async fn view(ctx: Ctx, Path(id): Path<i64>, Query(q): Q) -> Result {
    // The sign left behind leads to the topic.
    if let Some(to) = sqlx::query_scalar!(r#"SELECT moved_to AS "id!" FROM forum_topics WHERE id = ? AND moved_to IS NOT NULL"#, id).fetch_optional(&ctx.app.db).await? {
        return go(&format!("/forums/topic/{to}"));
    }
    let forum = sqlx::query_scalar!("SELECT forum_id FROM forum_topics WHERE id = ?", id).fetch_optional(&ctx.app.db).await?;
    let b = Board::open(ctx, "forum", forum).await?;
    let (topic, f) = b.topic(id).await?;
    let (db, now, s) = (b.db(), now(), &b.ctx.settings);
    let moderator = b.moderates(f);
    let (days, since) = period(&q);
    let order = if q.get("order").is_some_and(|o| o == "desc") { "desc" } else { "asc" };
    let size = s.forum_posts;
    let total = sqlx::query_scalar!(r#"SELECT COUNT(*) AS "n!: i64" FROM forum_posts WHERE topic_id = ? AND created_at >= ?"#, id, since).fetch_one(db).await?;
    let page = page(&q, total, size);
    let (skip, desc) = ((page - 1) * size, order == "desc");
    let rows = sqlx::query!(
        r#"SELECT p.id AS "id!", p.user_id, COALESCE(u.username, p.name) AS "name!: String", p.subject, p.body, p.html, p.bbcode, p.smilies, p.signature, p.created_at, p.edited_at, p.edits,
             u.created_at AS "joined?", u.rank_id AS "rank_id?", u.avatar AS "avatar?", COALESCE(u.location, '') AS "location!: String", COALESCE(u.signature, '') AS "sig!: String",
             COALESCE(u.email, '') AS "email!: String", COALESCE(u.show_email, 0) AS "show_email!: bool", COALESCE(u.url, '') AS "url!: String", COALESCE(u.icq, '') AS "icq!: String",
             COALESCE(u.aim, '') AS "aim!: String", COALESCE(u.yim, '') AS "yim!: String", COALESCE(u.msnm, '') AS "msnm!: String",
             (SELECT COUNT(*) FROM forum_posts x WHERE x.user_id = u.id) AS "posts!: i64"
           FROM forum_posts p LEFT JOIN users u ON u.id = p.user_id WHERE p.topic_id = ?1 AND p.created_at >= ?2
           ORDER BY CASE WHEN ?3 THEN -p.id ELSE p.id END LIMIT ?4 OFFSET ?5"#, id, since, desc, size, skip
    ).fetch_all(db).await?;
    let ranks = ranks(db).await?;
    let closed = (topic.locked || f.locked) && !moderator;
    let posts = rows.into_iter().map(|p| {
        let own = b.id().is_some() && b.id() == p.user_id;
        PostView {
            rank: p.joined.and_then(|_| rank_of(&ranks, p.rank_id, p.posts)).map(|r| (r.title.clone(), r.url())),
            avatar: p.avatar.as_ref().filter(|a| !a.is_empty() && *a != "blank.gif").map(|a| avatar_url(p.user_id.unwrap_or(0), a)),
            joined: p.joined.map(|j| crate::text::short_date(j, "%d/%m/%Y")), posts: p.posts, location: b.censor(&p.location), when: b.date(p.created_at), subject: b.censor(&p.subject),
            body: b.render(&p.body, p.html, p.bbcode, p.smilies) + &b.signature(p.signature, &p.sig),
            edited: p.edited_at.filter(|_| p.edits > 0).map(|at| {
                t(if p.edits == 1 { "Last edited by {name} on {date}, edited {n} time in total" } else { "Last edited by {name} on {date}, edited {n} times in total" })
                    .replace("{name}", &p.name).replace("{date}", &b.date(at)).replace("{n}", &p.edits.to_string())
            }),
            contact: p.joined.map(|_| Contact::new(&b, &p.name, &p.email, p.show_email, &p.url, &p.icq, &p.aim, &p.yim, &p.msnm)),
            quote: !closed, edit: moderator || own && !closed && b.may(f, Act::Edit), delete: moderator || own && !closed && p.id == topic.last_post && b.may(f, Act::Delete),
            id: p.id, writer: esc(if p.name.is_empty() { "Guest" } else { &p.name }),
        }
    }).collect();
    let poll = if topic.poll { Some(poll(&b, f, &topic, q.contains_key("results")).await?) } else { None };
    sqlx::query!("UPDATE forum_topics SET views = views + 1 WHERE id = ?", id).execute(db).await?;
    let mut watching = false;
    if let Some(me) = b.id() {
        sqlx::query!("INSERT INTO forum_reads (user_id, topic_id, read_at) VALUES (?, ?, ?) ON CONFLICT (user_id, topic_id) DO UPDATE SET read_at = excluded.read_at", me, id, now)
            .execute(db).await?;
        watching = sqlx::query!("UPDATE forum_watches SET mailed = 0 WHERE user_id = ? AND topic_id = ?", me, id).execute(db).await?.rows_affected() > 0;
    }
    let mut url = format!("/forums/topic/{id}?");
    if days > 0 { url += &format!("days={days}&") }
    if desc { url += "order=desc&" }
    let title = b.censor(&topic.title);
    let page = View {
        title: title.clone(), posts, poll, days, order, pages: pages(total, size, page, &format!("{url}page=")), page_of: page_of(total, size, page), rights: rights::list(&b, f),
        jump: b.jump(Some(f.id))?, moderator, watching, b: &b, f, topic: &topic,
    };
    b.page(&title, page).await
}

async fn poll(b: &Board, f: &Forum, topic: &Topic, results: bool) -> Result<PollView> {
    let (db, now, voter) = (b.db(), now(), b.ctx.visitor());
    let p = sqlx::query!(
        r#"SELECT question, days > 0 AND started + days * 86400 <= ?1 AS "over!: bool", EXISTS (SELECT 1 FROM forum_poll_votes v WHERE v.topic_id = p.topic_id AND voter = ?2) AS "voted!: bool"
           FROM forum_polls p WHERE topic_id = ?3"#, now, voter, topic.id
    ).fetch_one(db).await?;
    let options = sqlx::query!("SELECT id, text, votes FROM forum_poll_options WHERE topic_id = ? ORDER BY id", topic.id).fetch_all(db).await?;
    let total: i64 = options.iter().map(|o| o.votes).sum();
    Ok(PollView {
        question: b.censor(&p.question), total, form: !(results || p.over || p.voted || topic.locked || !b.may(f, Act::Vote)),
        options: options.into_iter().map(|o| (o.id, b.censor(&o.text), o.votes, (o.votes * 200 + total) / (2 * total).max(1))).collect(),
    })
}

/// Opens the page of the topic that has this post.
async fn to_post(ctx: Ctx, Path(id): Path<i64>) -> Result {
    let b = Board::open(ctx, "forum", None).await?;
    let (topic, _) = b.topic_of(id).await?;
    let nth = sqlx::query_scalar!(r#"SELECT COUNT(*) AS "n!: i64" FROM forum_posts WHERE topic_id = ? AND id <= ?"#, topic.id, id).fetch_one(b.db()).await?;
    let page = page_count(nth, b.ctx.settings.forum_posts);
    go(&format!("/forums/topic/{}{}#p{id}", topic.id, if page > 1 { format!("?page={page}") } else { String::new() }))
}
/// The first post this member has not read.
async fn unread(ctx: Ctx, Path(id): Path<i64>) -> Result {
    let b = Board::open(ctx, "forum", None).await?;
    let (topic, _) = b.topic(id).await?;
    let me = b.id();
    let post = sqlx::query_scalar!(
        r#"SELECT id FROM forum_posts WHERE topic_id = ?1 AND created_at > max(?3, COALESCE((SELECT read_at FROM forum_reads WHERE topic_id = ?1 AND user_id = ?2), 0),
             COALESCE((SELECT read_at FROM forum_marks WHERE forum_id = ?4 AND user_id = ?2), 0)) ORDER BY id LIMIT 1"#, id, me, b.read_to, topic.forum_id
    ).fetch_optional(b.db()).await?;
    go(&format!("/forums/post/{}", post.unwrap_or(topic.last_post)))
}
/// The next newer or older topic of the forum.
async fn beside(ctx: Ctx, id: i64, newer: bool) -> Result {
    let b = Board::open(ctx, "forum", None).await?;
    let (topic, f) = b.topic(id).await?;
    let found = sqlx::query_scalar!(
        "SELECT id FROM forum_topics WHERE forum_id = ?1 AND moved_to IS NULL AND CASE WHEN ?4 THEN (last_at, id) > (?2, ?3) ELSE (last_at, id) < (?2, ?3) END
         ORDER BY CASE WHEN ?4 THEN last_at ELSE -last_at END, CASE WHEN ?4 THEN id ELSE -id END LIMIT 1", f.id, topic.last_at, id, newer
    ).fetch_optional(b.db()).await?;
    match found {
        Some(id) => go(&format!("/forums/topic/{id}")),
        None => b.say(t(if newer { "There are no newer topics in this forum" } else { "There are no older topics in this forum" }), &[]).await,
    }
}

async fn vote(ctx: Ctx, Path(id): Path<i64>, form: Fields) -> Result {
    let b = Board::open(ctx, "forum", None).await?;
    let (topic, f) = b.topic(id).await?;
    b.need(f, Act::Vote).await?;
    let back = [("Click %Here% to view your message", format!("/forums/topic/{id}"))];
    if (topic.locked || f.locked) && !b.moderates(f) { return b.say(t("This topic is locked you cannot edit posts or make replies"), &back).await }
    let (option, voter, now) = (form.int("vote_id"), b.ctx.visitor(), now());
    let mut tx = db::write(b.db()).await?;
    let open = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM forum_poll_options o JOIN forum_polls p ON p.topic_id = o.topic_id WHERE o.id = ? AND o.topic_id = ? AND (p.days = 0 OR p.started + p.days * 86400 > ?)) AS "e!: bool""#,
        option, id, now
    ).fetch_one(&mut *tx).await?;
    if !open { drop(tx); return b.say(t("You must specify an option when voting"), &back).await }
    if sqlx::query!("INSERT INTO forum_poll_votes (topic_id, voter) VALUES (?, ?) ON CONFLICT DO NOTHING", id, voter).execute(&mut *tx).await?.rows_affected() == 0 {
        drop(tx);
        return b.say(t("You have already voted in this poll"), &back).await;
    }
    sqlx::query!("UPDATE forum_poll_options SET votes = votes + 1 WHERE id = ?", option).execute(&mut *tx).await?;
    tx.commit().await?;
    b.say(t("Your vote has been cast"), &back).await
}

async fn watch(ctx: Ctx, Path(id): Path<i64>, form: Fields) -> Result {
    let b = Board::open(ctx, "forum", None).await?;
    let me = b.member().await?.id;
    b.topic(id).await?;
    let text = if form.yes("on") {
        sqlx::query!("INSERT INTO forum_watches (topic_id, user_id) VALUES (?, ?) ON CONFLICT DO NOTHING", id, me).execute(b.db()).await?;
        "You are now watching this topic"
    } else {
        sqlx::query!("DELETE FROM forum_watches WHERE topic_id = ? AND user_id = ?", id, me).execute(b.db()).await?;
        "You are no longer watching this topic"
    };
    b.say(t(text), &[("Click %Here% to return to the topic", format!("/forums/topic/{id}"))]).await
}
