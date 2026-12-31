//! Who may come here, and where visitors come from: banned addresses and referers.
use crate::{App, error::Result, i18n::filters};
use askama::Template;
use axum::{http::StatusCode, response::{Html, IntoResponse, Response}};
use std::net::{IpAddr, Ipv6Addr};

/// The network one IPv6 visitor usually gets; single addresses change all the time.
pub fn network(ip: Ipv6Addr) -> String { format!("{}/64", Ipv6Addr::from(u128::from(ip) >> 64 << 64)) }

/// Every way a ban of this address can be written.
pub fn bans_of(ip: &str) -> [String; 2] {
    match ip.parse::<IpAddr>().map(|ip| ip.to_canonical()) {
        Ok(IpAddr::V4(ip)) => { let [a, b, c, _] = ip.octets(); [ip.to_string(), format!("{a}.{b}.{c}.*")] }
        Ok(IpAddr::V6(ip)) => [ip.to_string(), network(ip)],
        Err(_) => Default::default(),
    }
}
async fn is_banned(app: &App, ip: &str) -> Result<bool> {
    let [one, all] = bans_of(ip);
    Ok(sqlx::query_scalar!(r#"SELECT EXISTS (SELECT 1 FROM banned_ips WHERE address IN (?, ?)) AS "e!: bool""#, one, all).fetch_one(&app.db).await?)
}

#[derive(Template)]
#[template(path = "banned.html")]
struct Banned<'a> { site: &'a str }
/// The page a banned visitor gets instead of every other one.
pub async fn refuse(app: &App, ip: &str) -> Result<Option<Response>> {
    if !is_banned(app, ip).await? { return Ok(None) }
    Ok(Some((StatusCode::FORBIDDEN, Html(Banned { site: &app.settings().site_name }.render()?)).into_response()))
}

/// Remembers the page of another site that linked here. The oldest ones make room for new ones.
pub async fn remember(app: &App, referer: &str, host: &str) -> Result<()> {
    let s = app.settings();
    if !s.http_ref || referer.len() > 500 { return Ok(()) }
    let Some(from) = host_of(referer) else { return Ok(()) };
    if from.eq_ignore_ascii_case(host) || host_of(&s.site_url).is_some_and(|own| own.eq_ignore_ascii_case(from)) { return Ok(()) }
    if sqlx::query!("INSERT INTO referers (url) VALUES (?) ON CONFLICT DO NOTHING", referer).execute(&app.db).await?.rows_affected() > 0 {
        let max = s.http_ref_max;
        sqlx::query!("DELETE FROM referers WHERE id <= (SELECT id FROM referers ORDER BY id DESC LIMIT 1 OFFSET ?)", max).execute(&app.db).await?;
    }
    Ok(())
}
/// Host and port of a web address.
fn host_of(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    rest.split(['/', '?', '#']).next().filter(|h| !h.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ways_to_ban() {
        assert_eq!(bans_of("192.0.2.4"), ["192.0.2.4", "192.0.2.*"]);
        assert_eq!(bans_of("::ffff:192.0.2.4"), ["192.0.2.4", "192.0.2.*"]);
        assert_eq!(bans_of("2001:db8:1:2:3:4:5:6")[1], "2001:db8:1:2::/64");
        assert_eq!(bans_of("unknown"), ["", ""]);
    }
}
