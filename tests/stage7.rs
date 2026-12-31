//! Newsletter, banned addresses, referers, backup and optimization.
mod common;
use axum::{body::Body, http::{Request, StatusCode}};
use common::{PASSWORD, Page, Site};
use http_body_util::BodyExt;
use tower::ServiceExt;

fn main(p: &Page) -> &str { p.body.split("<main").nth(1).unwrap_or(&p.body) }
#[track_caller]
fn has(p: &Page, texts: &[&str]) { for t in texts { assert!(main(p).contains(t), "no {t:?} in {}", main(p)) } }
#[track_caller]
fn lacks(p: &Page, texts: &[&str]) { for t in texts { assert!(!main(p).contains(t), "{t:?} in {}", main(p)) } }
async fn from(s: &Site, ip: &str, path: &str) -> StatusCode { s.send(Request::get(path).header("x-forwarded-for", ip).body(Body::empty()).unwrap()).await.status }

#[tokio::test]
async fn newsletter() {
    let s = Site::new().await;
    let owner = s.owner().await;
    for name in ["Neo", "Trin"] { s.member(&owner, name).await; }
    sqlx::raw_sql("UPDATE users SET newsletter = username = 'Neo'").execute(&s.app.db).await.unwrap();
    has(&s.get("/admin/newsletter", &owner).await, &["(1 Subscribed Users)", "(3 Users)"]);
    let p = s.post("/admin/newsletter", &owner, "type=newsletter&subject=News+%22now%22&content=%0A%3C/textarea%3EHello").await;
    has(&p, &["<b>1</b> Users will receive this Newsletter", "News &#34;now&#34;", "&#60;/textarea&#62;Hello"]);
    lacks(&p, &["many users"]);
    assert!(s.mails().is_empty());
    has(&s.post("/admin/newsletter/send", &owner, "type=newsletter&subject=News&content=").await, &["must enter a subject"]);
    has(&s.post("/admin/newsletter/send", &owner, "type=newsletter&subject=News%0ABcc:x&content=Hello+all").await, &["The Newsletter has been sent."]);
    let m = s.mail("Hello all").await;
    assert!(m.contains("To: Neo@example.com") && m.contains("Newsletter]: News Bcc:x") && m.contains("/your-account/edit") && !m.contains("{site}"), "{m}");
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert_eq!(s.mails().len(), 1);
    has(&s.post("/admin/newsletter", &owner, "type=massmail&subject=a&content=b").await, &["ALL registered users", "<b>3</b>"]);
    has(&s.post("/admin/newsletter/send", &owner, "type=massmail&subject=All&content=Everybody").await, &["Massive Email to all registered users has been sent."]);
    for name in ["Neo", "Trin"] { s.mail(&format!("To: {name}@example.com\nSubject: [Rust-Nuke Powered Site]: All")).await; }
    s.mail("To: boss@example.com").await;
}

#[tokio::test]
async fn banned_addresses() {
    let s = Site::new().await;
    let owner = s.owner().await;
    let ban = async |form: &str| s.post("/admin/ipban", &owner, form).await;
    for (form, error) in [
        ("ip1=10&ip2=&ip3=&ip4=1", "out of range"), ("ip1=10&ip2=300&ip3=0&ip4=1", "out of range"), ("ip1=10&ip2=a&ip3=0&ip4=1", "should be numeric"), ("ip1=10&ip2=%2B1&ip3=0&ip4=1", "should be numeric"),
        ("ip1=0&ip2=1&ip3=2&ip4=3", "start with 0"), ("ip1=127&ip2=0&ip3=0&ip4=1", "localhost"), ("ip1=*&ip2=0&ip3=0&ip4=1", "should be numeric"),
        ("ip6=::1", "localhost"), ("ip6=nonsense", "not an IPv6"), ("ip6=::ffff:10.0.0.1", "not an IPv6"),
    ] { has(&ban(form).await, &[error, "IP address entered:"]) }
    // Nobody locks themselves out, not even with a whole network.
    for last in ["9", "*"] {
        let req = Request::post("/admin/ipban").header("cookie", &owner).header("x-forwarded-for", "192.0.2.9").header("content-type", "application/x-www-form-urlencoded").header("sec-fetch-site", "same-origin");
        has(&s.send(req.body(Body::from(format!("ip1=192&ip2=0&ip3=2&ip4={last}"))).unwrap()).await, &["your own IP address!"]);
    }
    assert_eq!(s.number("SELECT COUNT(*) FROM banned_ips").await, 0);

    has(&ban("ip1=198&ip2=051&ip3=100&ip4=7&reason=%3Cspam%3E").await, &["198.51.100.7</b> has been banned"]);
    ban("ip1=203&ip2=0&ip3=113&ip4=*").await;
    ban("ip6=2001:db8:1:2:3:4:5:6").await;
    for ip in ["198.51.100.7", "203.0.113.200", "2001:db8:1:2::99", "::ffff:198.51.100.7"] {
        for path in ["/", "/news", "/admin", "/backend.xml"] { assert_eq!(from(&s, ip, path).await, StatusCode::FORBIDDEN, "{ip} {path}") }
        assert_eq!(s.post_from(ip, "/login", &format!("username=Boss&user_password={PASSWORD}")).await.cookie, None);
        assert_eq!(from(&s, ip, "/static/theme.css").await, StatusCode::OK);
    }
    for ip in ["198.51.100.70", "203.0.11.3", "2001:db8:1:3::1"] { assert_eq!(from(&s, ip, "/").await, StatusCode::OK, "{ip}") }

    has(&s.get("/admin/ipban", &owner).await, &["198.51.100.7", "&#60;spam&#62;", "203.0.113.*", "2001:db8:1:2::/64"]);
    has(&s.get("/admin/ipban?ip=192.0.2.4", &owner).await, &["name=\"ip1\" class=\"field w-[28px] max-w-full\" maxlength=\"3\" value=\"192\""]);
    has(&s.get("/admin/ipban/3", &owner).await, &["value=\"2001:db8:1:2::\""]);
    s.post("/admin/ipban/1", &owner, "ip1=198&ip2=51&ip3=100&ip4=8&reason=x").await;
    assert_eq!((from(&s, "198.51.100.7", "/").await, from(&s, "198.51.100.8", "/").await), (StatusCode::OK, StatusCode::FORBIDDEN));
    // Two bans of the same address become one.
    s.post("/admin/ipban/1", &owner, "ip1=203&ip2=0&ip3=113&ip4=*&reason=x").await;
    assert_eq!(s.number("SELECT COUNT(*) FROM banned_ips").await, 2);
    has(&s.get("/admin/ipban/1/delete", &owner).await, &["UNBAN the following IP address: <b>203.0.113.*"]);
    s.post("/admin/ipban/1/delete", &owner, "").await;
    assert_eq!(from(&s, "203.0.113.200", "/").await, StatusCode::OK);
    // From the page of a member.
    s.member(&owner, "Neo").await;
    sqlx::raw_sql("UPDATE users SET last_ip = '192.0.2.4' WHERE username = 'Neo'").execute(&s.app.db).await.unwrap();
    has(&s.get("/your-account/user/Neo", &owner).await, &["/admin/ipban?ip=192.0.2.4"]);
    let helper = s.admin(&owner, "Helper", "&right=Your_Account").await;
    let p = s.get("/your-account/user/Neo", &helper).await;
    has(&p, &["Edit User"]);
    lacks(&p, &["/admin/ipban"]);
}

