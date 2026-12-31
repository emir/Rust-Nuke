//! Banners: clients, their banners, where they appear, plans and terms. For Super Users only, as banners can hold any HTML.
use super::go;
use crate::{
    advertising::{Banner, Client, Plan, UNITS, banners, client_by_id, plans}, auth, blocks::web_url, ctx::{Ctx, Fields, SuperCtx}, db::{self, now}, error::Result, i18n::{filters, t},
    members::{cut, valid_email}, web,
};
use askama::Template;
use axum::{Router, extract::Path, routing::{get, post}};

pub const MODULE: &str = "Advertising";
const HOME: &str = "/admin/advertising";
const PLANS: &str = "/admin/advertising/plans";
const POSITIONS: &str = "/admin/advertising/positions";

pub fn router() -> Router {
    Router::new()
        .route("/advertising", get(list))
        .route("/advertising/add", get(new).post(add))
        .route("/advertising/{id}", get(edit).post(save))
        .route("/advertising/{id}/toggle", post(toggle))
        .route("/advertising/{id}/delete", get(ask_delete).post(delete))
        .route("/advertising/clients/add", get(new_client).post(add_client))
        .route("/advertising/clients/{id}", get(edit_client).post(save_client))
        .route("/advertising/clients/{id}/delete", get(ask_delete_client).post(delete_client))
        .route("/advertising/positions", get(positions).post(add_position))
        .route("/advertising/positions/{number}", get(edit_position).post(save_position))
        .route("/advertising/positions/{number}/delete", get(ask_delete_position).post(delete_position))
        .route("/advertising/terms", get(terms).post(save_terms))
        .route("/advertising/plans", get(plan_list).post(add_plan))
        .route("/advertising/plans/{id}", get(edit_plan).post(save_plan))
        .route("/advertising/plans/{id}/toggle", post(toggle_plan))
        .route("/advertising/plans/{id}/delete", get(ask_delete_plan).post(delete_plan))
}

#[derive(Template)]
#[template(path = "admin/advertising/frame.html")]
struct Frame { main: bool, clients: bool, module_off: bool, body: String }
async fn page(ctx: &Ctx, main: bool, body: impl Template) -> Result {
    let r = sqlx::query!(
        r#"SELECT EXISTS (SELECT 1 FROM ad_clients) AS "clients!: bool", NOT EXISTS (SELECT 1 FROM modules WHERE name = 'Advertising' AND active) AS "module_off!: bool""#
    ).fetch_one(&ctx.app.db).await?;
    ctx.page(&t("Banners Administration"), Frame { main, clients: r.clients, module_off: r.module_off, body: body.render()? }).await
}

/// Something was wrong with a form.
#[derive(Template)]
#[template(path = "admin/advertising/problem.html")]
struct Problem<'a> { title: &'a str, texts: &'a [&'a str], back: &'a str }
async fn problem(ctx: &Ctx, title: &str, texts: &[&str], back: &str) -> Result { page(ctx, false, Problem { title, texts, back }).await }

/// "Are you sure?" below something to look at.
#[derive(Template)]
#[template(path = "admin/advertising/ask.html")]
struct Ask { title: String, text: &'static str, no: &'static str }

// ---- banners

