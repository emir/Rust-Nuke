//! Categories and forums, the levels of each forum, pruning.
use super::{MODULE, Q, button, done, go, need, page, problem};
use crate::{
    ctx::{AdminCtx, Ctx, Fields}, db::{self, Tx}, error::Result, forums::{self, Forum, all_forums, rights::{ACTS, DEFAULT, LEVELS, PRESETS, valid_levels}},
    i18n::{filters, t}, members::cut, web,
};
use askama::Template;
use axum::{Router, extract::{Path, Query}, routing::get};

const BACK: (&str, &str) = ("/admin/forums/manage", "Forum Administration");
const UPDATED: &str = "Forum and Category information updated successfully";

pub fn router() -> Router {
    Router::new()
        .route("/forums/manage", get(list).post(change))
        .route("/forums/manage/new", get(new).post(create))
        .route("/forums/manage/{id}", get(edit).post(save))
        .route("/forums/manage/{id}/delete", get(ask_delete).post(delete))
        .route("/forums/manage/category/{id}", get(edit_category).post(save_category))
        .route("/forums/manage/category/{id}/delete", get(ask_delete_category).post(delete_category))
        .route("/forums/permissions", get(choose_levels))
        .route("/forums/permissions/{id}", get(levels).post(save_levels))
        .route("/forums/prune", get(choose_prune))
        .route("/forums/prune/{id}", get(ask_prune).post(prune))
}

async fn categories(ctx: &Ctx) -> Result<Vec<(i64, String)>> {
    let rows = sqlx::query!("SELECT id, title FROM forum_categories ORDER BY position, id").fetch_all(&ctx.app.db).await?;
    Ok(rows.into_iter().map(|c| (c.id, c.title)).collect())
}
async fn forum(ctx: &Ctx, id: i64) -> Result<Forum> {
    need(ctx, MODULE).await?;
    match all_forums(&ctx.app.db).await?.into_iter().find(|f| f.id == id) { Some(f) => Ok(f), None => Err(web::not_found(ctx).await?.into()) }
}
async fn category(ctx: &Ctx, id: i64) -> Result<(i64, String)> {
    need(ctx, MODULE).await?;
    match categories(ctx).await?.into_iter().find(|c| c.0 == id) { Some(c) => Ok(c), None => Err(web::not_found(ctx).await?.into()) }
}

// ---- the list

struct Row { f: Forum, topics: i64, posts: i64 }
#[derive(Template)]
#[template(path = "admin/forums/manage.html")]
struct List { categories: Vec<(i64, String, Vec<Row>)> }

