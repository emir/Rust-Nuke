//! Ranks, smilies and their pictures, censored words, names and addresses that are not wanted.
use super::{MODULE, Q, button, done, find_user, go, need, page, problem};
use crate::{
    account::image_type, ctx::{AdminCtx, Ctx, Fields}, db::{self, Tx}, error::Result, forums::{self, Rank, image_url, matches}, i18n::{filters, t}, members::cut, web::{self, Assets},
};
use askama::Template;
use axum::{Router, extract::{DefaultBodyLimit, Multipart, Path, Query}, http::header, response::IntoResponse, routing::{get, post}};
use std::net::Ipv4Addr;

const IMAGE_BYTES: usize = 64 * 1024;
const IMAGE_SIDE: usize = 200;
const PACK_BYTES: usize = 4 << 20;

pub fn router() -> Router {
    Router::new()
        .route("/forums/ranks", get(ranks))
        .route("/forums/ranks/{id}", get(edit_rank).post(save_rank))
        .route("/forums/ranks/{id}/delete", post(delete_rank))
        .route("/forums/smilies", get(smilies))
        .route("/forums/smilies/export", get(export))
        .route("/forums/smilies/import", get(ask_import).post(import).layer(DefaultBodyLimit::max(PACK_BYTES)))
        .route("/forums/smilies/{id}", get(edit_smiley).post(save_smiley))
        .route("/forums/smilies/{id}/delete", post(delete_smiley))
        .route("/forums/images", post(upload).layer(DefaultBodyLimit::max(IMAGE_BYTES + 4096)))
        .route("/forums/words", get(words))
        .route("/forums/words/{id}", get(edit_word).post(save_word))
        .route("/forums/words/{id}/delete", post(delete_word))
        .route("/forums/disallow", get(disallowed).post(disallow))
        .route("/forums/ban", get(bans).post(ban))
}

// ---- pictures for ranks and smilies

/// Pictures that come with the program, then those added here: (value, name).
async fn images(ctx: &Ctx, folder: &str) -> Result<Vec<(String, String)>> {
    let folder = format!("modules/Forums/images/{folder}/");
    let mut all: Vec<_> = Assets::iter().filter_map(|f| f.strip_prefix(&folder).map(|n| (n.to_owned(), n.to_owned()))).collect();
    all.sort();
    let added = sqlx::query!("SELECT id, name FROM forum_images ORDER BY name, id").fetch_all(&ctx.app.db).await?;
    all.extend(added.into_iter().map(|i| (format!("upload:{}", i.id), i.name)));
    Ok(all)
}
/// A picture that was added here goes when nothing shows it any more.
async fn drop_image(tx: &mut Tx, image: &str) -> sqlx::Result<()> {
    let Some(id) = image.strip_prefix("upload:") else { return Ok(()) };
    sqlx::query!("DELETE FROM forum_images WHERE id = ?1 AND NOT EXISTS (SELECT 1 FROM forum_ranks WHERE image = ?2) AND NOT EXISTS (SELECT 1 FROM forum_smilies WHERE image = ?2)", id, image)
        .execute(&mut **tx).await?;
    Ok(())
}
async fn add_image(tx: &mut Tx, name: &str, image: &[u8]) -> sqlx::Result<Option<String>> {
    let Some(mime) = Some(image).filter(|i| i.len() <= IMAGE_BYTES).and_then(|i| image_type(i, IMAGE_SIDE)) else { return Ok(None) };
    let name = cut(name.rsplit(['/', '\\']).next().unwrap_or(""), 60);
    let id = sqlx::query!("INSERT INTO forum_images (name, mime, image) VALUES (?, ?, ?)", name, mime, image).execute(&mut **tx).await?.last_insert_rowid();
    Ok(Some(format!("upload:{id}")))
}

