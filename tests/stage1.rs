//! Drives the whole site through its router, each test with its own empty database.
mod common;
use axum::{body::Body, http::{Request, StatusCode}};
use common::{PASSWORD, Page, Site};
use rust_nuke::{App, blocks, db::now};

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
    "/admin/messages/1", "/admin/messages/1/delete", "/admin/authors", "/admin/authors/1", "/admin/backup",
    "/admin/advertising", "/admin/advertising/clients/add", "/admin/advertising/positions", "/admin/advertising/terms", "/admin/advertising/plans",
    "/admin/newsletter", "/admin/ipban", "/admin/ipban?ip=192.0.2.4", "/admin/referers", "/admin/optimize"];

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
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pages_are_sound() {
    let s = Site::new().await;
    let owner = s.owner().await;
    let css: String = ["static/theme.css", "static/app.css", "static/forums.css"].map(|f| std::fs::read_to_string(f).unwrap()).concat().replace('\\', "");
    let links = regex::Regex::new(r#"(?:href|src)="(/[^"]*)""#).unwrap();
    let classes = regex::Regex::new(r#"class="([^"]*)""#).unwrap();
    let mut seen = std::collections::HashSet::new();
    s.member(&owner, "Neo").await;
    s.post("/admin/groups", &owner, "name=Elite&points=100").await;
    let more = ["/", "/admin", "/faq", "/your-account", "/your-account/edit", "/your-account/edit/home", "/your-account/edit/comments", "/your-account/theme",
        "/your-account/avatars", "/your-account/user/Neo", "/admin/your-account",
        "/admin/your-account/2", "/admin/your-account/2/delete", "/admin/groups", "/admin/groups/1", "/admin/groups/1/delete", "/admin/moderation", "/admin/moderation/users",
        "/news", "/news/1", "/news/2", "/news/1?mode=nested", "/news/1?mode=flat", "/news/1/comments/1", "/news/1/reply", "/news/1/reply?to=1", "/news/1/friend", "/news/1/print",
        "/news/topic/1", "/news/category/1", "/topics", "/stories-archive", "/stories-archive/all", "/submit-news", "/surveys", "/surveys/1", "/surveys/1/results", "/surveys/2/results",
        "/admin/news", "/admin/news/1", "/admin/news/1/delete", "/admin/news/3", "/admin/news/categories/add", "/admin/news/categories/edit", "/admin/news/categories/edit?id=1",
        "/admin/news/categories/delete", "/admin/news/categories/1/move", "/admin/submissions", "/admin/submissions/1", "/admin/submissions/delete",
        "/admin/topics", "/admin/topics/1", "/admin/topics/1/delete", "/admin/topics/1/links/1", "/admin/surveys", "/admin/surveys/edit", "/admin/surveys/delete", "/admin/surveys/1", "/admin/surveys/1/delete",
        "/admin/moderation/news", "/admin/moderation/surveys", "/admin/moderation/comments/3", "/admin/moderation/comments/1/delete",
        "/forums", "/forums/1", "/forums/category/1", "/forums/topic/1", "/forums/1/new", "/forums/topic/1/reply", "/forums/post/1/edit", "/forums/post/1/delete", "/forums/1/moderate", "/forums/topic/1/split",
        "/forums/post/1/ip", "/forums/search", "/forums/search/results?keywords=text", "/forums/search/results?mode=own&show=posts", "/forums/search/users", "/forums/user/Neo", "/forums/online", "/forums/faq", "/forums/bbcode",
        "/forums/smilies", "/forums/groups", "/forums/groups/1", "/private-messages", "/private-messages/sentbox", "/private-messages/outbox", "/private-messages/savebox", "/private-messages/new", "/private-messages/1", "/private-messages/popup",
        "/admin/forums", "/admin/forums/config", "/admin/forums/massemail", "/admin/forums/avatars", "/admin/forums/users", "/admin/forums/users/1", "/admin/forums/manage", "/admin/forums/manage/new?category=1", "/admin/forums/manage/1",
        "/admin/forums/manage/1/delete", "/admin/forums/manage/category/1", "/admin/forums/manage/category/1/delete", "/admin/forums/permissions", "/admin/forums/permissions/1", "/admin/forums/permissions/1?mode=advanced",
        "/admin/forums/prune", "/admin/forums/prune/1", "/admin/forums/groups", "/admin/forums/groups/new", "/admin/forums/groups/1", "/admin/forums/groupperms", "/admin/forums/groupperms/1", "/admin/forums/groupperms/1?mode=advanced",
        "/admin/forums/userperms", "/admin/forums/userperms/1", "/admin/forums/ranks", "/admin/forums/ranks/1", "/admin/forums/smilies", "/admin/forums/smilies/1", "/admin/forums/smilies/import", "/admin/forums/words", "/admin/forums/words/1",
        "/admin/forums/disallow", "/admin/forums/ban",
        "/downloads", "/downloads/category/1", "/downloads/new", "/downloads/popular", "/downloads/top-rated", "/downloads/search?query=one", "/downloads/add", "/downloads/1", "/downloads/1/comments", "/downloads/1/editorial", "/downloads/1/rate",
        "/downloads/1/outside", "/downloads/1/broken", "/downloads/1/modify", "/web-links", "/web-links/category/2", "/web-links/add", "/web-links/2", "/web-links/2/modify",
        "/admin/downloads", "/admin/downloads/1", "/admin/downloads/category/1", "/admin/downloads/category/1/delete", "/admin/downloads/broken", "/admin/downloads/requests", "/admin/downloads/check", "/admin/web-links", "/admin/web-links/2",
        "/reviews", "/reviews/letter/G", "/reviews/letter/Q", "/reviews/write", "/reviews/1", "/reviews/1/comment", "/admin/reviews", "/admin/reviews/1", "/admin/reviews/1/delete", "/admin/moderation/reviews",
        "/content", "/content/1", "/content/category/1", "/admin/content", "/admin/content/1", "/admin/content/1/delete", "/admin/content/category/1", "/admin/content/category/1/delete",
        "/encyclopedia", "/encyclopedia/1", "/encyclopedia/1/letter/T", "/encyclopedia/term/1", "/encyclopedia/search?query=t", "/encyclopedia/search", "/admin/encyclopedia", "/admin/encyclopedia/1", "/admin/encyclopedia/1/delete", "/admin/encyclopedia/1/letter/T",
        "/admin/encyclopedia/terms/1", "/admin/encyclopedia/terms/1/delete", "/faq/1", "/admin/faq", "/admin/faq/1", "/admin/faq/1/edit", "/admin/faq/1/delete", "/admin/faq/questions/1", "/admin/faq/questions/1/delete",
        "/journal", "/journal/all", "/journal/search", "/journal/search?forwhat=e&bywhat=title", "/journal/user/Boss", "/journal/mine", "/journal/mine?all=1", "/journal/add", "/journal/1", "/journal/1/edit", "/journal/1/delete", "/journal/1/comment", "/journal/1/friend",
        "/search", "/search?query=text", "/search?query=text&type=comments", "/search?query=neo&type=users", "/search?query=game&type=reviews", "/search?query=x", "/top", "/members", "/statistics", "/statistics/detailed", "/feedback", "/recommend-us", "/avantgo", "/avantgo/1",
        "/advertising", "/advertising/stats", "/advertising/terms", "/advertising/plans", "/advertising/client", "/admin/advertising/add", "/admin/advertising/1", "/admin/advertising/1/delete", "/admin/advertising/2", "/admin/advertising/clients/1",
        "/admin/advertising/clients/1/delete", "/admin/advertising/positions/0", "/admin/advertising/positions/0/delete", "/admin/advertising/plans/1", "/admin/advertising/plans/1/delete"];
    for module in ["Content", "Encyclopedia", "Reviews", "Advertising"] { s.post(&format!("/admin/modules/{module}/status"), &owner, "active=1").await; }
    s.post("/admin/advertising/clients/add", &owner, "name=A&contact=A&email=a@b.example&login=a&passwd=long+enough&extrainfo=").await;
    for class in ["image", "code"] { s.post("/admin/advertising/add", &owner, &format!("cid=1&adname=A&ad_class={class}&imageurl=/static/images/logo.gif&ad_width=9&ad_height=9&clickurl=https://example.com/&ad_code=x&position=0&active=1")).await; }
    s.post("/admin/advertising/plans", &owner, "name=A&description=x&delivery=1&type=0&price=1&buy_links=x&status=1").await;
    s.post("/admin/downloads/category", &owner, "title=Files&cdescription=About").await;
    s.post("/admin/web-links/category", &owner, "title=Sites&cdescription=About").await;
    s.post("/admin/downloads/add", &owner, "title=One&url=https://example.com/a&cat=1&description=x&auth_name=A&email=a@b.example&version=1&homepage=https://example.com&filesize=9").await;
    s.post("/admin/web-links/add", &owner, "title=Two&url=https://example.com/b&cat=2&description=x&auth_name=A&email=a@b.example").await;
    s.post("/downloads/1/rate", &owner, "rating=9&ratingcomments=Fine").await;
    s.post("/downloads/1/broken", &owner, "").await;
    s.post("/downloads/1/modify", &owner, "title=Other&url=https://example.com/a&cat=1&description=x").await;
    s.post("/admin/downloads/1/editorial", &owner, "editorialtitle=View&editorialtext=Text").await;
    s.post("/reviews/write", &owner, "title=Game&text=a%3C!--pagebreak--%3Eb&reviewer=A&email=a@b.example&score=7&url=https://example.com&url_title=x&op=ok").await;
    s.post("/reviews/write", "", "title=Wait&text=a&reviewer=A&email=a@b.example&score=7&op=ok").await;
    s.post("/reviews/1/comment", &owner, "comments=Text&score=10").await;
    s.post("/admin/content/category", &owner, "cat_title=Guides&description=x").await;
    s.post("/admin/content", &owner, "title=Page&cid=1&text=a%3C!--pagebreak--%3Eb&active=1").await;
    s.post("/admin/content", &owner, "title=Off&text=a&active=0").await;
    for on in [1, 0] { s.post("/admin/encyclopedia", &owner, &format!("title=Words&description=x&active={on}")).await; }
    s.post("/admin/encyclopedia/terms", &owner, "eid=1&title=Term&text=Text").await;
    s.post("/admin/faq", &owner, "categories=General").await;
    s.post("/admin/faq/1", &owner, "question=Q&answer=A").await;
    s.post("/journal/add", &owner, "title=Entry&bodytext=Text&mood=Happy&status=yes").await;
    s.post("/journal/1/comment", &owner, "comment=Text").await;
    s.post("/admin/modules/Forums/status", &owner, "active=1").await;
    s.post("/admin/forums/manage", &owner, "op=add&title=General").await;
    s.post("/admin/forums/manage/new", &owner, "forumname=Talk&category=1&locked=0").await;
    s.post("/admin/forums/groups/new", &owner, "group_name=Crew&username=Neo&group_type=0").await;
    s.post("/admin/forums/words/0", &owner, "word=darn&replacement=x").await;
    s.post("/admin/forums/disallow", &owner, "disallowed_user=root").await;
    s.post("/admin/forums/ban", &owner, "ban_ip=1.2.3.4&ban_email=a@b.example").await;
    s.post("/forums/1/new", &owner, "subject=Topic&message=Text+:)&op=post&poll_title=P&poll_option_id=0&poll_option_text=a&poll_option_id=0&poll_option_text=b").await;
    s.post("/private-messages/new", &owner, "username=Boss&subject=Hi&message=Text&op=post").await;
    s.post("/admin/blocks", &owner, "title=Forums&blockfile=forums&bposition=r&active=1&view=all").await;
    let story = "topic=1&hometext=Intro&bodytext=Text&notes=Note&ihome=1&acomm=1&op=post";
    s.post("/admin/news/categories/add", &owner, "title=Tips").await;
    s.post("/admin/news", &owner, &format!("subject=One&catid=1&assotop=1&pollTitle=Poll&option1=a&option2=b&{story}")).await;
    s.post("/admin/news", &owner, "subject=Two&topic=1&hometext=Closed&op=post").await;
    s.post("/admin/news", &owner, &format!("subject=Three&automated=1&year=2099&month=1&day=1&{story}")).await;
    s.post("/admin/topics/1", &owner, "topicname=a&topictext=A&name=Faq&url=https://example.com/faq").await;
    for to in [0, 1] { s.post("/news/1/reply", &owner, &format!("subject=Hi&comment=Text&op=ok&to={to}")).await; }
    s.post("/news/1/rate", &owner, "score=4").await;
    s.post("/surveys/1/vote", &owner, "voteID=1").await;
    s.post("/submit-news", "", "subject=Sent&story=Text&op=ok").await;
    sqlx::query("INSERT INTO comments (story_id, parent_id, name, ip, subject, body, approved, created_at) VALUES (1, 1, '', '', 'Wait', 'x', 0, 1)").execute(&s.app.db).await.unwrap();
    let guest = ["/downloads/1", "/downloads/add", "/downloads/1/rate", "/web-links/category/2", "/reviews/1", "/content/1", "/encyclopedia/1", "/faq", "/journal", "/journal/1", "/forums", "/forums/1", "/forums/topic/1", "/forums/groups/1", "/forums/login", "/news/1", "/surveys/1/results", "/stories-archive/all", "/submit-news", "/", "/your-account", "/your-account/new", "/your-account/lost-password", "/your-account/activate/x"];
    for (path, who) in SUPER_PAGES.iter().chain(&more).map(|p| (p, owner.as_str())).chain(guest.iter().map(|p| (p, ""))) {
        let Page { body, status, .. } = s.get(path, who).await;
        assert!(status == StatusCode::OK || path.ends_with("/x"), "{path}: {status}");
        for c in classes.captures_iter(&body).flat_map(|c| c.get(1).unwrap().as_str().split_whitespace()) {
            assert!(css.contains(&format!(".{c}")), "{path}: no style for class {c}");
        }
        for l in links.captures_iter(&body) { seen.insert((l[1].replace("&#38;", "&"), who)); }
    }
    // There are hundreds of them: several at a time.
    let site = std::sync::Arc::new(s);
    let mut visits = tokio::task::JoinSet::new();
    for (link, who) in seen.into_iter().filter(|l| !["/logout", "/visit", "/random"].iter().any(|e| l.0.ends_with(e)) && !l.0.ends_with("/your-account/activate/x")) {
        let (s, who) = (site.clone(), who.to_owned());
        visits.spawn(async move {
            let mut page = s.get(&link, &who).await;
            // Some lead to a post first and from there to its topic.
            for _ in 0..2 { if page.status == StatusCode::SEE_OTHER { page = s.get(page.location.split('#').next().unwrap(), &who).await } }
            // Guests also see links to places that ask them to sign in.
            assert!(page.status == StatusCode::OK || who.is_empty() && matches!(page.status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN), "{link}: {}", page.status);
        });
    }
    while let Some(done) = visits.join_next().await { done.unwrap() }
}