async fn list(AdminCtx(ctx, _): AdminCtx) -> Result {
    need(&ctx, MODULE).await?;
    let counts = sqlx::query!(r#"SELECT forum_id, COUNT(*) AS "topics!: i64", SUM(replies + 1) AS "posts!: i64" FROM forum_topics WHERE moved_to IS NULL GROUP BY forum_id"#)
        .fetch_all(&ctx.app.db).await?;
    let forums = all_forums(&ctx.app.db).await?;
    let categories = categories(&ctx).await?.into_iter().map(|(id, title)| {
        let rows = forums.iter().filter(|f| f.category_id == id).map(|f| {
            let (topics, posts) = counts.iter().find(|c| c.forum_id == f.id).map_or((0, 0), |c| (c.topics, c.posts));
            Row { f: f.clone(), topics, posts }
        }).collect();
        (id, title, rows)
    }).collect();
    page(&ctx, BACK.1, "From this panel you can add, delete, edit, re-order and re-synchronise categories and forums", List { categories }).await
}

/// Puts one of them a place higher or lower.
fn shift(ids: &mut [i64], id: i64, up: bool) {
    let Some(i) = ids.iter().position(|x| *x == id) else { return };
    let j = if up { i.wrapping_sub(1) } else { i + 1 };
    if j < ids.len() { ids.swap(i, j) }
}

async fn change(AdminCtx(ctx, _): AdminCtx, form: Fields) -> Result {
    need(&ctx, MODULE).await?;
    let mut tx = db::write(&ctx.app.db).await?;
    match button(&form) {
        ("add", _) => {
            let title = cut(form.get("title"), 100);
            if title.is_empty() { drop(tx); return problem(&ctx, BACK.1, "You must enter a name.", BACK).await }
            sqlx::query!("INSERT INTO forum_categories (title, position) SELECT ?, COALESCE(MAX(position), 0) + 1 FROM forum_categories", title).execute(&mut *tx).await?;
        }
        (op @ ("category-up" | "category-down"), id) => {
            let mut ids = sqlx::query_scalar!("SELECT id FROM forum_categories ORDER BY position, id").fetch_all(&mut *tx).await?;
            shift(&mut ids, id, op.ends_with("up"));
            for (i, id) in (0i64..).zip(ids) { sqlx::query!("UPDATE forum_categories SET position = ? WHERE id = ?", i, id).execute(&mut *tx).await?; }
        }
        (op @ ("up" | "down"), id) => {
            let mut ids = sqlx::query_scalar!("SELECT id FROM forums WHERE category_id = (SELECT category_id FROM forums WHERE id = ?) ORDER BY position, id", id).fetch_all(&mut *tx).await?;
            shift(&mut ids, id, op == "up");
            for (i, id) in (0i64..).zip(ids) { sqlx::query!("UPDATE forums SET position = ? WHERE id = ?", i, id).execute(&mut *tx).await?; }
        }
        ("resync", id) => {
            let topics = sqlx::query_scalar!("SELECT id FROM forum_topics WHERE forum_id = ? AND moved_to IS NULL", id).fetch_all(&mut *tx).await?;
            for t in topics { forums::sync(&mut tx, t).await? }
        }
        _ => return go(BACK.0),
    }
    tx.commit().await?;
    if form.get("op") == "add" { return done(&ctx, BACK.1, UPDATED, BACK).await }
    go(BACK.0)
}

// ---- one forum

struct ForumForm { id: i64, category_id: i64, name: String, description: String, locked: bool, prune: bool, prune_days: i64, prune_every: i64 }
#[derive(Template)]
#[template(path = "admin/forums/forum.html")]
struct EditForum { f: ForumForm, categories: Vec<(i64, String)> }
const FORUM_INTRO: &str = "The form below will allow you to customize all the options of this forum. Who may read and write in it is decided under Permissions.";

async fn new(AdminCtx(ctx, _): AdminCtx, Query(q): Q) -> Result {
    need(&ctx, MODULE).await?;
    let categories = categories(&ctx).await?;
    if categories.is_empty() { return problem(&ctx, "Create Forum", "You need to create a category first.", BACK).await }
    let f = ForumForm {
        id: 0, category_id: forums::number(&q, "category"), name: q.get("name").cloned().unwrap_or_default(), description: String::new(), locked: false, prune: false, prune_days: 7, prune_every: 1,
    };
    page(&ctx, "Create Forum", FORUM_INTRO, EditForum { f, categories }).await
}
async fn edit(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    forum(&ctx, id).await?;
    let f = sqlx::query_as!(ForumForm, "SELECT id, category_id, name, description, locked, prune, prune_days, prune_every FROM forums WHERE id = ?", id).fetch_one(&ctx.app.db).await?;
    page(&ctx, "Edit Forum", FORUM_INTRO, EditForum { f, categories: categories(&ctx).await? }).await
}

/// The form's fields, or what is wrong with them.
async fn read(ctx: &Ctx, form: &Fields) -> Result<std::result::Result<ForumForm, &'static str>> {
    let category_id = form.int("category");
    let f = ForumForm {
        id: 0, category_id, name: cut(form.get("forumname"), 150), description: cut(form.get("forumdesc"), 1000), locked: form.yes("locked"),
        prune: form.yes("prune"), prune_days: form.int("prune_days"), prune_every: form.int("prune_every"),
    };
    let days = 1..=36500;
    Ok(if f.name.is_empty() { Err("You can not create a forum without a name.") }
    else if !categories(ctx).await?.iter().any(|c| c.0 == category_id) { Err("This category does not exist.") }
    else if f.prune && !(days.contains(&f.prune_days) && days.contains(&f.prune_every)) {
        Err("You turned on auto-prune for this forum but did not set a frequency or number of days to prune. Please go back and do so.")
    } else { Ok(ForumForm { prune_days: f.prune_days.clamp(1, 36500), prune_every: f.prune_every.clamp(1, 36500), ..f }) })
}