/// Adds a picture and returns to the rank or smiley, where it is chosen already.
async fn upload(AdminCtx(ctx, _): AdminCtx, mut form: Multipart) -> Result {
    need(&ctx, MODULE).await?;
    let (mut list, mut id, mut file) = ("ranks", 0i64, None);
    while let Ok(Some(field)) = form.next_field().await {
        match field.name() {
            Some("list") => if field.text().await.is_ok_and(|l| l == "smilies") { list = "smilies" },
            Some("id") => id = field.text().await.ok().and_then(|i| i.parse().ok()).unwrap_or(0),
            Some("image") => {
                let name = field.file_name().unwrap_or("").to_owned();
                file = field.bytes().await.ok().map(|b| (name, b));
            }
            _ => {}
        }
    }
    let here = format!("/admin/forums/{list}/{id}");
    let mut tx = db::write(&ctx.app.db).await?;
    let added = match &file { Some((name, image)) => add_image(&mut tx, name, image).await?, None => None };
    let Some(image) = added else { drop(tx); return problem(&ctx, "Upload picture", "The picture must be a small GIF, PNG or JPEG file.", (&here, "this page")).await };
    tx.commit().await?;
    go(&format!("{here}?image={image}"))
}

// ---- ranks. Number 0 is a new one, here and in the lists below.

const RANKS: (&str, &str) = ("/admin/forums/ranks", "Rank Administration");
const RANKS_INTRO: &str = "Using this form you can add, edit, view and delete ranks. You can also create custom ranks which can be applied to a user via the user management facility";

#[derive(Template)]
#[template(path = "admin/forums/ranks.html")]
struct Ranks { ranks: Vec<Rank> }
async fn ranks(AdminCtx(ctx, _): AdminCtx) -> Result {
    need(&ctx, MODULE).await?;
    page(&ctx, RANKS.1, RANKS_INTRO, Ranks { ranks: forums::ranks(&ctx.app.db).await? }).await
}
async fn rank(ctx: &Ctx, id: i64) -> Result<Rank> {
    need(ctx, MODULE).await?;
    if id == 0 { return Ok(Rank { id, title: String::new(), min_posts: 0, special: false, image: String::new() }) }
    match forums::ranks(&ctx.app.db).await?.into_iter().find(|r| r.id == id) { Some(r) => Ok(r), None => Err(web::not_found(ctx).await?.into()) }
}
#[derive(Template)]
#[template(path = "admin/forums/rank.html")]
struct EditRank { r: Rank, images: Vec<(String, String)> }
async fn edit_rank(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>, Query(q): Q) -> Result {
    let mut r = rank(&ctx, id).await?;
    let mut images = images(&ctx, "ranks").await?;
    if let Some(i) = q.get("image").filter(|i| images.iter().any(|x| x.0 == **i)) { r.image.clone_from(i) }
    images.insert(0, (String::new(), t("No picture")));
    page(&ctx, RANKS.1, RANKS_INTRO, EditRank { r, images }).await
}
async fn save_rank(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>, form: Fields) -> Result {
    let old = rank(&ctx, id).await?;
    let (title, special, posts) = (cut(form.get("title"), 40), form.yes("special_rank"), form.int("min_posts").max(0));
    if title.is_empty() { return problem(&ctx, RANKS.1, "You must enter a title for the rank", RANKS).await }
    let image = images(&ctx, "ranks").await?.into_iter().map(|i| i.0).find(|i| i == form.get("rank_image")).unwrap_or_default();
    let posts = if special { 0 } else { posts };
    let mut tx = db::write(&ctx.app.db).await?;
    if id == 0 {
        sqlx::query!("INSERT INTO forum_ranks (title, min_posts, special, image) VALUES (?, ?, ?, ?)", title, posts, special, image).execute(&mut *tx).await?;
    } else {
        sqlx::query!("UPDATE forum_ranks SET title = ?, min_posts = ?, special = ?, image = ? WHERE id = ?", title, posts, special, image, id).execute(&mut *tx).await?;
        if !special { sqlx::query!("UPDATE users SET rank_id = NULL WHERE rank_id = ?", id).execute(&mut *tx).await?; }
        drop_image(&mut tx, &old.image).await?;
    }
    tx.commit().await?;
    done(&ctx, RANKS.1, if id == 0 { "The rank was successfully added" } else { "The rank was successfully updated" }, RANKS).await
}
async fn delete_rank(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    let old = rank(&ctx, id).await?;
    let mut tx = db::write(&ctx.app.db).await?;
    sqlx::query!("DELETE FROM forum_ranks WHERE id = ?", id).execute(&mut *tx).await?;
    drop_image(&mut tx, &old.image).await?;
    tx.commit().await?;
    done(&ctx, RANKS.1, "The rank was successfully deleted", RANKS).await
}

