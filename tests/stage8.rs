//! Security of the site as a whole.
mod common;
use axum::{body::Body, http::{Request, StatusCode}};
use common::{PASSWORD, Site};
use tower::ServiceExt;

/// Every address of the administration, read from the source: new ones are tested without anybody thinking of it.
fn admin_addresses() -> Vec<String> {
    fn files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for f in std::fs::read_dir(dir).unwrap() { let f = f.unwrap().path(); if f.is_dir() { files(&f, out) } else { out.push(f) } }
    }
    let (mut all, mut out) = (vec![], vec![]);
    files("src/admin".as_ref(), &mut all);
    let id = regex::Regex::new(r"\{[^}]*\}").unwrap();
    let route = regex::Regex::new(r#"\.route\("([^"]*)""#).unwrap();
    for file in all {
        let inside: &[&str] = if file.ends_with("admin/catalog.rs") { &["/downloads", "/web-links"] } else { &[""] };
        for r in route.captures_iter(&std::fs::read_to_string(&file).unwrap()) {
            for place in inside { out.push(format!("/admin{place}{}", id.replace_all(&r[1], "1")).trim_end_matches('/').to_owned()) }
        }
    }
    out.sort();
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn every_admin_page_asks_for_the_right() {
    let s = std::sync::Arc::new(Site::new().await);
    let owner = s.owner().await;
    let (nobody, member) = (s.admin(&owner, "Nobody", "").await, s.member(&owner, "Neo").await);
    sqlx::raw_sql("INSERT INTO polls (id, title, created_at) VALUES (1, 'x', 1) ON CONFLICT DO NOTHING; INSERT INTO comments (id, poll_id, name, ip, subject, body, created_at) VALUES (1, 1, '', '', 'x', 'x', 1)").execute(&s.app.db).await.unwrap();
    let router = rust_nuke::web::router(s.app.clone());
    let all = admin_addresses();
    assert!(all.len() > 170, "{}", all.len());
    let mut visits = tokio::task::JoinSet::new();
    for path in all.into_iter().filter(|p| !["/admin", "/admin/login", "/admin/logout", "/admin/first", "/admin/news/go"].contains(&p.as_str())) {
        for (who, name, expected) in [(nobody.clone(), "no rights", StatusCode::FORBIDDEN), (member.clone(), "member", StatusCode::UNAUTHORIZED), (String::new(), "guest", StatusCode::UNAUTHORIZED)] {
            let (path, router) = (path.clone(), router.clone());
            visits.spawn(async move {
                let mut wrong = vec![];
                for (how, kind, body) in [("GET", "", ""), ("POST", "application/x-www-form-urlencoded", "a=b"), ("POST", "multipart/form-data; boundary=x", "--x--\r\n")] {
                    let req = Request::builder().method(how).uri(&path).header("cookie", &who).header("sec-fetch-site", "same-origin").header("content-type", kind).body(Body::from(body)).unwrap();
                    let status = router.clone().oneshot(req).await.unwrap().status();
                    // A form of the wrong kind is refused as well.
                    let refused = status == expected || status == StatusCode::METHOD_NOT_ALLOWED || (how == "POST" && matches!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE | StatusCode::BAD_REQUEST));
                    if !refused { wrong.push(format!("{how} {path} as {name}: {status}")) }
                }
                wrong
            });
        }
    }
    let wrong = visits.join_all().await.concat();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn guessing_passwords() {
    let s = std::sync::Arc::new(Site::new().await);
    let owner = s.owner().await;
    s.member(&owner, "Neo").await;
    // All at the same moment: still only ten are looked at.
    let mut guesses = tokio::task::JoinSet::new();
    for i in 0..40 { let s = s.clone(); guesses.spawn(async move { s.post_from("192.0.2.1", "/login", &format!("username=Boss&user_password=guess{i}")).await }); }
    let answers = guesses.join_all().await;
    assert_eq!(answers.iter().filter(|p| p.body.contains("Login Incorrect")).count(), 10);
    // One's own account does not buy new guesses.
    for round in 0..3 {
        for i in 0..4 { s.post_from("192.0.2.2", "/login", &format!("username=Boss&user_password=guess{i}")).await; }
        let own = s.post_from("192.0.2.2", "/login", &format!("username=Neo&user_password={PASSWORD}")).await;
        assert_eq!(own.cookie.is_some(), round < 2, "round {round}");
    }
    assert!(s.post_from("192.0.2.3", "/login", &format!("username=Neo&user_password={PASSWORD}")).await.cookie.is_some());
}

#[tokio::test]
async fn headers() {
    let s = Site::new().await;
    for (path, cache) in [("/", "private, no-cache"), ("/static/theme.css", "public, max-age=3600")] {
        let res = rust_nuke::web::router(s.app.clone()).oneshot(Request::get(path).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(res.headers()["cache-control"], cache);
        assert_eq!(res.headers()["x-content-type-options"], "nosniff");
        assert!(res.headers()["content-security-policy"].to_str().unwrap().contains("frame-ancestors 'self'"));
    }
}

#[tokio::test]
async fn long_lists_and_searches() {
    let s = Site::new().await;
    let owner = s.owner().await;
    s.post("/admin/modules/Forums/status", &owner, "active=1").await;
    s.post("/admin/forums/config", &owner, "forum_flood=0").await;
    s.post("/admin/forums/manage", &owner, "op=add&title=General").await;
    s.post("/admin/forums/manage/new", &owner, "forumname=Talk&forumdesc=x&category=1&locked=0").await;
    let neo = s.member(&owner, "Neo").await;
    for (who, path, form) in [(&neo, "/forums/1/new", "subject=Lonely&message=apple"), (&neo, "/forums/1/new", "subject=Busy&message=pear"), (&owner, "/forums/topic/2/reply", "message=apple+pie")] {
        assert!(s.post(path, who, &format!("{form}&op=post")).await.body.contains("entered successfully"));
    }
    // The sign a moved topic leaves behind is no topic of its own.
    sqlx::raw_sql("INSERT INTO forum_topics (forum_id, title, moved_to, first_post, last_post) SELECT 1, title, id, first_post, last_post FROM forum_topics WHERE id = 1").execute(&s.app.db).await.unwrap();
    for (query, found) in [
        ("mode=unanswered", &["Lonely"][..]), ("author=neo", &["Lonely", "Busy"]), ("author=bos*", &["Busy"]), ("author=neo&keywords=apple", &["Lonely"]), ("keywords=apple", &["Lonely", "Busy"]),
        ("mode=own", &["Busy"]), ("mode=new", &["Lonely", "Busy"]), ("author=nobody", &[]), ("mode=unanswered&author=boss", &[]),
    ] {
        let p = s.get(&format!("/forums/search/results?{query}"), &owner).await;
        assert_eq!(["Lonely", "Busy"].into_iter().filter(|t| p.body.contains(&format!(">{t}</a>"))).collect::<Vec<_>>(), found, "{query}");
        if !found.is_empty() { assert!(p.body.contains(&format!("Search found {} match", found.len())), "{query}") }
    }
    sqlx::raw_sql("WITH RECURSIVE n(i) AS (SELECT 100 UNION ALL SELECT i + 1 FROM n WHERE i < 349) INSERT INTO users (id, username, email, password_hash, created_at) SELECT i, 'w' || i, '', '', 1 FROM n;
        INSERT INTO journal_entries (user_id, title, body, created_at, updated_at) SELECT id, 'x', 'x', 1, 1 FROM users WHERE id >= 100").execute(&s.app.db).await.unwrap();
    let (one, two) = (s.get("/journal/all", "").await.body, s.get("/journal/all?page=2", "").await.body);
    assert_eq!([&one, &two].map(|p| p.matches("href=\"/journal/user/").count() / 2), [200, 50]); // two links each
    assert!(one.contains("Next Page (2/2)") && two.contains("Previous Page (1/2)"));
}

#[tokio::test]
async fn story_page() {
    let s = Site::new().await;
    let owner = s.owner().await;
    sqlx::raw_sql("INSERT INTO stories (topic_id, admin, author, title, intro, body, published_at) VALUES (1, 'Boss', 'Boss', 'T', '<p>Intro.</p>', '<p>One.</p><p>Two.</p>', 1)").execute(&s.app.db).await.unwrap();
    let p = s.get("/news/1", &owner).await.body;
    assert!(p.contains("Intro.<br><br>One.<br><br>Two."));
    // The comments follow the story, beside the boxes and not below them.
    let at = |text: &str| p.find(text).unwrap_or_else(|| panic!("{text}"));
    assert!(at("Two.") < at("Threshold") && at("Threshold") < at("Related Links"));
}

#[tokio::test]
async fn logo() {
    let s = Site::new().await;
    let owner = s.owner().await;
    let p = s.get("/", &owner).await.body;
    assert!(p.contains(r#"font-size="44.0" textLength="159""#) && p.contains(">Rust-Nuke</text>") && p.contains(">advanced content management system</text>"));
    let mut site = rust_nuke::settings::Settings { site_name: "A site with a very long name indeed".into(), slogan: "Hi".into(), ..Default::default() };
    let (name, slogan) = site.logo();
    assert!(name.size.parse::<f64>().unwrap() < 20.0 && name.width <= 159 && slogan.size == "8.5" && slogan.width < 20);
    site.site_name = "Rust Portal".into();
    assert_eq!((site.logo().0.text, site.logo().0.width), ("Rust Portal", 159));
}