async fn create(AdminCtx(ctx, _): AdminCtx, form: Fields) -> Result {
    need(&ctx, MODULE).await?;
    let f = match read(&ctx, &form).await? { Ok(f) => f, Err(e) => return problem(&ctx, "Create Forum", e, BACK).await };
    sqlx::query!(
        "INSERT INTO forums (category_id, name, description, locked, prune, prune_days, prune_every, levels, position)
         SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, COALESCE(MAX(position), 0) + 1 FROM forums WHERE category_id = ?1",
        f.category_id, f.name, f.description, f.locked, f.prune, f.prune_days, f.prune_every, DEFAULT
    ).execute(&ctx.app.db).await?;
    done(&ctx, BACK.1, UPDATED, BACK).await
}
async fn save(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>, form: Fields) -> Result {
    forum(&ctx, id).await?;
    let f = match read(&ctx, &form).await? { Ok(f) => f, Err(e) => return problem(&ctx, "Edit Forum", e, BACK).await };
    // In another category it goes to the end.
    sqlx::query!(
        "UPDATE forums SET position = CASE WHEN category_id = ?1 THEN position ELSE (SELECT COALESCE(MAX(position), 0) + 1 FROM forums WHERE category_id = ?1) END,
           category_id = ?1, name = ?2, description = ?3, locked = ?4, prune = ?5, prune_days = ?6, prune_every = ?7 WHERE id = ?8",
        f.category_id, f.name, f.description, f.locked, f.prune, f.prune_days, f.prune_every, id
    ).execute(&ctx.app.db).await?;
    done(&ctx, BACK.1, UPDATED, BACK).await
}

// ---- deleting

#[derive(Template)]
#[template(path = "admin/forums/delete.html")]
struct AskDelete { head: &'static str, label: &'static str, name: String, targets: Vec<(i64, String)> }
const DELETE_INTRO: &str = "The form below will allow you to delete a forum (or category) and decide where you want to put all topics (or forums) it contained.";

async fn ask_delete(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    let f = forum(&ctx, id).await?;
    let mut targets = vec![(0, t("Delete all posts"))];
    targets.extend(all_forums(&ctx.app.db).await?.into_iter().filter(|x| x.id != id).map(|x| (x.id, x.name)));
    page(&ctx, "Delete Forum", DELETE_INTRO, AskDelete { head: "Delete Forum", label: "Forum name", name: f.name, targets }).await
}
async fn delete(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>, form: Fields) -> Result {
    forum(&ctx, id).await?;
    // Only a clear answer deletes the posts.
    let to: i64 = match form.get("to").parse() { Ok(to) if to != id => to, _ => return go(&format!("/admin/forums/manage/{id}/delete")) };
    if to != 0 { forum(&ctx, to).await?; }
    let mut tx = db::write(&ctx.app.db).await?;
    if to == 0 { empty(&mut tx, id).await? } else { sqlx::query!("UPDATE forum_topics SET forum_id = ? WHERE forum_id = ?", to, id).execute(&mut *tx).await?; }
    sqlx::query!("DELETE FROM forums WHERE id = ?", id).execute(&mut *tx).await?;
    tx.commit().await?;
    done(&ctx, BACK.1, UPDATED, BACK).await
}
async fn empty(tx: &mut Tx, forum: i64) -> sqlx::Result<()> {
    sqlx::query!("DELETE FROM forum_posts WHERE topic_id IN (SELECT id FROM forum_topics WHERE forum_id = ?)", forum).execute(&mut **tx).await?;
    sqlx::query!("DELETE FROM forum_topics WHERE forum_id = ?", forum).execute(&mut **tx).await?;
    Ok(())
}

