//! Drives the whole site through its router, each test with its own empty database.
use axum::{body::Body, http::{Request, StatusCode, header}};
use http_body_util::BodyExt;
use rust_nuke::{App, blocks, config::Config, db::now, web};
use std::sync::atomic::{AtomicU32, Ordering};
use tower::ServiceExt;

struct Page { status: StatusCode, body: String, location: String, cookie: Option<String> }
struct Site { app: App, dir: std::path::PathBuf }
impl Drop for Site { fn drop(&mut self) { std::fs::remove_dir_all(&self.dir).ok(); } }

const PASSWORD: &str = "correct horse";

impl Site {
    async fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!("rustnuke-test-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        let config = Config { addr: "127.0.0.1:0".parse().unwrap(), data_dir: dir.clone(), trust_proxy: true };
        Self { app: App::new(config).await.unwrap(), dir }
    }
    async fn send(&self, req: Request<Body>) -> Page {
        let res = web::router(self.app.clone()).oneshot(req).await.unwrap();
        let get = |n| res.headers().get(n).map(|v| v.to_str().unwrap().to_owned());
        let (status, location) = (res.status(), get(header::LOCATION).unwrap_or_default());
        let cookie = get(header::SET_COOKIE).map(|c| c.split(';').next().unwrap().to_owned());
        let body = String::from_utf8_lossy(&res.into_body().collect().await.unwrap().to_bytes()).into_owned();
        Page { status, body, location, cookie }
    }
    async fn get(&self, path: &str, cookie: &str) -> Page {
        self.send(Request::get(path).header("cookie", cookie).body(Body::empty()).unwrap()).await
    }
    async fn post(&self, path: &str, cookie: &str, form: &str) -> Page {
        self.send(Request::post(path).header("cookie", cookie).header("content-type", "application/x-www-form-urlencoded")
            .header("sec-fetch-site", "same-origin").body(Body::from(form.to_owned())).unwrap()).await
    }
    /// Creates the Super User; returns the session cookie.
    async fn owner(&self) -> String {
        let p = self.post("/admin/first", "", &format!("name=Boss&email=boss@example.com&pwd={PASSWORD}")).await;
        assert_eq!((p.status, p.location.as_str()), (StatusCode::SEE_OTHER, "/admin"));
        p.cookie.unwrap()
    }
    async fn admin(&self, owner: &str, name: &str, extra: &str) -> String {
        let p = self.post("/admin/authors", owner, &format!("nickname={name}&email={name}@example.com&pwd={PASSWORD}{extra}")).await;
        assert_eq!(p.location, "/admin/authors", "{}", p.body);
        self.post("/admin/login", "", &format!("aid={name}&pwd={PASSWORD}")).await.cookie.unwrap()
    }
    async fn number(&self, sql: &'static str) -> i64 { sqlx::query_scalar(sql).fetch_one(&self.app.db).await.unwrap() }
}

#[tokio::test]
async fn first_super_user_only_once() {
    let s = Site::new().await;
    let p = s.get("/admin", "").await;
    assert_eq!(p.status, StatusCode::UNAUTHORIZED);
    assert!(p.body.contains("There are no Administrators Accounts yet"));
    let p = s.post("/admin/first", "", "name=Boss&email=boss@example.com&pwd=short").await;
    assert!(p.body.contains("at least 8 characters"));
    assert_eq!(s.number("SELECT COUNT(*) FROM users").await, 0);

    let owner = s.owner().await;
    let p = s.get("/admin", &owner).await;
    assert!(p.body.contains("Administration Menu") && p.body.contains("Modules Administration"));
    s.post("/admin/first", "", &format!("name=Thief&email=t@example.com&pwd={PASSWORD}")).await;
    assert_eq!(s.number("SELECT COUNT(*) FROM admins").await, 1);
    assert!(s.get("/admin", "").await.body.contains("Administration System Login"));
}

#[tokio::test]
async fn sign_in_and_out() {
    let s = Site::new().await;
    s.owner().await;
    assert_eq!(s.post("/login", "", "username=Boss&user_password=wrong").await.status, StatusCode::UNAUTHORIZED);
    let member = s.post("/login", "", &format!("username=boss&user_password={PASSWORD}")).await.cookie.unwrap();
    assert!(s.get("/", &member).await.body.contains("You are logged as"));
    // Being signed in does not open the administration: the password is asked again.
    assert_eq!(s.get("/admin", &member).await.status, StatusCode::UNAUTHORIZED);
    let admin = s.post("/admin/login", &member, &format!("aid=Boss&pwd={PASSWORD}")).await.cookie.unwrap();
    assert_ne!(member, admin);
    assert!(!s.get("/", &member).await.body.contains("You are logged as"), "the old session is over");
    assert_eq!(s.get("/admin", &admin).await.status, StatusCode::OK);
    s.get("/admin/logout", &admin).await;
    assert_eq!(s.get("/admin", &admin).await.status, StatusCode::UNAUTHORIZED);
    assert!(s.get("/", &admin).await.body.contains("You are logged as"));
    s.get("/logout", &admin).await;
    assert!(!s.get("/", &admin).await.body.contains("You are logged as"));
}

#[tokio::test]
async fn idle_administration_closes() {
    let s = Site::new().await;
    let owner = s.owner().await;
    let old = now() - 3 * 3600;
    sqlx::query("UPDATE sessions SET last_seen = ?, admin_seen = ?").bind(old).bind(old).execute(&s.app.db).await.unwrap();
    assert_eq!(s.get("/admin", &owner).await.status, StatusCode::UNAUTHORIZED);
    assert!(s.get("/", &owner).await.body.contains("You are logged as"));
}

#[tokio::test]
async fn too_many_wrong_passwords() {
    let s = Site::new().await;
    s.owner().await;
    let from = |ip: &str, password: &str| Request::post("/admin/login").header("content-type", "application/x-www-form-urlencoded")
        .header("x-forwarded-for", format!("1.2.3.4, {ip}")).body(Body::from(format!("aid=Boss&pwd={password}"))).unwrap();
    for _ in 0..10 { assert!(s.send(from("10.0.0.1", "wrong")).await.body.contains("Login Incorrect")) }
    assert!(s.send(from("10.0.0.1", PASSWORD)).await.body.contains("Too many failed attempts"));
    assert_eq!(s.send(from("10.0.0.2", PASSWORD)).await.status, StatusCode::SEE_OTHER);
}

#[tokio::test]
async fn forms_from_other_sites_are_refused() {
    let s = Site::new().await;
    let owner = s.owner().await;
    let send = |name: &'static str, value: &'static str| Request::post("/admin/preferences").header("cookie", &owner).header("host", "nuke.test")
        .header("content-type", "application/x-www-form-urlencoded").header(name, value).body(Body::from("site_name=Hacked")).unwrap();
    assert_eq!(s.send(send("sec-fetch-site", "cross-site")).await.status, StatusCode::FORBIDDEN);
    assert_eq!(s.send(send("origin", "https://evil.test")).await.status, StatusCode::FORBIDDEN);
    assert_ne!(s.app.settings().site_name, "Hacked");
    assert_eq!(s.send(send("origin", "https://nuke.test")).await.status, StatusCode::SEE_OTHER);
}

const SUPER_PAGES: &[&str] = &["/admin/preferences", "/admin/modules", "/admin/modules/News", "/admin/modules/FAQ/home", "/admin/blocks", "/admin/blocks/1",
    "/admin/blocks/1/show", "/admin/blocks/1/status", "/admin/headlines", "/admin/headlines/1", "/admin/headlines/1/delete", "/admin/messages",
    "/admin/messages/1", "/admin/messages/1/delete", "/admin/authors", "/admin/authors/1", "/admin/backup"];

#[tokio::test]
async fn rights_of_administrators() {
    let s = Site::new().await;
    let owner = s.owner().await;
    let editor = s.admin(&owner, "Editor", "&right=News").await;
    for path in SUPER_PAGES {
        assert_eq!(s.get(path, &owner).await.status, StatusCode::OK, "{path}");
        assert_eq!(s.get(path, &editor).await.status, StatusCode::FORBIDDEN, "{path}");
        assert_eq!(s.get(path, "").await.status, StatusCode::UNAUTHORIZED, "{path}");
    }
    assert_eq!(s.get("/admin/news", &editor).await.status, StatusCode::OK);
    assert_eq!(s.get("/admin/downloads", &editor).await.status, StatusCode::FORBIDDEN);
    for (path, form) in [("/admin/preferences", "site_name=X"), ("/admin/modules/FAQ/status", "active=0"), ("/admin/blocks", "title=X&content=X"),
        ("/admin/blocks/1/delete", ""), ("/admin/messages", "title=X&content=X&expire=0&view=all"), ("/admin/authors/1", "nickname=X"), ("/admin/authors/1/delete", "")] {
        assert_eq!(s.post(path, &editor, form).await.status, StatusCode::FORBIDDEN, "{path}");
    }
    // Other Super Users cannot touch the owner.
    let deputy = s.admin(&owner, "Deputy", "&super=1").await;
    assert_eq!(s.get("/admin/authors/1", &deputy).await.status, StatusCode::FORBIDDEN);
    s.post("/admin/authors/1/delete", &owner, "").await;
    assert_eq!(s.number("SELECT COUNT(*) FROM admins WHERE is_owner").await, 1);
}

#[tokio::test]
async fn managing_administrators() {
    let s = Site::new().await;
    let owner = s.owner().await;
    let editor = s.admin(&owner, "Editor", "&right=News&right=FAQ&right=Nonsense").await;
    assert_eq!(s.number("SELECT COUNT(*) FROM admin_modules").await, 2);
    assert!(s.post("/admin/authors", &owner, "nickname=editor").await.body.contains("administrator already"));
    let p = s.post("/admin/authors/2", &owner, "nickname=Editor&email=e@example.com&right=News&pwd=another+one&pwd2=another+one").await;
    assert_eq!(p.location, "/admin/authors");
    assert_eq!(s.get("/admin", &editor).await.status, StatusCode::UNAUTHORIZED, "a new password ends old sessions");
    let editor = s.post("/admin/login", "", "aid=Editor&pwd=another+one").await.cookie.unwrap();
    s.post("/admin/authors/2/delete", &owner, "").await;
    assert_eq!(s.get("/admin", &editor).await.status, StatusCode::UNAUTHORIZED);
    assert!(s.get("/", &editor).await.body.contains("You are logged as"), "the member account stays");
    // Giving the rights back needs only the nickname and keeps the member's password.
    s.post("/admin/authors", &owner, "nickname=Editor&right=News&pwd=ignored+password").await;
    assert_eq!(s.post("/admin/login", "", "aid=Editor&pwd=another+one").await.status, StatusCode::SEE_OTHER);
}

#[tokio::test]
async fn module_access() {
    let s = Site::new().await;
    let owner = s.owner().await;
    let member = s.post("/login", "", &format!("username=Boss&user_password={PASSWORD}")).await.cookie.unwrap();
    assert_eq!(s.get("/faq", "").await.status, StatusCode::OK);
    assert_eq!(s.get("/no-such-page", "").await.status, StatusCode::NOT_FOUND);
    for (view, guest, user) in [("members", 403, 200), ("admins", 403, 403), ("subscribers", 403, 403), ("all", 200, 200)] {
        s.post("/admin/modules/FAQ", &owner, &format!("custom_title=Questions&view={view}&inmenu=1")).await;
        assert_eq!(s.get("/faq", "").await.status, guest, "{view}");
        assert_eq!(s.get("/faq", &member).await.status, user, "{view}");
        assert_eq!(s.get("/faq", &owner).await.status, StatusCode::OK, "{view}");
    }
    assert!(s.get("/", "").await.body.contains(">Questions</a>"));
    s.post("/admin/modules/FAQ/status", &owner, "active=0").await;
    assert!(s.get("/faq", "").await.body.contains("Sorry, this Module isn't active!") || s.get("/faq", "").await.body.contains("Sorry, this Module isn&#39;t active!"));
    assert!(!s.get("/", "").await.body.contains(">Questions</a>"));
    // The homepage module cannot be closed; making a module the homepage opens it.
    s.post("/admin/modules/News/status", &owner, "active=0").await;
    assert_eq!(s.number("SELECT active FROM modules WHERE name = 'News'").await, 1);
    s.post("/admin/modules/FAQ/home", &owner, "").await;
    assert_eq!(s.app.settings().home_module, "FAQ");
    assert_eq!(s.get("/faq", "").await.status, StatusCode::OK);
}

#[tokio::test]
async fn preferences() {
    let s = Site::new().await;
    let owner = s.owner().await;
    s.post("/admin/preferences", &owner, "site_name=My+%3CSite%3E&top=7&min_pass=0&home_module=FAQ&site_url=javascript:x&foot1=%3Cb%3Efoot%3C/b%3E&anon_post=1").await;
    let set = s.app.settings();
    assert_eq!((set.site_name.as_str(), set.top, set.min_pass, set.home_module.as_str(), set.anon_post), ("My <Site>", 10, 8, "News", true));
    assert!(set.site_url.starts_with("http"));
    let home = s.get("/", "").await.body;
    assert!(home.contains("<b>foot</b>") && !home.contains("My <Site>"));
    // They survive a restart.
    let again = App::new(s.app.config.clone()).await.unwrap();
    assert_eq!(again.settings().site_name, "My <Site>");
}

#[tokio::test]
async fn blocks_admin() {
    let s = Site::new().await;
    let owner = s.owner().await;
    let add = async |form: &str| {
        assert_eq!(s.post("/admin/blocks", &owner, form).await.location, "/admin/blocks");
        s.number("SELECT MAX(id) FROM blocks").await
    };
    let a = add("title=First&content=%3Ci%3Eone%3C/i%3E&bposition=right&active=1&view=all&subscription=1").await;
    let b = add("title=Guestbox&content=two&bposition=right&active=1&view=guests&subscription=1&expire=2&action=1").await;
    let home = s.get("/", "").await.body;
    assert!(home.contains("<i>one</i>") && home.contains("Guestbox"));
    assert!(!s.get("/faq", "").await.body.contains("<i>one</i>"), "right blocks are for the homepage");
    let member = s.post("/login", "", &format!("username=Boss&user_password={PASSWORD}")).await.cookie.unwrap();
    assert!(!s.get("/", &member).await.body.contains("Guestbox"));

    let weights = async || -> Vec<(i64, i64)> {
        sqlx::query_as("SELECT id, weight FROM blocks WHERE position = 'right' ORDER BY weight").fetch_all(&s.app.db).await.unwrap()
    };
    let before = weights().await;
    s.post(&format!("/admin/blocks/{b}/move"), &owner, "to=up").await;
    let after = weights().await;
    assert_eq!(after.iter().map(|w| w.1).collect::<Vec<_>>(), (1..=before.len() as i64).collect::<Vec<_>>());
    let place = |list: &[(i64, i64)], id| list.iter().position(|w| w.0 == id).unwrap();
    assert!(place(&before, a) < place(&before, b) && place(&after, b) < place(&after, a));

    s.post(&format!("/admin/blocks/{a}/status"), &owner, "active=0").await;
    assert!(!s.get("/", "").await.body.contains("<i>one</i>"));
    // Expired blocks are gone at once, and removed by the upkeep.
    sqlx::query("UPDATE blocks SET expires_at = 1 WHERE id = ?").bind(b).execute(&s.app.db).await.unwrap();
    assert!(!s.get("/", "").await.body.contains("Guestbox"));
    blocks::upkeep(&s.app).await.unwrap();
    assert!(blocks_ids(&s).await.iter().all(|id| *id != b));
    // System blocks cannot be deleted; an unreadable feed is not accepted.
    let system = s.number("SELECT id FROM blocks WHERE kind = 'system' LIMIT 1").await;
    s.post(&format!("/admin/blocks/{system}/delete"), &owner, "").await;
    assert!(blocks_ids(&s).await.contains(&system));
    let count = blocks_ids(&s).await.len();
    for url in ["http://127.0.0.1:1/feed", "file:///etc/passwd"] {
        assert!(s.post("/admin/blocks", &owner, &format!("title=Feed&url={url}")).await.body.contains("There is a problem with the RSS file URL"));
    }
    assert_eq!(blocks_ids(&s).await.len(), count);
}
async fn blocks_ids(s: &Site) -> Vec<i64> { sqlx::query_scalar("SELECT id FROM blocks").fetch_all(&s.app.db).await.unwrap() }

#[tokio::test]
async fn feeds() {
    // A real little server with a feed that tries to smuggle in script.
    let feed = r#"<rss version="2.0"><channel><title>T</title><link>http://a.test/</link><item><title>&lt;script&gt;x</title><link>http://a.test/1</link></item>
        <item><title>bad</title><link>javascript:alert(1)</link></item></channel></rss>"#;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, axum::Router::new().route("/", axum::routing::get(async move || feed))).await });
    let html = blocks::fetch_feed(&reqwest::Client::new(), &url).await.unwrap();
    assert!(html.contains("http://a.test/1") && !html.contains("<script") && !html.contains("javascript:"), "{html}");
}

#[tokio::test]
async fn messages() {
    let s = Site::new().await;
    let owner = s.owner().await;
    s.post("/admin/messages", &owner, "title=Hello&content=%3Cu%3Etext%3C/u%3E&expire=86400&active=1&view=members").await;
    assert!(s.get("/", &owner).await.body.contains("<u>text</u>") && s.get("/", &owner).await.body.contains("Expires in 24 hours"));
    assert!(!s.get("/", "").await.body.contains("<u>text</u>"));
    sqlx::query("UPDATE messages SET created_at = 1 WHERE title = 'Hello'").execute(&s.app.db).await.unwrap();
    assert!(!s.get("/", &owner).await.body.contains("<u>text</u>"));
    blocks::upkeep(&s.app).await.unwrap();
    assert_eq!(s.number("SELECT active FROM messages WHERE title = 'Hello'").await, 0);
    let id = s.number("SELECT id FROM messages WHERE title = 'Hello'").await;
    s.post(&format!("/admin/messages/{id}"), &owner, "title=Hello&content=again&expire=86400&active=1&view=all").await;
    assert!(s.get("/", "").await.body.contains("again"), "switching it on restarts its time");
    s.post(&format!("/admin/messages/{id}/delete"), &owner, "").await;
    assert!(!s.get("/", "").await.body.contains("again"));
}

/// Every link, form, picture and style class on the pages leads somewhere.
#[tokio::test]
async fn pages_are_sound() {
    let s = Site::new().await;
    let owner = s.owner().await;
    let css: String = ["static/theme.css", "static/app.css"].map(|f| std::fs::read_to_string(f).unwrap()).concat().replace('\\', "");
    let links = regex::Regex::new(r#"(?:href|src)="(/[^"]*)""#).unwrap();
    let classes = regex::Regex::new(r#"class="([^"]*)""#).unwrap();
    let mut seen = std::collections::HashSet::new();
    for path in SUPER_PAGES.iter().chain(&["/", "/admin", "/faq"]) {
        let body = s.get(path, &owner).await.body;
        for c in classes.captures_iter(&body).flat_map(|c| c.get(1).unwrap().as_str().split_whitespace()) {
            assert!(css.contains(&format!(".{c}")), "{path}: no style for class {c}");
        }
        for l in links.captures_iter(&body) { seen.insert(l[1].replace("&#38;", "&")); }
    }
    for link in seen.iter().filter(|l| !l.ends_with("/logout")) {
        assert_eq!(s.get(link, &owner).await.status, StatusCode::OK, "{link}");
    }
}