// ---- smilies

const SMILIES: (&str, &str) = ("/admin/forums/smilies", "Smiles Editing Utility");
const SMILIES_INTRO: &str = "From this page you can add, remove and edit the emoticons or smileys your users can use in their posts and private messages.";

struct Smiley { id: i64, code: String, image: String, emotion: String }
impl Smiley { fn url(&self) -> String { image_url("smiles", &self.image) } }
async fn all_smilies(ctx: &Ctx) -> Result<Vec<Smiley>> {
    need(ctx, MODULE).await?;
    Ok(sqlx::query_as!(Smiley, "SELECT id, code, image, emotion FROM forum_smilies ORDER BY id").fetch_all(&ctx.app.db).await?)
}
async fn smiley(ctx: &Ctx, id: i64) -> Result<Smiley> {
    let all = all_smilies(ctx).await?;
    if id == 0 { return Ok(Smiley { id, code: String::new(), image: "icon_smile.gif".into(), emotion: String::new() }) }
    match all.into_iter().find(|s| s.id == id) { Some(s) => Ok(s), None => Err(web::not_found(ctx).await?.into()) }
}
#[derive(Template)]
#[template(path = "admin/forums/smilies.html")]
struct Smilies { all: Vec<Smiley> }
async fn smilies(AdminCtx(ctx, _): AdminCtx) -> Result { page(&ctx, SMILIES.1, SMILIES_INTRO, Smilies { all: all_smilies(&ctx).await? }).await }

#[derive(Template)]
#[template(path = "admin/forums/smiley.html")]
struct EditSmiley { s: Smiley, images: Vec<(String, String)> }
async fn edit_smiley(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>, Query(q): Q) -> Result {
    let mut s = smiley(&ctx, id).await?;
    let images = images(&ctx, "smiles").await?;
    if let Some(i) = q.get("image").filter(|i| images.iter().any(|x| x.0 == **i)) { s.image.clone_from(i) }
    page(&ctx, SMILIES.1, SMILIES_INTRO, EditSmiley { s, images }).await
}
async fn save_smiley(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>, form: Fields) -> Result {
    let old = smiley(&ctx, id).await?;
    let (code, emotion) = (cut(form.get("smile_code"), 50), cut(form.get("smile_emotion"), 75));
    let image = images(&ctx, "smiles").await?.into_iter().map(|i| i.0).find(|i| i == form.get("smile_url"));
    let Some(image) = image.filter(|_| !code.is_empty()) else { return problem(&ctx, SMILIES.1, "You must enter a code and choose a picture.", SMILIES).await };
    let mut tx = db::write(&ctx.app.db).await?;
    if sqlx::query_scalar!(r#"SELECT EXISTS (SELECT 1 FROM forum_smilies WHERE code = ? AND id <> ?) AS "e!: bool""#, code, id).fetch_one(&mut *tx).await? {
        drop(tx); return problem(&ctx, SMILIES.1, "There is another smiley with this code.", SMILIES).await;
    }
    if id == 0 {
        sqlx::query!("INSERT INTO forum_smilies (code, image, emotion) VALUES (?, ?, ?)", code, image, emotion).execute(&mut *tx).await?;
    } else {
        sqlx::query!("UPDATE forum_smilies SET code = ?, image = ?, emotion = ? WHERE id = ?", code, image, emotion, id).execute(&mut *tx).await?;
        drop_image(&mut tx, &old.image).await?;
    }
    tx.commit().await?;
    done(&ctx, SMILIES.1, if id == 0 { "The Smiley was successfully added" } else { "The Smiley was successfully updated" }, SMILIES).await
}
async fn delete_smiley(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    let old = smiley(&ctx, id).await?;
    let mut tx = db::write(&ctx.app.db).await?;
    sqlx::query!("DELETE FROM forum_smilies WHERE id = ?", id).execute(&mut *tx).await?;
    drop_image(&mut tx, &old.image).await?;
    tx.commit().await?;
    done(&ctx, SMILIES.1, "The Smiley was successfully removed", SMILIES).await
}