#[derive(Template)]
#[template(path = "admin/forums/category.html")]
struct EditCategory { title: String }
async fn edit_category(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    let (_, title) = category(&ctx, id).await?;
    page(&ctx, "Edit Category", "Use this form to modify a category's name.", EditCategory { title }).await
}
async fn save_category(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>, form: Fields) -> Result {
    category(&ctx, id).await?;
    let title = cut(form.get("cat_title"), 100);
    if title.is_empty() { return problem(&ctx, "Edit Category", "You must enter a name.", BACK).await }
    sqlx::query!("UPDATE forum_categories SET title = ? WHERE id = ?", title, id).execute(&ctx.app.db).await?;
    done(&ctx, BACK.1, UPDATED, BACK).await
}

async fn has_forums(ctx: &Ctx, id: i64) -> Result<bool> { Ok(all_forums(&ctx.app.db).await?.iter().any(|f| f.category_id == id)) }
async fn ask_delete_category(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    let (_, name) = category(&ctx, id).await?;
    let mut targets: Vec<_> = categories(&ctx).await?.into_iter().filter(|c| c.0 != id).collect();
    if targets.is_empty() {
        if has_forums(&ctx, id).await? { return problem(&ctx, "Delete Category", "You need to delete all forums before you can delete this category", BACK).await }
        targets.push((0, t("Nowhere to move")));
    }
    page(&ctx, "Delete Category", DELETE_INTRO, AskDelete { head: "Delete Category", label: "Category name", name, targets }).await
}
async fn delete_category(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>, form: Fields) -> Result {
    category(&ctx, id).await?;
    let to = form.int("to");
    if has_forums(&ctx, id).await? && (to == id || !categories(&ctx).await?.iter().any(|c| c.0 == to)) {
        return problem(&ctx, "Delete Category", "You need to delete all forums before you can delete this category", BACK).await;
    }
    let mut tx = db::write(&ctx.app.db).await?;
    sqlx::query!("UPDATE forums SET category_id = ?1, position = position + (SELECT COALESCE(MAX(position), 0) + 1 FROM forums WHERE category_id = ?1) WHERE category_id = ?2", to, id)
        .execute(&mut *tx).await?;
    sqlx::query!("DELETE FROM forum_categories WHERE id = ?", id).execute(&mut *tx).await?;
    tx.commit().await?;
    done(&ctx, BACK.1, UPDATED, BACK).await
}

// ---- levels

#[derive(Template)]
#[template(path = "admin/forums/choose.html")]
pub struct Choose<'a> { pub head: &'a str, pub label: &'a str, pub button: &'a str, pub options: Vec<(i64, String)>, pub new: Option<(&'a str, &'a str)> }

const LEVELS_TITLE: &str = "Forum Permissions Control";
const LEVELS_INTRO: &str = "Here you can alter the authorisation levels of each forum. You will have both a simple and advanced method for doing this, advanced offers greater control of each forum operation. Remember that changing the permission level of forums will affect which users can carry out the various operations within them.";

async fn choose_levels(AdminCtx(ctx, _): AdminCtx, Query(q): Q) -> Result {
    need(&ctx, MODULE).await?;
    if q.contains_key("id") { return go(&format!("/admin/forums/permissions/{}", forums::number(&q, "id"))) }
    let options = all_forums(&ctx.app.db).await?.into_iter().map(|f| (f.id, f.name)).collect();
    page(&ctx, LEVELS_TITLE, LEVELS_INTRO, Choose { head: "Select a Forum", label: "Forum", button: "Look up Forum", options, new: None }).await
}

