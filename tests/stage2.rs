//! Membership: registration, profiles, points, groups, subscriptions, karma.
mod common;
use axum::{body::Body, http::{Request, StatusCode}};
use common::{PASSWORD, Site};
use rust_nuke::{blocks, db::now};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

fn between<'a>(text: &'a str, from: &str, to: &str) -> &'a str {
    let rest = text.split_once(from).unwrap_or_else(|| panic!("no {from:?} in {text}")).1;
    rest.split_once(to).map_or(rest, |r| r.0)
}
async fn register(s: &Site, form: &str) -> String {
    let p = s.post("/your-account/new", "", form).await;
    assert_eq!(p.status, StatusCode::OK, "{}", p.body);
    assert!(p.body.contains("Final Step") && !p.body.contains(PASSWORD));
    between(&p.body, "name=\"token\" value=\"", "\"").to_owned()
}

#[tokio::test]
async fn registration() {
    let s = Site::new().await;
    let token = register(&s, &format!("username=Neo&user_email=neo@example.com&user_password={PASSWORD}&user_password2={PASSWORD}")).await;
    assert_eq!(s.get(&format!("/your-account/activate/{token}"), "").await.status, StatusCode::NOT_FOUND, "the token on the page activates nothing");
    assert!(s.post("/your-account/finish", "", &format!("token={token}")).await.body.contains("New User Account Created!"));
    assert_eq!(s.post("/your-account/finish", "", &format!("token={token}")).await.location, "/your-account/new", "works once");
    assert!(s.login("Neo", PASSWORD).await.is_none(), "not active yet");
    let mail = s.mail("To: neo@example.com").await;
    assert!(!mail.contains(PASSWORD));
    let link = between(&mail, "/your-account/activate/", "\n").to_owned();
    // The nickname is reserved while the mail is on its way.
    let p = s.post("/your-account/new", "", "username=neo&user_email=other@example.com").await;
    assert!(p.status == StatusCode::BAD_REQUEST && p.body.contains("Nickname already taken"));
    assert!(s.get(&format!("/your-account/activate/{link}"), "").await.body.contains("Your account has been activated"));
    assert_eq!(s.get(&format!("/your-account/activate/{link}"), "").await.status, StatusCode::NOT_FOUND);
    let me = s.login("Neo", PASSWORD).await.unwrap();
    assert!(s.get("/your-account", &me).await.body.contains("This is your personal page"));
    let p = s.get("/logout", &me).await;
    assert!(p.body.contains("You are now logged out!") && !p.body.contains("You are logged as"));
    assert_eq!(s.get("/your-account/edit", &me).await.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn made_up_password_and_old_links() {
    let s = Site::new().await;
    for (name, late) in [("Trinity", false), ("Cypher", true)] {
        let token = register(&s, &format!("username={name}&user_email={name}@example.com")).await;
        s.post("/your-account/finish", "", &format!("token={token}")).await;
        let mail = s.mail(&format!("Nickname: {name}")).await;
        if late { sqlx::query("UPDATE pending_users SET created_at = created_at - 90000").execute(&s.app.db).await.unwrap(); }
        s.get(&format!("/your-account/activate/{}", between(&mail, "/activate/", "\n")), "").await;
        assert_eq!(s.login(name, between(&mail, "Password: ", "\n")).await.is_some(), !late, "{name}");
    }
    let token = register(&s, "username=Tank&user_email=tank@example.com").await;
    s.post("/your-account/finish", "", &format!("token={token}")).await;
    sqlx::query("UPDATE pending_users SET created_at = created_at - 90000").execute(&s.app.db).await.unwrap();
    blocks::upkeep(&s.app).await.unwrap();
    assert_eq!(s.number("SELECT COUNT(*) FROM pending_users").await, 0);
}

#[tokio::test]
async fn refused_registrations() {
    let s = Site::new().await;
    s.owner().await;
    let long = "x".repeat(26);
    for (form, error) in [
        ("username=Neo&user_email=neo", "Invalid Email"),
        ("username=N&user_email=neo@example.com", "Invalid Nickname"),
        ("username=..&user_email=neo@example.com", "Invalid Nickname"),
        ("username=<b>&user_email=neo@example.com", "Invalid Nickname"),
        (&format!("username={long}&user_email=neo@example.com"), "Invalid Nickname"),
        ("username=Admin&user_email=neo@example.com", "Reserved"),
        ("username=anonymous&user_email=neo@example.com", "Reserved"),
        ("username=boss&user_email=neo@example.com", "Nickname already taken"),
        ("username=Neo&user_email=BOSS@example.com", "Email address already registered"),
        ("username=Neo&user_email=neo@example.com&user_password=longenough1&user_password2=longenough2", "Both passwords are different"),
        ("username=Neo&user_email=neo@example.com&user_password=abc&user_password2=abc", "at least"),
        ("username=Neo&user_email=neo@example.com&website=http://spam", "Registration Error"),
    ] {
        let p = s.post("/your-account/new", "", form).await;
        assert!(p.status == StatusCode::BAD_REQUEST && p.body.contains(error), "{form}: {}", p.body);
    }
    assert_eq!(s.number("SELECT COUNT(*) FROM pending_users").await, 0);
    // One address cannot make the site send mail all day.
    for n in 0..12 {
        let p = s.post_from("9.9.9.9", "/your-account/new", &format!("username=bot{n}&user_email=bot{n}@example.com")).await;
        if n >= 10 { assert!(p.body.contains("Too many attempts"), "{n}"); break }
        let token = between(&p.body, "name=\"token\" value=\"", "\"").to_owned();
        s.post_from("9.9.9.9", "/your-account/finish", &format!("token={token}")).await;
    }
    assert!(s.post_from("8.8.8.8", "/your-account/new", "username=human&user_email=human@example.com").await.body.contains("Final Step"));
}

#[tokio::test]
async fn lost_password() {
    let s = Site::new().await;
    let owner = s.owner().await;
    let me = s.member(&owner, "Neo").await;
    assert!(s.post("/your-account/lost-password", "", "username=Nobody").await.body.contains("no corresponding user"));
    for _ in 0..3 { assert!(s.post("/your-account/lost-password", "", "username=neo").await.body.contains("Confirmation Code for Neo Mailed")); }
    let mail = s.mail("Your Confirmation Code is:").await;
    let code = between(&mail, "Your Confirmation Code is: ", "\n").to_owned();
    assert_eq!(s.mails().len(), 1, "one mail, however often the button is pressed");
    assert!(s.post("/your-account/lost-password", "", "username=Neo&code=aaaaaaaaaa").await.body.contains("wrong or too old"));
    assert!(s.login("Neo", PASSWORD).await.is_some());
    assert!(s.post("/your-account/lost-password", "", &format!("username=Neo&code={code}")).await.body.contains("Password for Neo Mailed"));
    let new = s.mail("Your new Password is:").await;
    assert!(s.login("Neo", PASSWORD).await.is_none());
    assert!(s.login("Neo", between(&new, "Your new Password is: ", "\n")).await.is_some());
    assert_eq!(s.get("/your-account/edit", &me).await.status, StatusCode::UNAUTHORIZED, "old sessions are over");
    assert!(s.post("/your-account/lost-password", "", &format!("username=Neo&code={code}")).await.body.contains("wrong or too old"), "works once");
    for _ in 0..12 { s.post_from("9.9.9.9", "/your-account/lost-password", "username=Neo&code=aaaaaaaaaa").await; }
    assert!(s.post_from("9.9.9.9", "/your-account/lost-password", "username=Neo&code=aaaaaaaaaa").await.body.contains("Too many attempts"));
}

#[tokio::test]
async fn profile() {
    let s = Site::new().await;
    let owner = s.owner().await;
    let (neo, other) = (s.member(&owner, "Neo").await, s.member(&owner, "Smith").await);
    let form = "realname=Thomas&user_email=neo@example.com&femail=neo-at-example&user_website=javascript:alert(1)&user_from=Zion\
        &user_sig=<b>One</b><script>evil()</script>&bio=<img src=x onerror=evil()>hello&user_hide_online=1&user_timezone=99";
    assert_eq!(s.post("/your-account/edit", &neo, form).await.location, "/your-account");
    let p = s.get("/your-account/user/neo", &other).await.body;
    assert!(p.contains("neo-at-example") && p.contains("Zion") && p.contains("<b>One</b>") && p.contains("Offline"), "{p}");
    for bad in ["neo@example.com", "evil()", "javascript:", "Newsletter", "Administration Functions", "Last user IP"] { assert!(!p.contains(bad), "{bad}") }
    assert!(!s.get("/", &other).await.body.contains("user/Neo\">Neo</a><br>") || !p.contains("Online Now"));
    s.post("/your-account/edit", &neo, "user_email=neo@example.com&user_viewemail=1").await;
    assert!(s.get("/your-account/user/Neo", "").await.body.contains("mailto:neo@example.com"));
    assert!(s.post("/your-account/edit", &neo, "user_email=smith@example.com").await.body.contains("already registered"));
    assert!(s.post("/your-account/edit", &neo, "user_email=neo@example.com&user_password=longenough1&vpass=x").await.body.contains("Both passwords are different"));
    // A new password ends the other sessions, not this one.
    let second = s.login("Neo", PASSWORD).await.unwrap();
    s.post("/your-account/edit", &neo, "user_email=neo@example.com&user_password=longenough1&vpass=longenough1").await;
    assert_eq!(s.get("/your-account/edit", &neo).await.status, StatusCode::OK);
    assert_eq!(s.get("/your-account/edit", &second).await.status, StatusCode::UNAUTHORIZED);
    let p = s.get("/your-account/user/ghost", "").await;
    assert!(p.status == StatusCode::NOT_FOUND && p.body.contains("There is no available info for ghost"));
    // The personal menu is shown to its owner, cleaned.
    s.post("/your-account/edit/home", &neo, "storynum=500&broadcast=1&ublockon=1&ublock=<a href=\"http://zion.test/\">Zion</a><script>evil()</script>").await;
    let home = s.get("/", &neo).await.body;
    assert!(home.contains("http://zion.test/") && !home.contains("evil()"));
    assert_eq!(s.number("SELECT news_num FROM users WHERE username = 'Neo'").await, 127);
    s.post("/your-account/edit/comments", &neo, "umode=evil&uorder=2&thold=9&commentmax=100").await;
    assert_eq!(s.number("SELECT comment_mode = 'thread' AND comment_order = 2 AND threshold = 5 AND comment_max = 100 FROM users WHERE username = 'Neo'").await, 1);
}

async fn upload(s: &Site, cookie: &str, bytes: &[u8]) -> common::Page {
    let mut body = b"--XX\r\nContent-Disposition: form-data; name=\"avatar\"; filename=\"a.gif\"\r\nContent-Type: image/gif\r\n\r\n".to_vec();
    body.extend_from_slice(bytes);
    body.extend_from_slice(b"\r\n--XX--\r\n");
    s.send(Request::post("/your-account/avatar").header("cookie", cookie).header("sec-fetch-site", "same-origin")
        .header("content-type", "multipart/form-data; boundary=XX").body(Body::from(body)).unwrap()).await
}

#[tokio::test]
async fn avatars() {
    let s = Site::new().await;
    let owner = s.owner().await;
    let neo = s.member(&owner, "Neo").await;
    assert!(s.post("/your-account/avatars", &neo, "avatar=001.gif").await.body.contains("gallery/001.gif"));
    s.post("/your-account/avatars", &neo, "avatar=../../x.gif").await;
    assert_eq!(s.number("SELECT avatar = '001.gif' FROM users WHERE username = 'Neo'").await, 1);
    let small = std::fs::read("static/images/karma/1.gif").unwrap();
    let p = upload(&s, &neo, &small).await;
    assert!(p.body.contains("Saved!"), "{}", p.body);
    let url = between(&p.body, "<img src=\"/avatar/", "\"");
    assert_eq!(s.get(&format!("/avatar/{url}"), "").await.status, StatusCode::OK);
    let mut wide = small.clone();
    wide[6] = 81; // width in the GIF header
    let mut heavy = small.clone();
    heavy.resize(65 * 1024, 0);
    for bad in [&b"<svg xmlns='http://www.w3.org/2000/svg' onload='x()'/>"[..], b"<script>", b"", &wide, &heavy] {
        assert!(!upload(&s, &neo, bad).await.body.contains("Saved!"));
    }
    assert_ne!(upload(&s, "", &small).await.status, StatusCode::OK);
}

#[tokio::test]
async fn headlines_stay_outside() {
    let s = Site::new().await;
    let owner = s.owner().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let feed = r#"<rss version="2.0"><channel><title>Inner</title><item><title>Secret</title><link>http://a.test/1</link></item></channel></rss>"#;
    tokio::spawn(async move { axum::serve(listener, axum::Router::new().route("/", axum::routing::get(async move || feed))).await });
    // Members cannot make the server read its own network...
    for host in ["127.0.0.1", "localhost", "[::1]"] {
        let p = s.get(&format!("/your-account?url=http://{host}:{port}/"), &owner).await.body;
        assert!(p.contains("Currently there is a problem") && !p.contains("Secret"), "{host}");
    }
    // ...but sites on the administrator's list are read as they are.
    sqlx::query("INSERT INTO headlines (name, url) VALUES ('Intranet', ?)").bind(format!("http://127.0.0.1:{port}/")).execute(&s.app.db).await.unwrap();
    let id = s.number("SELECT id FROM headlines WHERE name = 'Intranet'").await;
    assert!(s.get(&format!("/your-account?hid={id}"), &owner).await.body.contains("Secret"));
}

#[tokio::test]
async fn broadcast_and_points() {
    let s = Site::new().await;
    let owner = s.owner().await;
    let (neo, smith) = (s.member(&owner, "Neo").await, s.member(&owner, "Smith").await);
    let points = "SELECT points FROM users WHERE username = 'Neo'";
    s.get("/", &neo).await;
    assert_eq!(s.number(points).await, 0, "nothing earns points until an administrator says so");
    s.post("/admin/groups/points", &owner, "page_view=2&broadcast=50&story=-5&download=abc").await;
    assert_eq!(s.number("SELECT COUNT(*) FROM activity_points").await, 2);
    s.get("/", &neo).await;
    assert_eq!(s.number(points).await, 2);
    assert!(s.post("/your-account/broadcast", &neo, "the_message=<i>Wake up</i>").await.body.contains("has been sent"));
    assert_eq!(s.number(points).await, 2 + 50 + 2);
    assert!(s.post("/your-account/broadcast", &neo, "the_message=again").await.body.contains("already sent a message"));
    let shown = |p: common::Page| p.body.contains("Public Message from");
    let p = s.get("/", &smith).await;
    assert!(p.body.contains("&#60;i&#62;Wake up") && shown(p));
    assert!(!shown(s.get("/", &smith).await), "shown once");
    assert!(shown(s.get("/", "").await), "guests see it too");
    // Switched off by the member, by karma, by the administrator.
    sqlx::query("UPDATE broadcasts SET created_at = created_at - 601").execute(&s.app.db).await.unwrap();
    s.post("/your-account/edit/home", &smith, "broadcast=0").await;
    s.post("/your-account/broadcast", &neo, "the_message=second").await;
    assert!(!shown(s.get("/", &smith).await));
    sqlx::query("UPDATE users SET karma = 2 WHERE username = 'Smith'").execute(&s.app.db).await.unwrap();
    s.post("/your-account/broadcast", &smith, "the_message=evil").await;
    assert_eq!(s.number("SELECT COUNT(*) FROM broadcasts WHERE message = 'evil'").await, 0);
}

#[tokio::test]
async fn groups() {
    let s = Site::new().await;
    let owner = s.owner().await;
    let neo = s.member(&owner, "Neo").await;
    assert!(s.post("/admin/groups", &owner, "name=&points=5").await.body.contains("Group Name is empty"));
    assert!(s.post("/admin/groups", &owner, "name=Elite&points=many").await.body.contains("numeric"));
    s.post("/admin/groups", &owner, "name=Elite&description=The+best&points=100").await;
    let id = s.number("SELECT id FROM groups").await;
    sqlx::query("UPDATE modules SET active = 1, audience = 'members', group_id = ? WHERE name = 'FAQ'").bind(id).execute(&s.app.db).await.unwrap();
    assert!(s.get("/faq", &neo).await.body.contains("restricted area"));
    sqlx::query("UPDATE users SET points = 100 WHERE username = 'Neo'").execute(&s.app.db).await.unwrap();
    assert!(!s.get("/faq", &neo).await.body.contains("restricted area"));
    assert!(s.get(&format!("/admin/groups/{id}/delete"), &owner).await.body.contains("FAQ"));
    s.post(&format!("/admin/groups/{id}/delete"), &owner, "").await;
    assert_eq!(s.number("SELECT COUNT(*) FROM groups").await + s.number("SELECT COUNT(*) FROM modules WHERE group_id IS NOT NULL").await, 0);
    assert_ne!(s.get("/admin/groups", &neo).await.status, StatusCode::OK);
}

#[tokio::test]
async fn subscriptions() {
    let s = Site::new().await;
    let owner = s.owner().await;
    let neo = s.member(&owner, "Neo").await;
    let id = s.number("SELECT id FROM users WHERE username = 'Neo'").await;
    let url = format!("/admin/your-account/{id}");
    let base = "username=Neo&user_email=neo@example.com";
    s.post(&url, &owner, &format!("{base}&subscription=1&subscription_expire=1")).await;
    s.mail("Subscription Activated").await;
    assert!(s.get("/your-account", &neo).await.body.contains("Your subscription will expire in:"));
    s.post(&url, &owner, &format!("{base}&subscription_expire=2")).await;
    s.mail("Subscription Updated").await;
    let days = (s.number("SELECT expires_at FROM subscriptions").await - now()) / 86400;
    assert!((1094..=1095).contains(&days), "{days}");
    s.post(&url, &owner, &format!("{base}&unsubscribe=1&reason=Red+pill")).await;
    assert!(s.mail("Subscription Cancelled").await.contains("Red pill"));
    assert_eq!(s.number("SELECT COUNT(*) FROM subscriptions").await, 0);
    sqlx::query("INSERT INTO subscriptions VALUES (?, 5)").bind(id).execute(&s.app.db).await.unwrap();
    blocks::upkeep(&s.app).await.unwrap();
    s.mail("Subscription Expired").await;
    assert_eq!(s.number("SELECT COUNT(*) FROM subscriptions").await, 0);
}

#[tokio::test]
async fn member_administration() {
    let s = Site::new().await;
    let owner = s.owner().await;
    let neo = s.member(&owner, "Neo").await;
    let module = s.number("SELECT COUNT(*) FROM modules WHERE name = 'Your_Account'").await;
    assert_eq!(module, 1);
    let helper = s.admin(&owner, "Helper", "&right=Your_Account").await;
    let chief = s.admin(&owner, "Chief", "&super=1").await;
    let id = async |name: &str| sqlx::query_scalar::<_, i64>("SELECT id FROM users WHERE username = ?").bind(name.to_owned()).fetch_one(&s.app.db).await.unwrap();
    let url = async |name: &str| format!("/admin/your-account/{}", id(name).await);
    let (neo_url, boss_url, chief_url) = (url("Neo").await, url("Boss").await, url("Chief").await);

    assert_eq!(s.get("/admin/your-account/find?op=modify&chng_uid=neo", &helper).await.location, neo_url);
    assert!(s.get("/admin/your-account/find?chng_uid=ghost", &helper).await.body.contains("User Doesn&#39;t Exists!"));
    s.post(&format!("{neo_url}/karma"), &helper, "karma=3").await;
    assert_eq!(s.number("SELECT karma FROM users WHERE username = 'Neo'").await, 3);
    let p = s.get("/your-account/user/Neo", &helper).await.body;
    assert!(p.contains("Devil Karma") && p.contains("Administration Functions"));
    assert!(s.get("/admin/moderation/users", &owner).await.body.contains("user/Neo"));

    // Nobody reaches accounts above their own.
    let attack = format!("username=Boss&user_email=evil@example.com&user_password={PASSWORD}x&vpass={PASSWORD}x");
    for (who, target) in [(&helper, &boss_url), (&helper, &chief_url), (&chief, &boss_url), (&neo, &boss_url), (&neo, &neo_url)] {
        for path in [target.clone(), format!("{target}/delete"), format!("{target}/karma")] { s.post(&path, who, &format!("{attack}&karma=3")).await; }
        assert!(!s.get(target, who).await.body.contains("Update User:"));
    }
    s.post(&format!("{boss_url}/delete"), &owner, "").await;
    assert!(s.login("Boss", PASSWORD).await.is_some() && s.login("Chief", PASSWORD).await.is_some());
    assert_eq!(s.number("SELECT COUNT(*) FROM users WHERE email = 'evil@example.com'").await, 0);
    assert_eq!(s.number("SELECT COUNT(*) FROM users WHERE karma > 0").await, 1);

    // Names and addresses stay unique; a new password ends the member's sessions.
    let p = s.post(&neo_url, &helper, "username=Boss&user_email=neo@example.com").await;
    assert!(p.body.contains("Nickname already taken"));
    assert!(s.post(&neo_url, &helper, "username=Neo&user_email=").await.body.contains("complete all required fields"));
    assert_eq!(s.post(&neo_url, &helper, "username=NEO&user_email=neo@example.com&user_password=longenough1&vpass=longenough1").await.location, neo_url);
    assert_eq!(s.get("/your-account/edit", &neo).await.status, StatusCode::UNAUTHORIZED);
    assert!(s.login("neo", "longenough1").await.is_some());
    s.post(&format!("{neo_url}/delete"), &helper, "").await;
    assert_eq!(s.get("/your-account/user/Neo", "").await.status, StatusCode::NOT_FOUND);
}

/// A mail server that knows just enough to receive one mail.
#[tokio::test]
async fn mail_through_smtp() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let s = Site::with_smtp(Some(format!("smtp://127.0.0.1:{}", listener.local_addr().unwrap().port()))).await;
    let server = tokio::spawn(async move {
        let (mut read, mut write) = listener.accept().await.unwrap().0.into_split();
        let (mut lines, mut all, mut data) = (BufReader::new(&mut read).lines(), String::new(), false);
        write.write_all(b"220 test\r\n").await.unwrap();
        while let Ok(Some(line)) = lines.next_line().await {
            all += &format!("{line}\n");
            let answer = if data { if line != "." { continue } data = false; "250 ok\r\n" }
                else if line == "DATA" { data = true; "354 go\r\n" } else if line == "QUIT" { "221 bye\r\n" } else { "250 ok\r\n" };
            write.write_all(answer.as_bytes()).await.unwrap();
            if line == "." { break }
        }
        all
    });
    let token = register(&s, "username=Neo&user_email=neo@example.com").await;
    s.post("/your-account/finish", "", &format!("token={token}")).await;
    let mail = tokio::time::timeout(std::time::Duration::from_secs(10), server).await.expect("a mail in time").unwrap();
    assert!(mail.contains("RCPT TO:<neo@example.com>") && mail.contains("Subject: New User Account Activation") && mail.contains("activate/"), "{mail}");
    assert!(s.mails().is_empty());
}