#[tokio::test]
async fn referers() {
    let s = Site::new().await;
    let owner = s.owner().await;
    let visit = async |referer: &str| s.send(Request::get("/").header("host", "nuke.example").header("referer", referer).body(Body::empty()).unwrap()).await;
    for url in ["https://a.example/x?q=%3Cb%3E", "https://a.example/x?q=%3Cb%3E", "http://nuke.example/news", "http://localhost:8080/top", "javascript:alert(1)", "", "https://", "http://b.example/\"><script>"] { visit(url).await; }
    assert_eq!(s.number("SELECT COUNT(*) FROM referers").await, 2);
    let p = s.get("/admin/referers", &owner).await;
    has(&p, &["href=\"https://a.example/x?q=%3Cb%3E\"", "noreferrer"]);
    lacks(&p, &["<script>", "javascript:"]);
    s.app.change_settings(|s| s.http_ref_max = 3).await.unwrap();
    for i in 0..5 { visit(&format!("https://c.example/{i}")).await; }
    assert_eq!((s.number("SELECT COUNT(*) FROM referers").await, s.number("SELECT COUNT(*) FROM referers WHERE url LIKE '%/4'").await), (3, 1));
    s.app.change_settings(|s| s.http_ref = false).await.unwrap();
    visit("https://d.example/").await;
    assert_eq!(s.number("SELECT COUNT(*) FROM referers WHERE url LIKE '%d.example%'").await, 0);
    assert_eq!(s.post("/admin/referers", &owner, "").await.location, "/admin");
    assert_eq!(s.number("SELECT COUNT(*) FROM referers").await, 0);
}

#[tokio::test]
async fn backup_can_be_used() {
    let s = Site::new().await;
    let owner = s.owner().await;
    s.member(&owner, "Neo").await;
    let res = rust_nuke::web::router(s.app.clone()).oneshot(Request::get("/admin/backup").header("cookie", &owner).body(Body::empty()).unwrap()).await.unwrap();
    assert!(res.headers()["content-disposition"].to_str().unwrap().starts_with("attachment; filename=\"rustnuke-20"));
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    // Nothing is left behind.
    assert!(std::fs::read_dir(&s.dir).unwrap().all(|f| !f.unwrap().file_name().to_string_lossy().starts_with("backup")));
    // A new site starts from the copy.
    let other = Site::new().await;
    std::fs::create_dir_all(other.dir.join("restored")).unwrap();
    std::fs::write(other.dir.join("restored/rustnuke.db"), bytes).unwrap();
    let db = rust_nuke::db::open(&other.dir.join("restored/rustnuke.db")).await.unwrap();
    assert_eq!(sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM users").fetch_one(&db).await.unwrap(), 2);
    assert_eq!(sqlx::query_scalar::<_, String>("PRAGMA integrity_check").fetch_one(&db).await.unwrap(), "ok");
}

#[tokio::test]
async fn optimization() {
    let s = Site::new().await;
    let owner = s.owner().await;
    sqlx::raw_sql("WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 500) INSERT INTO referers (url) SELECT 'https://a.example/' || i || hex(randomblob(500)) FROM n; DELETE FROM referers")
        .execute(&s.app.db).await.unwrap();
    let size = async || s.number("SELECT page_count * page_size FROM pragma_page_count, pragma_page_size").await;
    let before = size().await;
    let p = s.get("/admin/optimize", &owner).await;
    has(&p, &["<b>(deleted data)</b>", "Optimized!", "Already optimized", ">users<", "You have run this script: 1 times"]);
    lacks(&p, &["Total Space Saved: 0 Kb"]);
    assert!(size().await < before / 2);
    has(&s.get("/admin/optimize", &owner).await, &["You have run this script: 2 times", "Total Space Saved: "]);
    assert_eq!(s.get("/", "").await.status, StatusCode::OK);
}