#[derive(Template)]
#[template(path = "admin/forums/levels.html")]
struct EditLevels { f: Forum, advanced: bool, presets: Vec<(&'static str, &'static str)>, acts: Vec<(usize, &'static str, String)>, levels: Vec<(usize, &'static str)> }
async fn levels(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>, Query(q): Q) -> Result {
    let f = forum(&ctx, id).await?;
    // Levels that are none of the ready-made sets can only be shown one by one.
    let advanced = q.get("mode").map_or(!PRESETS.iter().any(|p| p.1 == f.levels), |m| m == "advanced");
    let acts = ACTS.iter().zip(f.levels.chars()).enumerate().map(|(i, (a, level))| (i, a.1, level.to_string())).collect();
    let view = EditLevels { f, advanced, presets: PRESETS.iter().map(|p| (p.1, p.0)).collect(), acts, levels: LEVELS.into_iter().enumerate().collect() };
    page(&ctx, LEVELS_TITLE, LEVELS_INTRO, view).await
}
async fn save_levels(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>, form: Fields) -> Result {
    forum(&ctx, id).await?;
    let levels: String = if form.has("simple") { form.get("simple").into() } else { (0..ACTS.len()).map(|i| form.get(&format!("level{i}")).to_owned()).collect() };
    if !valid_levels(&levels) { return go(&format!("/admin/forums/permissions/{id}")) }
    sqlx::query!("UPDATE forums SET levels = ? WHERE id = ?", levels, id).execute(&ctx.app.db).await?;
    done(&ctx, LEVELS_TITLE, "Forum permissions updated successfully", ("/admin/forums/permissions", "Forum Permissions")).await
}

// ---- pruning

const PRUNE: (&str, &str) = ("/admin/forums/prune", "Forum Prune");
const PRUNE_INTRO: &str = "This will delete any topic which has not been posted to within the number of days you select. If you do not enter a number then all topics will be deleted. It will not remove topics in which polls are still running nor will it remove announcements. You will need to remove these topics manually.";

async fn choose_prune(AdminCtx(ctx, _): AdminCtx, Query(q): Q) -> Result {
    need(&ctx, MODULE).await?;
    if q.contains_key("id") { return go(&format!("/admin/forums/prune/{}", forums::number(&q, "id"))) }
    let mut options = vec![(0, t("All Forums"))];
    options.extend(all_forums(&ctx.app.db).await?.into_iter().map(|f| (f.id, f.name)));
    page(&ctx, PRUNE.1, PRUNE_INTRO, Choose { head: "Select a Forum", label: "Forum", button: "Look up Forum", options, new: None }).await
}
/// The forum with this number, or all of them for 0.
async fn chosen(ctx: &Ctx, id: i64) -> Result<(String, Vec<Forum>)> {
    if id != 0 { return forum(ctx, id).await.map(|f| (f.name.clone(), vec![f])) }
    need(ctx, MODULE).await?;
    Ok((t("All Forums"), all_forums(&ctx.app.db).await?))
}
#[derive(Template)]
#[template(path = "admin/forums/prune.html")]
struct AskPrune { name: String }
async fn ask_prune(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    let (name, _) = chosen(&ctx, id).await?;
    page(&ctx, PRUNE.1, PRUNE_INTRO, AskPrune { name }).await
}
#[derive(Template)]
#[template(path = "admin/forums/pruned.html")]
struct Pruned { rows: Vec<(String, i64, i64)> }
async fn prune(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>, form: Fields) -> Result {
    let (_, forums) = chosen(&ctx, id).await?;
    // Nothing typed means everything, as announced; a slip of the finger must not.
    let days = match form.get("prunedays") { "" if form.has("prunedays") => Some(0), d => d.parse().ok().filter(|d| (1..=36500).contains(d)) };
    let Some(days) = days else { return problem(&ctx, PRUNE.1, "Please enter a number of days.", PRUNE).await };
    let mut rows = vec![];
    for f in forums {
        let mut tx = db::write(&ctx.app.db).await?;
        let (topics, posts) = forums::prune(&mut tx, f.id, days).await?;
        tx.commit().await?;
        rows.push((f.name, topics, posts));
    }
    page(&ctx, PRUNE.1, "Pruning of forums was successful", Pruned { rows }).await
}

#[cfg(test)]
mod tests {
    #[test]
    fn order() {
        let mut ids = [1, 2, 3];
        super::shift(&mut ids, 3, true);
        assert_eq!(ids, [1, 3, 2]);
        super::shift(&mut ids, 1, true);
        super::shift(&mut ids, 2, false);
        super::shift(&mut ids, 9, false);
        assert_eq!(ids, [1, 3, 2]);
    }
}
