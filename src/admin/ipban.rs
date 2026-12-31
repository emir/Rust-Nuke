//! Addresses that may not open the site.
use super::go;
use crate::{ctx::{Ctx, Fields, SuperCtx}, db::now, error::Result, i18n::{filters, t}, members::cut, text::short_date, visits::{bans_of, network}, web};
use askama::Template;
use axum::{Router, extract::{Path, Query}, routing::get};
use std::{collections::HashMap, net::Ipv6Addr};

const HOME: &str = "/admin/ipban";

pub fn router() -> Router {
    Router::new()
        .route("/ipban", get(list).post(add))
        .route("/ipban/{id}", get(edit).post(save))
        .route("/ipban/{id}/delete", get(ask).post(delete))
}

struct Ban { id: i64, address: String, reason: String, created_at: i64 }
impl Ban { fn date(&self) -> String { short_date(self.created_at, "%Y-%m-%d") } }
/// What the form shows: four numbers, or an IPv6 address.
#[derive(Default)]
struct Boxes { v4: [String; 4], v6: String }
fn boxes(address: &str) -> Boxes {
    let mut b = Boxes::default();
    if address.contains(':') { b.v6 = address.trim_end_matches("/64").into() } else { for (part, value) in b.v4.iter_mut().zip(address.split('.')) { *part = cut(value, 3) } }
    b
}

#[derive(Template)]
#[template(path = "admin/ipban/list.html")]
struct List { b: Boxes, bans: Vec<Ban> }
#[derive(Template)]
#[template(path = "admin/ipban/edit.html")]
struct Edit { b: Boxes, reason: String }
#[derive(Template)]
#[template(path = "admin/ipban/message.html")]
struct Message { error: &'static str, address: String }
#[derive(Template)]
#[template(path = "admin/ipban/delete.html")]
struct Delete { address: String }

async fn page(ctx: &Ctx, body: impl Template) -> Result { ctx.page(&t("IP Ban System"), body).await }

async fn list(SuperCtx(ctx): SuperCtx, Query(q): Query<HashMap<String, String>>) -> Result {
    let bans = sqlx::query_as!(Ban, "SELECT id, address, reason, created_at FROM banned_ips ORDER BY created_at DESC, id DESC").fetch_all(&ctx.app.db).await?;
    page(&ctx, List { b: q.get("ip").map(|ip| boxes(ip)).unwrap_or_default(), bans }).await
}

/// The address as it is stored, or what is wrong with it and what was typed.
fn read(form: &Fields, own: &str) -> std::result::Result<String, (&'static str, String)> {
    let v6 = form.get("ip6");
    let (address, local) = if v6.is_empty() {
        let parts = ["ip1", "ip2", "ip3", "ip4"].map(|name| form.get(name));
        let typed = parts.join(".");
        if parts.contains(&"") { return Err(("IP address is out of range", typed)) }
        let mut numbers = vec![];
        for (i, part) in parts.into_iter().enumerate() {
            if i == 3 && part == "*" { numbers.push(part.to_owned()); continue }
            if !part.bytes().all(|b| b.is_ascii_digit()) { return Err(("An IP address should be numeric", typed)) }
            match part.parse::<u8>() { Ok(n) => numbers.push(n.to_string()), Err(_) => return Err(("IP address is out of range", typed)) }
        }
        if numbers[0] == "0" { return Err(("An IP address can't start with 0", typed)) }
        (numbers.join("."), numbers[0] == "127")
    } else {
        let Ok(ip) = v6.trim_end_matches("/64").parse::<Ipv6Addr>() else { return Err(("This is not an IPv6 address", v6.into())) };
        // An IPv4 address in disguise belongs into the four fields.
        if ip.to_ipv4_mapped().is_some() { return Err(("This is not an IPv6 address", v6.into())) }
        (network(ip), ip.is_loopback())
    };
    if local { return Err(("You can't ban the localhost IP address", address)) }
    if bans_of(own).contains(&address) { return Err(("You can't ban your own IP address!", address)) }
    Ok(address)
}
async fn add(SuperCtx(ctx): SuperCtx, form: Fields) -> Result {
    let address = match read(&form, &ctx.ip) { Ok(a) => a, Err((error, address)) => return page(&ctx, Message { error, address }).await };
    let (reason, now) = (cut(form.get("reason"), 255), now());
    sqlx::query!("INSERT INTO banned_ips (address, reason, created_at) VALUES (?1, ?2, ?3) ON CONFLICT DO UPDATE SET reason = ?2, created_at = ?3", address, reason, now).execute(&ctx.app.db).await?;
    page(&ctx, Message { error: "", address }).await
}

async fn find(ctx: &Ctx, id: i64) -> Result<Ban> {
    match sqlx::query_as!(Ban, "SELECT id, address, reason, created_at FROM banned_ips WHERE id = ?", id).fetch_optional(&ctx.app.db).await? {
        Some(b) => Ok(b), None => Err(web::not_found(ctx).await?.into()),
    }
}
async fn edit(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>) -> Result {
    let b = find(&ctx, id).await?;
    page(&ctx, Edit { b: boxes(&b.address), reason: b.reason }).await
}
async fn save(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>, form: Fields) -> Result {
    find(&ctx, id).await?;
    let address = match read(&form, &ctx.ip) { Ok(a) => a, Err((error, address)) => return page(&ctx, Message { error, address }).await };
    let reason = cut(form.get("reason"), 255);
    // Changed to an address that is banned already: one of the two is enough.
    sqlx::query!("UPDATE OR REPLACE banned_ips SET address = ?, reason = ? WHERE id = ?", address, reason, id).execute(&ctx.app.db).await?;
    go(HOME)
}
async fn ask(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>) -> Result {
    let b = find(&ctx, id).await?;
    page(&ctx, Delete { address: b.address }).await
}
async fn delete(SuperCtx(ctx): SuperCtx, Path(id): Path<i64>) -> Result {
    sqlx::query!("DELETE FROM banned_ips WHERE id = ?", id).execute(&ctx.app.db).await?;
    go(HOME)
}