#[derive(Clone)]
pub struct Position { number: i64, name: String, ads: i64 }
async fn all_positions(ctx: &Ctx) -> Result<Vec<Position>> {
    Ok(sqlx::query_as!(Position, r#"SELECT number, name, (SELECT COUNT(*) FROM banners WHERE position = number) AS "ads!: i64" FROM ad_positions ORDER BY number"#).fetch_all(&ctx.app.db).await?)
}
struct ClientRow { id: i64, name: String, contact: String, email: String, active: i64, inactive: i64 }
async fn clients(ctx: &Ctx) -> Result<Vec<ClientRow>> {
    Ok(sqlx::query_as!(ClientRow,
        r#"SELECT id, name, contact, email, (SELECT COUNT(*) FROM banners WHERE client_id = c.id AND active) AS "active!: i64", (SELECT COUNT(*) FROM banners WHERE client_id = c.id AND NOT active) AS "inactive!: i64"
           FROM ad_clients c ORDER BY name COLLATE NOCASE, id"#
    ).fetch_all(&ctx.app.db).await?)
}

#[derive(Template)]
#[template(path = "admin/advertising/list.html")]
struct List { active: Vec<Banner>, inactive: Vec<Banner>, clients: Vec<ClientRow>, positions: Vec<Position> }
impl List {
    fn client(&self, b: &Banner) -> &str { self.clients.iter().find(|c| c.id == b.client_id).map_or("", |c| &c.name) }
    fn position(&self, b: &Banner) -> &str { self.positions.iter().find(|p| p.number == b.position).map_or("", |p| &p.name) }
}
async fn list(SuperCtx(ctx): SuperCtx) -> Result {
    let (active, inactive) = banners!("ORDER BY id").fetch_all(&ctx.app.db).await?.into_iter().partition(|b| b.active);
    page(&ctx, true, List { active, inactive, clients: clients(&ctx).await?, positions: all_positions(&ctx).await? }).await
}

async fn find(ctx: &Ctx, id: i64) -> Result<Banner> {
    match banners!("WHERE id = ?", id).fetch_optional(&ctx.app.db).await? { Some(b) => Ok(b), None => Err(web::not_found(ctx).await?.into()) }
}

/// What the forms for a banner have in common.
struct Input { client: i64, name: String, code: Option<String>, image: String, width: i64, height: i64, click: String, alt: String, position: i64, active: bool }
impl Input {
    /// Nothing if something needed is missing or makes no sense.
    async fn read(ctx: &Ctx, form: &Fields, is_code: bool) -> Result<Option<Self>> {
        // Another site, or a file of this one. "http://" is what the form starts with.
        let address = |name| {
            let url = cut(form.get(name), 500);
            let here = url.starts_with('/') && !url[1..].starts_with(['/', '\\']);
            if url.is_empty() || url == "http://" { Some(String::new()) } else if web_url(&url) || here { Some(url) } else { None }
        };
        let size = |name| if is_code { 0 } else { form.int(name) };
        let (client, position) = (form.int("cid"), form.get("position").parse().unwrap_or(-1));
        let known = sqlx::query_scalar!(
            r#"SELECT EXISTS (SELECT 1 FROM ad_clients WHERE id = ?) AND EXISTS (SELECT 1 FROM ad_positions WHERE number = ?) AS "ok!: bool""#, client, position
        ).fetch_one(&ctx.app.db).await?;
        let (Some(image), Some(click)) = (if is_code { Some(String::new()) } else { address("imageurl") }, if is_code { Some(String::new()) } else { address("clickurl") }) else { return Ok(None) };
        let b = Self {
            client, position, name: cut(form.get("adname"), 50), code: is_code.then(|| form.get("ad_code").to_owned()), image, click, width: size("ad_width"), height: size("ad_height"),
            alt: if is_code { String::new() } else { cut(form.get("alttext"), 255) }, active: form.yes("active"),
        };
        let complete = known && !b.name.is_empty() && match &b.code { Some(c) => !c.is_empty(), None => !b.image.is_empty() && (1..=5000).contains(&b.width) && (1..=5000).contains(&b.height) };
        Ok(complete.then_some(b))
    }
}

#[derive(Template)]
#[template(path = "admin/advertising/add.html")]
struct Add { clients: Vec<ClientRow>, positions: Vec<Position> }
async fn new(SuperCtx(ctx): SuperCtx) -> Result {
    let clients = clients(&ctx).await?;
    if clients.is_empty() { return problem(&ctx, "Add a New Banner", &["There isn't any Advertising Client.", "Please create a new client before add banners."], HOME).await }
    page(&ctx, false, Add { clients, positions: all_positions(&ctx).await? }).await
}
async fn add(SuperCtx(ctx): SuperCtx, form: Fields) -> Result {
    let bad = async || problem(&ctx, "", &["Banner Information is Incomplete!"], "/admin/advertising/add").await;
    let purchased = match form.get("imptotal") { "" => 0, n => match n.parse::<i64>() { Ok(n) if n >= 0 => n, _ => return bad().await } };
    let Some(b) = Input::read(&ctx, &form, form.get("ad_class") == "code").await? else { return bad().await };
    let now = now();
    sqlx::query!(
        "INSERT INTO banners (client_id, position, name, code, image_url, width, height, click_url, alt, purchased, active, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        b.client, b.position, b.name, b.code, b.image, b.width, b.height, b.click, b.alt, purchased, b.active, now
    ).execute(&ctx.app.db).await?;
    go(HOME)
}

#[derive(Template)]
#[template(path = "admin/advertising/edit.html")]
struct Edit { b: Banner, clients: Vec<ClientRow>, positions: Vec<Position> }
async fn edit(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>) -> Result {
    page(&ctx, false, Edit { b: find(&ctx, id).await?, clients: clients(&ctx).await?, positions: all_positions(&ctx).await? }).await
}
/// A banner without impressions left stays inactive.
async fn used_up(ctx: &Ctx, id: i64) -> Result { problem(ctx, "", &["This banner has no impressions left.", "Add more impressions to activate it."], &format!("{HOME}/{id}")).await }
async fn save(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>, form: Fields) -> Result {
    let old = find(&ctx, id).await?;
    let back = format!("{HOME}/{id}");
    let bad = async || problem(&ctx, "", &["Banner Information is Incomplete!"], &back).await;
    let Some(b) = Input::read(&ctx, &form, old.code.is_some()).await? else { return bad().await };
    // How many impressions are added; X: no limit from now on.
    let (more, endless) = match form.get("impadded") { "" => (0, false), "x" | "X" => (0, true), n => match n.parse::<i64>() { Ok(n) if (0..=1_000_000_000_000).contains(&n) => (n, false), _ => return bad().await } };
    // One statement, as banners are shown and counted in the meantime.
    let saved = sqlx::query!(
        r#"UPDATE banners SET client_id = ?1, position = ?2, name = ?3, code = ?4, image_url = ?5, width = ?6, height = ?7, click_url = ?8, alt = ?9,
             purchased = CASE WHEN ?10 THEN 0 WHEN ?11 = 0 THEN purchased WHEN purchased = 0 THEN made + ?11 ELSE purchased + ?11 END,
             active = ?12 AND (?10 OR ?11 > 0 AND (purchased = 0 OR made < purchased + ?11) OR ?11 = 0 AND (purchased = 0 OR made < purchased))
           WHERE id = ?13 RETURNING active"#,
        b.client, b.position, b.name, b.code, b.image, b.width, b.height, b.click, b.alt, endless, more, b.active, id
    ).fetch_one(&ctx.app.db).await?;
    if b.active && !saved.active { return used_up(&ctx, id).await }
    go(HOME)
}
async fn toggle(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>) -> Result {
    let b = find(&ctx, id).await?;
    let done = sqlx::query!("UPDATE banners SET active = NOT active WHERE id = ? AND (active OR purchased = 0 OR made < purchased)", id).execute(&ctx.app.db).await?;
    if done.rows_affected() == 0 && !b.active { return used_up(&ctx, id).await }
    go(HOME)
}

#[derive(Template)]
#[template(path = "admin/advertising/delete.html")]
struct Delete { b: Banner, client: String }
async fn ask_delete(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>) -> Result {
    let b = find(&ctx, id).await?;
    let client = client_by_id(&ctx, b.client_id).await?.map(|c| c.name).unwrap_or_default();
    page(&ctx, false, Delete { b, client }).await
}
async fn delete(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>) -> Result {
    sqlx::query!("DELETE FROM banners WHERE id = ?", id).execute(&ctx.app.db).await?;
    go(HOME)
}

// ---- clients

struct ClientInput { name: String, contact: String, email: String, login: String, info: String }
impl ClientInput {
    fn read(form: &Fields) -> Self {
        let get = |name| cut(form.get(name), 60).replace(['\r', '\n'], " ");
        Self { name: get("name"), contact: get("contact"), email: cut(form.get("email"), 255), login: get("login"), info: cut(form.get("extrainfo"), 10_000) }
    }
    /// `own`: the client being changed, or 0.
    async fn problem(&self, ctx: &Ctx, own: i64) -> Result<Option<&'static str>> {
        if self.name.is_empty() || self.contact.is_empty() || self.login.is_empty() { return Ok(Some("One or more fields are empty. Please go back and correct the problem.")) }
        if !self.email.is_empty() && !valid_email(&self.email) { return Ok(Some("Invalid Email")) }
        let taken = sqlx::query_scalar!(r#"SELECT EXISTS (SELECT 1 FROM ad_clients WHERE login = ? AND id <> ?) AS "e!: bool""#, self.login, own).fetch_one(&ctx.app.db).await?;
        Ok(taken.then_some("This login is already in use."))
    }
}
/// The hash of a new password, or what is wrong with it.
async fn password(ctx: &Ctx, form: &Fields) -> Result<std::result::Result<String, String>> {
    let password = form.raw("passwd");
    Ok(match auth::password_problem(&password, ctx.settings.min_pass) { Some(e) => Err(e), None => Ok(auth::hash_password(password).await?) })
}

#[derive(Template)]
#[template(path = "admin/advertising/client_add.html")]
struct AddClient { password: String }
async fn new_client(SuperCtx(ctx): SuperCtx) -> Result { page(&ctx, false, AddClient { password: auth::random_text(12)? }).await }
async fn add_client(SuperCtx(ctx): SuperCtx, form: Fields) -> Result {
    let c = ClientInput::read(&form);
    let back = "/admin/advertising/clients/add";
    if let Some(text) = c.problem(&ctx, 0).await? { return problem(&ctx, "", &[text], back).await }
    let hash = match password(&ctx, &form).await? { Ok(hash) => hash, Err(text) => return problem(&ctx, "", &[&text], back).await };
    sqlx::query!("INSERT INTO ad_clients (name, contact, email, login, password_hash, info) VALUES (?, ?, ?, ?, ?, ?)", c.name, c.contact, c.email, c.login, hash, c.info).execute(&ctx.app.db).await?;
    go(HOME)
}

async fn find_client(ctx: &Ctx, id: i64) -> Result<Client> { match client_by_id(ctx, id).await? { Some(c) => Ok(c), None => Err(web::not_found(ctx).await?.into()) } }
#[derive(Template)]
#[template(path = "admin/advertising/client_edit.html")]
struct EditClient { c: Client }
async fn edit_client(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>) -> Result { page(&ctx, false, EditClient { c: find_client(&ctx, id).await? }).await }
async fn save_client(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>, form: Fields) -> Result {
    find_client(&ctx, id).await?;
    let c = ClientInput::read(&form);
    let back = format!("{HOME}/clients/{id}");
    if let Some(text) = c.problem(&ctx, id).await? { return problem(&ctx, "", &[text], &back).await }
    // An empty field keeps the password.
    let hash = if form.raw("passwd").is_empty() { None } else { match password(&ctx, &form).await? { Ok(hash) => Some(hash), Err(text) => return problem(&ctx, "", &[&text], &back).await } };
    let mut tx = db::write(&ctx.app.db).await?;
    sqlx::query!(
        "UPDATE ad_clients SET name = ?, contact = ?, email = ?, login = ?, info = ?, password_hash = COALESCE(?, password_hash) WHERE id = ?", c.name, c.contact, c.email, c.login, c.info, hash, id
    ).execute(&mut *tx).await?;
    if hash.is_some() { sqlx::query!("DELETE FROM ad_sessions WHERE client_id = ?", id).execute(&mut *tx).await?; }
    tx.commit().await?;
    go(HOME)
}

#[derive(Template)]
#[template(path = "admin/advertising/client_delete.html")]
struct DeleteClient { name: String, active: Vec<Banner> }
async fn ask_delete_client(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>) -> Result {
    let c = find_client(&ctx, id).await?;
    let active = banners!("WHERE client_id = ? AND active ORDER BY id", id).fetch_all(&ctx.app.db).await?;
    page(&ctx, false, DeleteClient { name: c.name, active }).await
}
async fn delete_client(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>) -> Result {
    sqlx::query!("DELETE FROM ad_clients WHERE id = ?", id).execute(&ctx.app.db).await?; // and all banners with it
    go(HOME)
}

// ---- positions

const NO_NAME: &[&str] = &["Advertising position name field can't be empty."];

#[derive(Template)]
#[template(path = "admin/advertising/positions.html")]
struct Positions { positions: Vec<Position>, next: i64 }
/// The first number not in use, so the page top (0) and the block (1) can be made again.
fn free(positions: &[Position]) -> i64 { (0..).find(|n| !positions.iter().any(|p| p.number == *n)).unwrap_or(0) }
async fn positions(SuperCtx(ctx): SuperCtx) -> Result {
    let positions = all_positions(&ctx).await?;
    page(&ctx, false, Positions { next: free(&positions), positions }).await
}
async fn add_position(SuperCtx(ctx): SuperCtx, form: Fields) -> Result {
    let name = cut(form.get("ad_position_name"), 60);
    if name.is_empty() { return problem(&ctx, "Add Advertising Positions", NO_NAME, POSITIONS).await }
    let number = free(&all_positions(&ctx).await?);
    sqlx::query!("INSERT INTO ad_positions (number, name) VALUES (?, ?) ON CONFLICT DO NOTHING", number, name).execute(&ctx.app.db).await?;
    go(POSITIONS)
}
async fn find_position(ctx: &Ctx, number: i64) -> Result<(Position, Vec<Position>)> {
    let (mut this, others): (Vec<_>, Vec<_>) = all_positions(ctx).await?.into_iter().partition(|p| p.number == number);
    match this.pop() { Some(p) => Ok((p, others)), None => Err(web::not_found(ctx).await?.into()) }
}
#[derive(Template)]
#[template(path = "admin/advertising/position_edit.html")]
struct EditPosition { p: Position }
async fn edit_position(SuperCtx(ctx): SuperCtx, Path(number): Path<i64>) -> Result { page(&ctx, false, EditPosition { p: find_position(&ctx, number).await?.0 }).await }
async fn save_position(SuperCtx(ctx): SuperCtx, Path(number): Path<i64>, form: Fields) -> Result {
    let name = cut(form.get("ad_position_name"), 60);
    if name.is_empty() { return problem(&ctx, "Edit Advertising Position", NO_NAME, &format!("{POSITIONS}/{number}")).await }
    sqlx::query!("UPDATE ad_positions SET name = ? WHERE number = ?", name, number).execute(&ctx.app.db).await?;
    go(POSITIONS)
}

#[derive(Template)]
#[template(path = "admin/advertising/position_delete.html")]
struct DeletePosition { p: Position, others: Vec<Position> }
const LAST: &[&str] = &["You can't delete ALL positions. At least one should be in the database.", "Edit the position if you need to change it or add a new one."];
async fn ask_delete_position(SuperCtx(ctx): SuperCtx, Path(number): Path<i64>) -> Result {
    let (p, others) = find_position(&ctx, number).await?;
    if others.is_empty() { return problem(&ctx, "Delete Ads Position", LAST, POSITIONS).await }
    page(&ctx, false, DeletePosition { p, others }).await
}
async fn delete_position(SuperCtx(ctx): SuperCtx, Path(number): Path<i64>, form: Fields) -> Result {
    let (p, others) = find_position(&ctx, number).await?;
    if others.is_empty() { return problem(&ctx, "Delete Ads Position", LAST, POSITIONS).await }
    let mut tx = db::write(&ctx.app.db).await?;
    match form.get("active") {
        "delete" => { sqlx::query!("DELETE FROM banners WHERE position = ?", number).execute(&mut *tx).await?; }
        status if p.ads > 0 => {
            let to = form.get("new_pos").parse().unwrap_or(-1);
            if !others.iter().any(|o| o.number == to) { return go(&format!("{POSITIONS}/{number}/delete")) }
            let active = match status { "1" => Some(true), "0" => Some(false), _ => None };
            sqlx::query!("UPDATE banners SET position = ?1, active = COALESCE(?2, active) AND (purchased = 0 OR made < purchased) WHERE position = ?3", to, active, number).execute(&mut *tx).await?;
        }
        _ => {}
    }
    sqlx::query!("DELETE FROM ad_positions WHERE number = ?", number).execute(&mut *tx).await?;
    tx.commit().await?;
    go(POSITIONS)
}

// ---- terms

#[derive(Template)]
#[template(path = "admin/advertising/terms.html")]
struct Terms { body: String, country: String }
async fn terms(SuperCtx(ctx): SuperCtx) -> Result {
    let r = sqlx::query_as!(Terms, "SELECT body, country FROM ad_terms").fetch_one(&ctx.app.db).await?;
    page(&ctx, false, r).await
}
async fn save_terms(SuperCtx(ctx): SuperCtx, form: Fields) -> Result {
    let (body, country) = (form.get("terms_body"), cut(form.get("country"), 60));
    sqlx::query!("UPDATE ad_terms SET body = ?, country = ?", body, country).execute(&ctx.app.db).await?;
    go("/admin/advertising/terms")
}

// ---- plans

#[derive(Template)]
#[template(path = "admin/advertising/plans.html")]
struct Plans { plans: Vec<Plan>, new: Plan }
#[derive(Template)]
#[template(path = "admin/advertising/plan_edit.html")]
struct EditPlan { p: Plan }

fn read_plan(form: &Fields) -> Option<Plan> {
    let p = Plan {
        id: 0, name: cut(form.get("name"), 100), description: cut(form.get("description"), 10_000), quantity: cut(form.get("delivery"), 30), unit: form.int("type"),
        price: cut(form.get("price"), 30), buy_links: form.get("buy_links").into(), active: form.yes("status"),
    };
    let full = [&p.name, &p.description, &p.quantity, &p.price, &p.buy_links].iter().all(|f| !f.is_empty()) && UNITS.iter().any(|u| u.0 == p.unit);
    full.then_some(p)
}
const EMPTY: &[&str] = &["One or more fields are empty. Please go back and correct the problem."];
async fn plan_list(SuperCtx(ctx): SuperCtx) -> Result {
    let new = Plan { id: 0, name: String::new(), description: String::new(), quantity: String::new(), unit: 0, price: String::new(), buy_links: String::new(), active: true };
    page(&ctx, false, Plans { plans: plans(&ctx).await?, new }).await
}
async fn add_plan(SuperCtx(ctx): SuperCtx, form: Fields) -> Result {
    let Some(p) = read_plan(&form) else { return problem(&ctx, "", EMPTY, PLANS).await };
    sqlx::query!("INSERT INTO ad_plans (name, description, quantity, unit, price, buy_links, active) VALUES (?, ?, ?, ?, ?, ?, ?)", p.name, p.description, p.quantity, p.unit, p.price, p.buy_links, p.active)
        .execute(&ctx.app.db).await?;
    go(PLANS)
}
async fn find_plan(ctx: &Ctx, id: i64) -> Result<Plan> {
    match plans(ctx).await?.into_iter().find(|p| p.id == id) { Some(p) => Ok(p), None => Err(web::not_found(ctx).await?.into()) }
}
async fn edit_plan(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>) -> Result { page(&ctx, false, EditPlan { p: find_plan(&ctx, id).await? }).await }
async fn save_plan(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>, form: Fields) -> Result {
    let Some(p) = read_plan(&form) else { return problem(&ctx, "", EMPTY, &format!("{PLANS}/{id}")).await };
    sqlx::query!("UPDATE ad_plans SET name = ?, description = ?, quantity = ?, unit = ?, price = ?, buy_links = ?, active = ? WHERE id = ?", p.name, p.description, p.quantity, p.unit, p.price, p.buy_links, p.active, id)
        .execute(&ctx.app.db).await?;
    go(PLANS)
}
async fn toggle_plan(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>) -> Result {
    sqlx::query!("UPDATE ad_plans SET active = NOT active WHERE id = ?", id).execute(&ctx.app.db).await?;
    go(PLANS)
}
async fn ask_delete_plan(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>) -> Result {
    let p = find_plan(&ctx, id).await?;
    page(&ctx, false, Ask { title: format!("{} {}", t("Delete Ads Plan:"), p.name), text: "You are about to delete an Advertising Plan. Are you sure you want to proceed?", no: PLANS }).await
}
async fn delete_plan(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>) -> Result {
    sqlx::query!("DELETE FROM ad_plans WHERE id = ?", id).execute(&ctx.app.db).await?;
    go(PLANS)
}