/// phpBB's own format: one smiley per line, "file=+:emotion=+:code".
const BETWEEN: &str = "=+:";
async fn export(AdminCtx(ctx, _): AdminCtx) -> Result {
    let (all, names) = (all_smilies(&ctx).await?, images(&ctx, "smiles").await?);
    let name = |image: &str| names.iter().find(|i| i.0 == image).map_or(String::new(), |i| i.1.clone());
    let pack: String = all.iter().map(|s| format!("{}{BETWEEN}{}{BETWEEN}{}\n", name(&s.image), s.emotion, s.code)).collect();
    Ok(([(header::CONTENT_TYPE, "text/plain; charset=utf-8"), (header::CONTENT_DISPOSITION, "attachment; filename=\"smiles.pak\"")], pack).into_response())
}
#[derive(Template)]
#[template(path = "admin/forums/import.html")]
struct AskImport;
async fn ask_import(AdminCtx(ctx, _): AdminCtx) -> Result {
    need(&ctx, MODULE).await?;
    page(&ctx, SMILIES.1, "You should unzip the smiley package first. Then choose its .pak file and all its pictures in this form to import the smiley pack.", AskImport).await
}
async fn import(AdminCtx(ctx, _): AdminCtx, mut form: Multipart) -> Result {
    need(&ctx, MODULE).await?;
    let (mut pack, mut pictures, mut clear, mut replace) = (String::new(), vec![], false, false);
    while let Ok(Some(field)) = form.next_field().await {
        let file = field.file_name().unwrap_or("").to_owned();
        match field.name() {
            Some("pack") => pack = field.bytes().await.map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default(),
            Some("images") => if let Ok(b) = field.bytes().await && !b.is_empty() { pictures.push((file, b)) },
            Some("clear_current") => clear = true,
            Some("replace") => replace = field.text().await.is_ok_and(|r| r == "1"),
            _ => {}
        }
    }
    let lines: Vec<(&str, String, String)> = pack.lines().filter_map(|l| {
        let mut parts = l.trim().splitn(3, BETWEEN);
        let (image, emotion, code) = (parts.next()?, cut(parts.next()?, 75), cut(parts.next()?, 50));
        (!code.is_empty()).then_some((image, emotion, code))
    }).collect();
    if lines.is_empty() { return problem(&ctx, SMILIES.1, "This file is not a smiley pack.", SMILIES).await }
    let mut known = images(&ctx, "smiles").await?;
    let old: Vec<String> = all_smilies(&ctx).await?.into_iter().map(|s| s.image).collect();
    let mut tx = db::write(&ctx.app.db).await?;
    if clear { sqlx::query!("DELETE FROM forum_smilies").execute(&mut *tx).await?; }
    // Only pictures the pack uses are kept. They come before others with the same name.
    for (name, bytes) in &pictures {
        if !lines.iter().any(|l| l.0 == name) { continue }
        if let Some(image) = add_image(&mut tx, name, bytes).await? { known.insert(0, (image, name.clone())) }
    }
    let (mut added, mut missing) = (0, 0);
    for (name, emotion, code) in &lines {
        let Some((image, _)) = known.iter().find(|i| i.1 == *name) else { missing += 1; continue };
        sqlx::query!(
            "INSERT INTO forum_smilies (code, image, emotion) VALUES (?1, ?2, ?3) ON CONFLICT (code) DO UPDATE SET image = ?2, emotion = ?3 WHERE ?4", code, image, emotion, replace
        ).execute(&mut *tx).await?;
        added += 1;
    }
    if added == 0 { drop(tx); return problem(&ctx, SMILIES.1, "None of the pictures of this pack was found. Nothing has been changed.", SMILIES).await }
    for image in old.iter().chain(known.iter().map(|k| &k.0)) { drop_image(&mut tx, image).await? }
    tx.commit().await?;
    let mut text = t("The Smiley Pack was imported successfully!");
    if missing > 0 { text += &format!("<br>{}", t("{n} smileys were left out because their picture is missing.").replace("{n}", &missing.to_string())) }
    done(&ctx, SMILIES.1, &text, SMILIES).await
}

