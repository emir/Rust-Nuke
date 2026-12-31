//! For moderators: many topics at once, splitting, addresses.
use super::{Board, Forum, Line, Q, go, page, page_of, pages, rights::Act, sync, topic_rows, who};
use crate::{ctx::{Ctx, Fields}, db, error::Result, i18n::{filters, t}, members::cut};
use askama::Template;
use axum::{Router, extract::{Path, Query}, routing::get};

pub fn router() -> Router {
    Router::new()
        .route("/forums/{id}/moderate", get(panel).post(act))
        .route("/forums/topic/{id}/split", get(split).post(do_split))
        .route("/forums/post/{id}/ip", get(addresses))
}

#[derive(Template)]
#[template(path = "forums/modcp.html")]
struct Panel<'a> { b: &'a Board, f: &'a Forum, lines: Vec<Line>, pages: String, page_of: String, jump: String }

async fn panel(ctx: Ctx, Path(id): Path<i64>, Query(q): Q) -> Result {
    let b = Board::open(ctx, "moderating", Some(id)).await?;
    let f = b.forum(id).await?;
    b.need_moderator(f).await?;
    let size = b.ctx.settings.forum_topics;
    let total = sqlx::query_scalar!(r#"SELECT COUNT(*) AS "n!: i64" FROM forum_topics WHERE forum_id = ?"#, id).fetch_one(b.db()).await?;
    let page = page(&q, total, size);
    let (skip, me) = ((page - 1) * size, b.id());
    let rows = topic_rows!("WHERE t.forum_id = ? ORDER BY t.kind DESC, t.last_at DESC, t.id DESC LIMIT ? OFFSET ?", me, b.read_to, id, size, skip).fetch_all(b.db()).await?;
    let view = Panel {
        lines: rows.into_iter().map(|r| b.line(r)).collect(), pages: pages(total, size, page, &format!("/forums/{id}/moderate?page=")), page_of: page_of(total, size, page),
        jump: b.jump(Some(id))?, b: &b, f,
    };
    b.page(&t("Moderator Control Panel"), view).await
}

#[derive(Template)]
#[template(path = "forums/move.html")]
struct Move<'a> { b: &'a Board, from: &'a Forum, ids: Vec<i64>, categories: Vec<(i64, String, Vec<Forum>)>, back: String }

/// Removes, moves, locks or unlocks the chosen topics. The first two ask before they do it.
async fn act(ctx: Ctx, Path(id): Path<i64>, form: Fields) -> Result {
    let b = Board::open(ctx, "moderating", Some(id)).await?;
    let f = b.forum(id).await?;
    b.need_moderator(f).await?;
    let wanted: Vec<i64> = form.all("topic_id_list").filter_map(|i| i.parse().ok()).collect();
    let list = serde_json::to_string(&wanted).expect("numbers");
    let ids = sqlx::query_scalar!("SELECT id FROM forum_topics WHERE forum_id = ? AND id IN (SELECT value FROM json_each(?))", id, list).fetch_all(b.db()).await?;
    if ids.is_empty() { return b.say(t("You have not selected any topics to perform this operation on. Please go back and select at least one."), &[]).await }
    let list = serde_json::to_string(&ids).expect("numbers");
    let (op, sure, panel) = (form.get("op"), form.yes("confirm"), format!("/forums/{id}/moderate"));
    let mut tx = db::write(b.db()).await?;
    let text = match op {
        "delete" if !sure => {
            drop(tx);
            let mut fields = vec![("op", "delete".to_owned())];
            fields.extend(ids.iter().map(|i| ("topic_id_list", i.to_string())));
            return b.confirm(t("Are you sure you want to remove the selected topic/s?"), panel.clone(), fields, panel).await;
        }
        "delete" => {
            sqlx::query!("DELETE FROM forum_posts WHERE topic_id IN (SELECT value FROM json_each(?))", list).execute(&mut *tx).await?;
            sqlx::query!("DELETE FROM forum_topics WHERE id IN (SELECT value FROM json_each(?))", list).execute(&mut *tx).await?;
            "The selected topics have been successfully removed from the database."
        }
        "move" if !sure => {
            drop(tx);
            let categories = b.categories(|x| b.may(x, Act::View));
            return b.page(&t("Moderator Control Panel"), Move { b: &b, from: f, ids, categories, back: panel }).await;
        }
        "move" => {
            let to = form.int("new_forum");
            if b.forum(to).await?.id == id { drop(tx); return b.say(t("No topics were moved"), &[("Click %Here% to return to the Moderator Control Panel", panel)]).await }
            if form.has("move_leave_shadow") {
                sqlx::query!(
                    "INSERT INTO forum_topics (forum_id, title, locked, views, moved_to, replies, first_post, last_post, last_at)
                     SELECT forum_id, title, locked, views, id, replies, first_post, last_post, last_at FROM forum_topics WHERE moved_to IS NULL AND id IN (SELECT value FROM json_each(?))", list
                ).execute(&mut *tx).await?;
            }
            sqlx::query!("UPDATE forum_topics SET forum_id = ? WHERE moved_to IS NULL AND id IN (SELECT value FROM json_each(?))", to, list).execute(&mut *tx).await?;
            // A sign pointing to the forum it stands in is of no use.
            sqlx::query!("DELETE FROM forum_topics WHERE forum_id = ? AND moved_to IN (SELECT value FROM json_each(?))", to, list).execute(&mut *tx).await?;
            "The selected topics have been moved"
        }
        "lock" | "unlock" => {
            let locked = op == "lock";
            sqlx::query!("UPDATE forum_topics SET locked = ? WHERE id IN (SELECT value FROM json_each(?))", locked, list).execute(&mut *tx).await?;
            if locked { "The selected topics have been locked" } else { "The selected topics have been unlocked" }
        }
        _ => { drop(tx); return go(&panel) }
    };
    tx.commit().await?;
    let mut links = vec![("Click %Here% to return to the Moderator Control Panel", panel), ("Click %Here% to return to the forum", format!("/forums/{id}"))];
    if matches!(op, "lock" | "unlock") && let [topic] = ids[..] { links.insert(0, ("Click %Here% to return to the topic", format!("/forums/topic/{topic}"))) }
    b.say(t(text), &links).await
}

struct Piece { id: i64, name: String, when: String, subject: String, body: String }
#[derive(Template)]
#[template(path = "forums/split.html")]
struct Split<'a> { b: &'a Board, f: &'a Forum, topic: i64, posts: Vec<Piece>, categories: Vec<(i64, String, Vec<Forum>)>, page_of: String, pages: String }

async fn split(ctx: Ctx, Path(id): Path<i64>, Query(q): Q) -> Result {
    let b = Board::open(ctx, "moderating", None).await?;
    let (topic, f) = b.topic(id).await?;
    b.need_moderator(f).await?;
    let size = b.ctx.settings.forum_posts;
    let total = sqlx::query_scalar!(r#"SELECT COUNT(*) AS "n!: i64" FROM forum_posts WHERE topic_id = ?"#, id).fetch_one(b.db()).await?;
    let page = page(&q, total, size);
    let skip = (page - 1) * size;
    let posts = sqlx::query!(
        r#"SELECT p.id, COALESCE(u.username, p.name) AS "name!", p.subject, p.body, p.html, p.bbcode, p.smilies, p.created_at FROM forum_posts p LEFT JOIN users u ON u.id = p.user_id
           WHERE topic_id = ? ORDER BY p.id LIMIT ? OFFSET ?"#, id, size, skip
    ).fetch_all(b.db()).await?;
    let posts = posts.into_iter().map(|p| Piece {
        id: if p.id == topic.first_post { 0 } else { p.id }, name: if p.name.is_empty() { t("Guest") } else { p.name }, when: b.date(p.created_at),
        subject: b.censor(&p.subject), body: b.render(&p.body, p.html, p.bbcode, p.smilies),
    }).collect();
    let view = Split { posts, categories: b.categories(|x| b.may(x, Act::View)), pages: pages(total, size, page, &format!("/forums/topic/{id}/split?page=")), page_of: page_of(total, size, page), b: &b, f, topic: id };
    b.page(&t("Split Topic Control Panel"), view).await
}

async fn do_split(ctx: Ctx, Path(id): Path<i64>, form: Fields) -> Result {
    let b = Board::open(ctx, "moderating", None).await?;
    let (topic, f) = b.topic(id).await?;
    b.need_moderator(f).await?;
    let again = [("Click %Here% to return to the topic", format!("/forums/topic/{id}/split"))];
    let subject = cut(form.get("subject"), 60);
    if subject.is_empty() { return b.say(t("You must specify a subject when posting a new topic"), &again).await }
    let to = b.forum(form.int("new_forum")).await?.id;
    let chosen: Vec<i64> = form.all("post_id_list").filter_map(|i| i.parse().ok()).filter(|i| *i != topic.first_post).collect();
    let Some(first) = chosen.iter().min().copied() else { return b.say(t("You must select at least one post"), &again).await };
    let (list, rest) = (serde_json::to_string(&chosen).expect("numbers"), form.get("op") == "beyond");
    let mut tx = db::write(b.db()).await?;
    let new = sqlx::query!("INSERT INTO forum_topics (forum_id, title) VALUES (?, ?)", to, subject).execute(&mut *tx).await?.last_insert_rowid();
    let moved = sqlx::query!("UPDATE forum_posts SET topic_id = ?1 WHERE topic_id = ?2 AND CASE WHEN ?3 THEN id >= ?4 ELSE id IN (SELECT value FROM json_each(?5)) END", new, id, rest, first, list)
        .execute(&mut *tx).await?.rows_affected();
    if moved == 0 { drop(tx); return b.say(t("You must select at least one post"), &again).await }
    sync(&mut tx, new).await?;
    sync(&mut tx, id).await?;
    tx.commit().await?;
    b.say(t("The selected topic has been split successfully"), &[("Click %Here% to return to the topic", format!("/forums/topic/{id}"))]).await
}

struct Address { ip: String, posts: i64 }
#[derive(Template)]
#[template(path = "forums/addresses.html")]
struct Addresses<'a> { b: &'a Board, this: Address, users: Vec<(String, String, i64)>, others: Vec<Address> }

async fn addresses(ctx: Ctx, Path(id): Path<i64>) -> Result {
    let b = Board::open(ctx, "moderating", None).await?;
    let (_, f) = b.topic_of(id).await?;
    b.need_moderator(f).await?;
    let db = b.db();
    let post = sqlx::query!("SELECT ip, user_id, name FROM forum_posts WHERE id = ?", id).fetch_one(db).await?;
    let posts = sqlx::query_scalar!(r#"SELECT COUNT(*) AS "n!: i64" FROM forum_posts WHERE ip = ?"#, post.ip).fetch_one(db).await?;
    let users = sqlx::query!(
        r#"SELECT p.user_id, COALESCE(u.username, p.name) AS "name!", COUNT(*) AS "n!: i64" FROM forum_posts p LEFT JOIN users u ON u.id = p.user_id
           WHERE p.ip = ? GROUP BY 1, 2 ORDER BY 3 DESC LIMIT 100"#, post.ip
    ).fetch_all(db).await?.into_iter().map(|u| (who(u.user_id, &u.name), u.name, u.n)).collect();
    // Guests are not one person: for them there is nothing to compare.
    let others = sqlx::query_as!(Address, r#"SELECT ip, COUNT(*) AS "posts!: i64" FROM forum_posts WHERE user_id = ? AND ip <> ? GROUP BY ip ORDER BY 2 DESC LIMIT 100"#, post.user_id, post.ip)
        .fetch_all(db).await?;
    b.page(&t("IP Information"), Addresses { b: &b, this: Address { ip: post.ip, posts }, users, others }).await
}