// ---- censored words

const WORDS: (&str, &str) = ("/admin/forums/words", "Word Censoring");
const WORDS_INTRO: &str = "From this control panel you can add, edit, and remove words that will be automatically censored on your forums. In addition people will not be allowed to register with usernames containing these words. Wildcards (*) are accepted in the word field, eg. *test* will match detestable, test* would match testing, *test would match detest.";

struct Word { id: i64, word: String, replacement: String }
async fn all_words(ctx: &Ctx) -> Result<Vec<Word>> {
    need(ctx, MODULE).await?;
    Ok(sqlx::query_as!(Word, "SELECT id, word, replacement FROM forum_words ORDER BY word COLLATE NOCASE").fetch_all(&ctx.app.db).await?)
}
#[derive(Template)]
#[template(path = "admin/forums/words.html")]
struct Words { all: Vec<Word> }
async fn words(AdminCtx(ctx, _): AdminCtx) -> Result { page(&ctx, WORDS.1, WORDS_INTRO, Words { all: all_words(&ctx).await? }).await }

#[derive(Template)]
#[template(path = "admin/forums/word.html")]
struct EditWord { w: Word }
async fn edit_word(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    let found = all_words(&ctx).await?.into_iter().find(|w| w.id == id);
    let w = match found { Some(w) => w, None if id == 0 => Word { id, word: String::new(), replacement: String::new() }, None => return web::not_found(&ctx).await };
    page(&ctx, WORDS.1, WORDS_INTRO, EditWord { w }).await
}
async fn save_word(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>, form: Fields) -> Result {
    need(&ctx, MODULE).await?;
    let (word, replacement) = (cut(form.get("word"), 100), cut(form.get("replacement"), 100));
    // A lone * would censor everything.
    if word.chars().all(|c| c == '*') || replacement.is_empty() { return problem(&ctx, WORDS.1, "You must enter a word and its replacement", WORDS).await }
    if id == 0 { sqlx::query!("INSERT INTO forum_words (word, replacement) VALUES (?, ?)", word, replacement).execute(&ctx.app.db).await?; }
    else { sqlx::query!("UPDATE forum_words SET word = ?, replacement = ? WHERE id = ?", word, replacement, id).execute(&ctx.app.db).await?; }
    done(&ctx, WORDS.1, if id == 0 { "The word censor has been successfully added" } else { "The selected word censor has been successfully updated" }, WORDS).await
}
async fn delete_word(AdminCtx(ctx, _): AdminCtx, Path(id): Path<i64>) -> Result {
    need(&ctx, MODULE).await?;
    sqlx::query!("DELETE FROM forum_words WHERE id = ?", id).execute(&ctx.app.db).await?;
    done(&ctx, WORDS.1, "The selected word censor has been successfully removed", WORDS).await
}

// ---- names nobody may register

const NAMES: (&str, &str) = ("/admin/forums/disallow", "Username Disallow Control");

#[derive(Template)]
#[template(path = "admin/forums/disallow.html")]
struct Disallowed { names: Vec<(i64, String)> }
async fn disallowed(AdminCtx(ctx, _): AdminCtx) -> Result {
    need(&ctx, MODULE).await?;
    let names = sqlx::query!("SELECT id, name FROM forum_disallowed ORDER BY name").fetch_all(&ctx.app.db).await?.into_iter().map(|n| (n.id, n.name)).collect();
    page(&ctx, NAMES.1, "Here you can control usernames which will not be allowed to be used. Disallowed usernames are allowed to contain a wildcard character of *. Please note that you will not be allowed to specify any username that has already been registered, you must first delete that name then disallow it",
        Disallowed { names }).await
}
async fn disallow(AdminCtx(ctx, _): AdminCtx, form: Fields) -> Result {
    need(&ctx, MODULE).await?;
    if button(&form).0 == "delete" {
        let id = form.int("disallowed_id");
        sqlx::query!("DELETE FROM forum_disallowed WHERE id = ?", id).execute(&ctx.app.db).await?;
        return done(&ctx, NAMES.1, "The disallowed username has been successfully removed", NAMES).await;
    }
    let name = cut(form.get("disallowed_user"), 25);
    if name.is_empty() { return go(NAMES.0) }
    let users = sqlx::query_scalar!("SELECT username FROM users").fetch_all(&ctx.app.db).await?;
    let new = !users.iter().any(|u| matches(&name, u))
        && sqlx::query!("INSERT INTO forum_disallowed (name) VALUES (?) ON CONFLICT DO NOTHING", name).execute(&ctx.app.db).await?.rows_affected() > 0;
    if !new { return problem(&ctx, NAMES.1, "The name you entered could not be disallowed. It either already exists within the list, or a matching username is present", NAMES).await }
    done(&ctx, NAMES.1, "The disallowed username has been successfully added", NAMES).await
}

// ---- bans

const BAN: (&str, &str) = ("/admin/forums/ban", "Ban Control");

type Choices = Vec<(i64, String)>;
#[derive(Template)]
#[template(path = "admin/forums/ban.html")]
struct Bans { users: Choices, ips: Choices, emails: Choices }
async fn bans(AdminCtx(ctx, _): AdminCtx) -> Result {
    need(&ctx, MODULE).await?;
    let rows = sqlx::query!(r#"SELECT b.id, u.username AS "username?", b.ip, b.email FROM forum_bans b LEFT JOIN users u ON u.id = b.user_id ORDER BY u.username, b.ip, b.email"#).fetch_all(&ctx.app.db).await?;
    let mut page_data = Bans { users: vec![], ips: vec![], emails: vec![] };
    for r in rows {
        if let Some(n) = r.username { page_data.users.push((r.id, n)) }
        else if let Some(ip) = r.ip { page_data.ips.push((r.id, ip)) }
        else if let Some(e) = r.email { page_data.emails.push((r.id, e)) }
    }
    page(&ctx, BAN.1, "Here you can control the banning of users. You can achieve this by banning either or both of a specific user or an individual or range of IP addresses. These methods prevent a user from even reaching the index page of your board. To prevent a user from registering under a different username you can also specify a banned email address. Please note that banning an email address alone will not prevent that user from being able to logon or post to your board, you should use one of the first two methods to achieve this.",
        page_data).await
}

/// An address, one with `*`, or a range "from - to" with as few entries as possible.
fn addresses(text: &str) -> Option<Vec<String>> {
    if let Some((from, to)) = text.split_once('-') {
        let (from, to): (Ipv4Addr, Ipv4Addr) = (from.trim().parse().ok()?, to.trim().parse().ok()?);
        let (mut at, to) = (u64::from(u32::from(from)), u64::from(u32::from(to)));
        if at > to { return None }
        let mut out = vec![];
        while at <= to {
            let stars = (1..4).rev().find(|n| at.is_multiple_of(1 << (8 * n)) && at + (1 << (8 * n)) - 1 <= to).unwrap_or(0);
            let ip = Ipv4Addr::from(at as u32).octets();
            let parts: Vec<_> = ip.iter().enumerate().map(|(i, n)| if i + stars < 4 { n.to_string() } else { "*".into() }).collect();
            out.push(parts.join("."));
            at += 1 << (8 * stars);
        }
        return Some(out);
    }
    let text = text.to_lowercase();
    let looks_right = text.contains(['.', ':']) && text.chars().any(|c| c.is_ascii_hexdigit()) && text.chars().all(|c| c.is_ascii_hexdigit() || ".:*".contains(c));
    looks_right.then(|| vec![text])
}

async fn ban(AdminCtx(ctx, _): AdminCtx, form: Fields) -> Result {
    need(&ctx, MODULE).await?;
    let list = |name: &str| form.get(name).split(',').map(|p| p.trim().to_owned()).filter(|p| !p.is_empty()).collect::<Vec<_>>();
    let user = match form.get("username") {
        "" => None,
        name => match find_user(&ctx, name).await? { Some(id) => Some(id), None => return problem(&ctx, BAN.1, "Sorry, but that user does not exist", BAN).await },
    };
    let mut ips = vec![];
    for part in list("ban_ip") {
        match addresses(&part) { Some(found) => ips.extend(found), None => return problem(&ctx, BAN.1, "This is not an IP address or a range of them.", BAN).await }
    }
    let emails = list("ban_email");
    if emails.iter().any(|e| !e.contains('@') || e.len() > 255) { return problem(&ctx, BAN.1, "This is not an email address.", BAN).await }
    let gone: Vec<i64> = form.all("unban").filter_map(|i| i.parse().ok()).collect();
    let gone = serde_json::to_string(&gone).expect("numbers");
    let mut tx = db::write(&ctx.app.db).await?;
    sqlx::query!("DELETE FROM forum_bans WHERE id IN (SELECT value FROM json_each(?))", gone).execute(&mut *tx).await?;
    if user.is_some() { sqlx::query!("INSERT INTO forum_bans (user_id) VALUES (?) ON CONFLICT DO NOTHING", user).execute(&mut *tx).await?; }
    for ip in ips { sqlx::query!("INSERT INTO forum_bans (ip) VALUES (?) ON CONFLICT DO NOTHING", ip).execute(&mut *tx).await?; }
    for email in emails { sqlx::query!("INSERT INTO forum_bans (email) VALUES (?) ON CONFLICT DO NOTHING", email).execute(&mut *tx).await?; }
    tx.commit().await?;
    done(&ctx, BAN.1, "The banlist has been updated successfully", BAN).await
}

#[cfg(test)]
mod tests {
    use super::addresses;

    #[test]
    fn ranges() {
        let of = |t| addresses(t).map(|a| a.join(" "));
        assert_eq!(of("1.2.3.4").as_deref(), Some("1.2.3.4"));
        assert_eq!(of("1.2.3.*").as_deref(), Some("1.2.3.*"));
        assert_eq!(of("2001:DB8::*").as_deref(), Some("2001:db8::*"));
        assert_eq!(of("1.2.3.254 - 1.2.5.1").as_deref(), Some("1.2.3.254 1.2.3.255 1.2.4.* 1.2.5.0 1.2.5.1"));
        assert_eq!(of("10.0.0.0-10.255.255.255").as_deref(), Some("10.*.*.*"));
        assert_eq!(of("0.0.0.0-255.255.255.255").map(|a| a.split(' ').count()), Some(256));
        for bad in ["*", "example.com", "1.2.3.4-1.2.3.1", "a-b", "*.*.*.*"] { assert_eq!(of(bad), None, "{bad}") }
    }
}
