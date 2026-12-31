//! Forums, private messages, usergroups, moderation and their administration.
mod common;
use axum::{body::Body, http::{Request, StatusCode}};
use common::Site;
use rust_nuke::{blocks, db::now};

/// A site with an open board: category 1 with the forums 1 and 2. No waiting between posts.
async fn board() -> (Site, String) {
    let s = Site::new().await;
    let owner = s.owner().await;
    s.post("/admin/modules/Forums/status", &owner, "active=1").await;
    s.post("/admin/forums/config", &owner, "forum_flood=0").await;
    s.post("/admin/forums/manage", &owner, "op=add&title=General").await;
    for name in ["Talk", "Help"] {
        let p = s.post("/admin/forums/manage/new", &owner, &format!("forumname={name}&forumdesc=About+{name}&category=1&locked=0")).await;
        assert!(p.body.contains("updated successfully"), "{}", p.body);
    }
    (s, owner)
}
impl Site {
    async fn topic(&self, who: &str, forum: i64, subject: &str, more: &str) -> i64 {
        let p = self.post(&format!("/forums/{forum}/new"), who, &format!("subject={subject}&message=First+text&op=post{more}")).await;
        assert!(p.body.contains("entered successfully"), "{}", p.body);
        self.number("SELECT MAX(id) FROM forum_topics").await
    }
    async fn reply(&self, who: &str, topic: i64, text: &str) -> i64 {
        let p = self.post(&format!("/forums/topic/{topic}/reply"), who, &format!("message={text}&op=post&notify=1")).await;
        assert!(p.body.contains("entered successfully"), "{}", p.body);
        self.number("SELECT MAX(id) FROM forum_posts").await
    }
    async fn upload(&self, path: &str, cookie: &str, parts: &[(&str, Option<&str>, &[u8])]) -> common::Page {
        let mut body = vec![];
        for (name, file, data) in parts {
            let file = file.map_or(String::new(), |f| format!("; filename=\"{f}\"\r\nContent-Type: application/octet-stream"));
            body.extend(format!("--XX\r\nContent-Disposition: form-data; name=\"{name}\"{file}\r\n\r\n").bytes());
            body.extend(*data);
            body.extend(b"\r\n");
        }
        body.extend(b"--XX--\r\n");
        self.send(Request::post(path).header("cookie", cookie).header("content-type", "multipart/form-data; boundary=XX").header("sec-fetch-site", "same-origin").body(Body::from(body)).unwrap()).await
    }
}
const GIF: &[u8] = b"GIF89a\x01\x00\x01\x00\x00\x00\x00;";

#[tokio::test]
async fn writing() {
    let (s, owner) = board().await;
    let (neo, trin) = (s.member(&owner, "Neo").await, s.member(&owner, "Trin").await);
    assert_eq!(s.get("/forums/1/new", "").await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(s.post("/forums/1/new", "", "subject=x&message=y&op=post").await.status, StatusCode::UNAUTHORIZED);
    assert!(s.post("/forums/1/new", &neo, "subject=&message=y&op=post").await.body.contains("must specify a subject"));
    assert_eq!(s.number("SELECT COUNT(*) FROM forum_topics").await, 0);

    let topic = s.topic(&neo, 1, "Hello+%3Cb%3E", "&notify=1").await;
    let page = s.get(&format!("/forums/topic/{topic}"), "").await.body;
    assert!(page.contains("First text") && page.contains("Hello &#60;b&#62;") && page.contains("/forums/user/Neo"));
    // BBCode works, script does not.
    let post = s.reply(&trin, topic, "%5Bb%5Dbold%5B/b%5D+%3Cscript%3Ealert(1)%3C/script%3E+%5Burl%3Djavascript:alert(1)%5Dx%5B/url%5D+:)").await;
    let page = s.get(&format!("/forums/topic/{topic}"), "").await.body;
    assert!(page.contains("bold") && page.contains("icon_smile.gif") && !page.contains("<script>alert") && !page.contains("href=\"javascript:"), "{page}");
    // Within one second nothing counts as new.
    sqlx::query("UPDATE users SET created_at = created_at - 60").execute(&s.app.db).await.unwrap();
    let mail = s.mail("Topic Reply Notification").await;
    assert!(mail.contains("Neo@example.com"));

    // Only one's own posts, and only without an answer.
    assert_eq!(s.post(&format!("/forums/post/{post}/edit"), &neo, "message=mine&op=post").await.status, StatusCode::FORBIDDEN);
    assert_eq!(s.post(&format!("/forums/post/{post}/delete"), &neo, "").await.status, StatusCode::FORBIDDEN);
    assert_eq!(s.post(&format!("/forums/post/{}/delete", post - 1), &neo, "").await.status, StatusCode::FORBIDDEN);
    s.post(&format!("/forums/post/{post}/edit"), &trin, "message=changed+zebra&op=post").await;
    assert!(s.get(&format!("/forums/topic/{topic}"), "").await.body.contains("changed zebra"));
    assert!(s.get("/forums/search/results?keywords=zebra", "").await.body.contains("Hello"));
    assert!(s.get("/forums", &neo).await.body.contains("folder_new_big.gif"), "Trin's answer is new for Neo");
    s.post(&format!("/forums/post/{post}/delete"), &trin, "").await;
    assert_eq!(s.number("SELECT replies FROM forum_topics").await, 0);
    s.post(&format!("/forums/post/{}/delete", post - 1), &neo, "").await;
    assert_eq!(s.number("SELECT COUNT(*) FROM forum_topics").await, 0, "a topic goes with its last post");
    assert!(!s.get("/forums/search/results?keywords=zebra", "").await.body.contains("Hello"));

    s.post("/admin/forums/config", &owner, "forum_flood=60").await;
    s.topic(&neo, 1, "One", "").await;
    assert!(s.post("/forums/1/new", &neo, "subject=Two&message=x&op=post").await.body.contains("so soon after your last"));
    assert_eq!(s.number("SELECT COUNT(*) FROM forum_topics").await, 1);
}

#[tokio::test]
async fn polls() {
    let (s, owner) = board().await;
    let neo = s.member(&owner, "Neo").await;
    let options = "&poll_title=Good%3F&poll_option_id=0&poll_option_text=Yes&poll_option_id=0&poll_option_text=No&poll_length=0";
    let topic = s.topic(&neo, 1, "Poll", options).await;
    assert_eq!(s.number("SELECT COUNT(*) FROM forum_poll_options").await, 2);
    assert_eq!(s.post(&format!("/forums/topic/{topic}/vote"), "", "vote_id=1").await.status, StatusCode::UNAUTHORIZED);
    assert!(s.post(&format!("/forums/topic/{topic}/vote"), &neo, "vote_id=9").await.body.contains("must specify an option"));
    s.post(&format!("/forums/topic/{topic}/vote"), &neo, "vote_id=1").await;
    assert!(s.post(&format!("/forums/topic/{topic}/vote"), &neo, "vote_id=2").await.body.contains("already voted"));
    assert_eq!(s.number("SELECT SUM(votes) FROM forum_poll_options").await, 1);
    assert!(s.get(&format!("/forums/topic/{topic}"), &neo).await.body.contains("Good?"));
}

#[tokio::test]
async fn permissions() {
    let (s, owner) = board().await;
    let (neo, trin) = (s.member(&owner, "Neo").await, s.member(&owner, "Trin").await);
    let topic = s.topic(&owner, 1, "Secret", "").await;
    let private = "simple=2222222322";
    assert!(s.post("/admin/forums/permissions/1", &owner, private).await.body.contains("updated successfully"));
    s.post("/admin/forums/permissions/1", &owner, "simple=9999999999").await;
    assert_eq!(s.number("SELECT COUNT(*) FROM forums WHERE levels = '2222222322'").await, 1);
    // Hidden: neither in the list, nor in search, nor in the block.
    for who in [&neo, ""] {
        assert!(!s.get("/forums", who).await.body.contains("About Talk"));
        assert_ne!(s.get(&format!("/forums/topic/{topic}"), who).await.status, StatusCode::OK);
        assert_ne!(s.get("/forums/1", who).await.status, StatusCode::OK);
        assert!(!s.get("/forums/search/results?keywords=first", who).await.body.contains("Secret"));
    }
    assert!(s.get("/forums/1", &owner).await.body.contains("Secret"));

    // Through a group.
    let p = s.post("/admin/forums/groups/new", &owner, "group_name=Crew&group_description=x&username=Trin&group_type=0").await;
    assert!(p.body.contains("successfully created"), "{}", p.body);
    s.post("/admin/forums/groupperms/1", &owner, "access1=1&moderator1=0&access2=0&moderator2=0").await;
    assert!(s.get(&format!("/forums/topic/{topic}"), &trin).await.body.contains("First text"));
    assert_ne!(s.get("/forums/1", &neo).await.status, StatusCode::OK);
    s.post("/forums/groups/1", &neo, "op=join").await;
    s.mail("request to join your group").await;
    assert_ne!(s.get("/forums/1", &neo).await.status, StatusCode::OK, "not before it is approved");
    let id = s.number("SELECT id FROM users WHERE username = 'Neo'").await;
    s.post("/forums/groups/1", &neo, &format!("op=approve&members={id}")).await;
    assert_eq!(s.number("SELECT COUNT(*) FROM usergroup_members WHERE pending").await, 1, "only by the group's moderator");
    s.post("/forums/groups/1", &trin, &format!("op=approve&members={id}")).await;
    assert_eq!(s.get("/forums/1", &neo).await.status, StatusCode::OK);
    let p = s.post(&format!("/admin/forums/userperms/{id}"), &owner, "access1=0&moderator1=0&access2=0&moderator2=0").await;
    assert!(p.body.contains("can still enter these forums because of a usergroup: Talk"), "{}", p.body);

    // Only reading, given to one member.
    s.post("/forums/groups/1", &trin, &format!("op=remove&members={id}")).await;
    s.post(&format!("/admin/forums/userperms/{id}"), &owner, "access1_0=1&access1_1=1&moderator1=0").await;
    assert_eq!(s.get(&format!("/forums/topic/{topic}"), &neo).await.status, StatusCode::OK);
    assert_ne!(s.post(&format!("/forums/topic/{topic}/reply"), &neo, "message=x&op=post").await.status, StatusCode::OK);
    assert!(s.get(&format!("/admin/forums/userperms/{id}"), &owner).await.body.contains("access1_9"), "partly allowed shows the long form");
}

#[tokio::test]
async fn moderation() {
    let (s, owner) = board().await;
    let (neo, trin) = (s.member(&owner, "Neo").await, s.member(&owner, "Trin").await);
    let topic = s.topic(&neo, 1, "Mess", "").await;
    let (a, b) = (s.reply(&neo, topic, "second").await, s.reply(&trin, topic, "third").await);
    let act = format!("topic_id_list={topic}&op=");
    assert_eq!(s.get("/forums/1/moderate", &trin).await.status, StatusCode::FORBIDDEN);
    assert_eq!(s.post("/forums/1/moderate", &trin, &format!("{act}lock")).await.status, StatusCode::FORBIDDEN);
    let id = s.number("SELECT id FROM users WHERE username = 'Trin'").await;
    s.post(&format!("/admin/forums/userperms/{id}"), &owner, "access1=0&moderator1=1&access2=0&moderator2=0").await;

    s.post("/forums/1/moderate", &trin, &format!("{act}lock")).await;
    assert!(s.post(&format!("/forums/topic/{topic}/reply"), &neo, "message=x&op=post").await.body.contains("locked"));
    assert_eq!(s.number("SELECT COUNT(*) FROM forum_posts").await, 3);
    s.post("/forums/1/moderate", &trin, &format!("{act}unlock")).await;
    s.post(&format!("/forums/topic/{topic}/split"), &trin, &format!("subject=Apart&new_forum=2&op=beyond&post_id_list={a}")).await;
    assert_eq!(s.number("SELECT replies FROM forum_topics WHERE title = 'Apart' AND forum_id = 2").await, 1);
    assert_eq!(s.number("SELECT replies FROM forum_topics WHERE title = 'Mess'").await, 0);
    let apart = s.number("SELECT id FROM forum_topics WHERE title = 'Apart'").await;
    assert_eq!(s.post("/forums/2/moderate", &trin, &format!("topic_id_list={apart}&op=delete&confirm=1")).await.status, StatusCode::FORBIDDEN, "moderator of the other forum only");
    s.post("/forums/1/moderate", &trin, &format!("topic_id_list={apart}&op=delete&confirm=1")).await;
    assert_eq!(s.number("SELECT COUNT(*) FROM forum_topics").await, 2, "a topic of another forum");
    assert_eq!(s.get(&format!("/forums/post/{b}/ip"), &neo).await.status, StatusCode::FORBIDDEN);

    s.post("/forums/1/moderate", &trin, &format!("{act}move&confirm=1&new_forum=2&move_leave_shadow=1")).await;
    assert_eq!(s.number("SELECT forum_id FROM forum_topics WHERE title = 'Mess' AND moved_to IS NULL").await, 2);
    assert!(s.get("/forums/1", "").await.body.contains("Mess"), "a sign stays");
    let (sign, old) = (s.number("SELECT id FROM forum_topics WHERE moved_to IS NOT NULL").await, topic);
    assert_eq!(s.get(&format!("/forums/topic/{sign}"), "").await.location, format!("/forums/topic/{old}"));
    s.post("/admin/forums/manage", &owner, "op=resync:1").await;
    assert_eq!(s.number("SELECT COUNT(*) FROM forum_topics WHERE moved_to IS NOT NULL").await, 1, "and survives a resync");
    assert!(s.post("/forums/2/moderate", &owner, &format!("{act}delete")).await.body.contains("Are you sure"));
    s.post("/forums/2/moderate", &owner, &format!("{act}delete&confirm=1")).await;
    assert_eq!(s.number("SELECT COUNT(*) FROM forum_topics").await, 1);
}

#[tokio::test]
async fn messages() {
    let (s, owner) = board().await;
    let (neo, trin, eve) = (s.member(&owner, "Neo").await, s.member(&owner, "Trin").await, s.member(&owner, "Eve").await);
    assert_eq!(s.get("/private-messages", "").await.status, StatusCode::UNAUTHORIZED);
    let send = "username=Trin&subject=Hi&message=Psst&op=post";
    assert!(s.post("/private-messages/new", &neo, "username=Nobody&subject=Hi&message=x&op=post").await.body.contains("no such user"));
    assert!(s.post("/private-messages/new", &neo, send).await.body.contains("has been sent"));
    let id = s.number("SELECT id FROM private_messages").await;
    let at = format!("/private-messages/{id}");
    for path in [at.clone(), format!("{at}/edit"), format!("/private-messages/new?quote={id}")] { assert_ne!(s.get(&path, &eve).await.status, StatusCode::OK, "{path}"); }
    s.post(&at, &eve, "op=save").await;
    s.post("/private-messages", &eve, &format!("mark={id}&confirm=1")).await;
    assert_eq!(s.number("SELECT COUNT(*) FROM private_messages WHERE box = 'inbox'").await, 1);
    assert!(s.get("/private-messages/outbox", &neo).await.body.contains("Hi"));
    s.post(&format!("{at}/edit"), &neo, "subject=Hi&message=Changed&op=post").await;

    assert!(s.get("/", &trin).await.body.contains("New private message"));
    assert!(s.get(&at, &trin).await.body.contains("Changed"));
    assert!(!s.get("/", &trin).await.body.contains("New private message"));
    assert!(!s.get("/private-messages/outbox", &neo).await.body.contains("Hi</a>") && s.get("/private-messages/sentbox", &neo).await.body.contains("Hi"));
    assert_ne!(s.post(&format!("{at}/edit"), &neo, "subject=Hi&message=Late&op=post").await.status, StatusCode::OK, "it has been read");
    s.post(&at, &trin, "op=save").await;
    assert!(s.get("/private-messages/savebox", &trin).await.body.contains("Hi"));
    s.post("/private-messages/savebox", &trin, "op=all&confirm=1").await;
    assert_eq!(s.number("SELECT COUNT(*) FROM private_messages").await, 1, "the sender keeps a copy");

    s.post("/admin/forums/config", &owner, "pm_inbox=2").await;
    for _ in 0..3 { s.post("/private-messages/new", &neo, send).await; }
    assert_eq!(s.number("SELECT COUNT(*) FROM private_messages WHERE box = 'inbox'").await, 2);
    let neo_id = s.number("SELECT id FROM users WHERE username = 'Neo'").await;
    s.post(&format!("/admin/forums/users/{neo_id}"), &owner, "allow_pm=0&rank=1").await;
    assert_eq!(s.post("/private-messages/new", &neo, send).await.status, StatusCode::FORBIDDEN);
    assert_eq!(s.number("SELECT rank_id FROM users WHERE username = 'Neo'").await, 1);
}

#[tokio::test]
async fn managing() {
    let (s, owner) = board().await;
    // Order, deleting with and without the contents.
    s.post("/admin/forums/manage", &owner, "op=down:1").await;
    let index = s.get("/forums", "").await.body;
    assert!(index.find("About Help") < index.find("About Talk"));
    let topic = s.topic(&owner, 1, "Kept", "").await;
    s.post("/admin/forums/manage/1/delete", &owner, "").await;
    assert_eq!(s.number("SELECT COUNT(*) FROM forums").await, 2, "no choice, no deleting");
    assert!(s.get("/admin/forums/manage/category/1/delete", &owner).await.body.contains("need to delete all forums"));
    s.post("/admin/forums/manage/1/delete", &owner, "to=2").await;
    assert_eq!(s.number("SELECT forum_id FROM forum_topics").await, 2);
    assert_eq!(s.get(&format!("/forums/topic/{topic}"), "").await.status, StatusCode::OK);
    s.post("/admin/forums/manage", &owner, "op=add&title=Second").await;
    s.post("/admin/forums/manage/category/1/delete", &owner, "to=2").await;
    assert_eq!(s.number("SELECT category_id FROM forums").await, 2);
    s.post("/admin/forums/manage/2/delete", &owner, "to=0").await;
    assert_eq!(s.number("SELECT (SELECT COUNT(*) FROM forums) + (SELECT COUNT(*) FROM forum_posts) + (SELECT COUNT(*) FROM forum_topics)").await, 0);
    s.post("/admin/forums/manage/category/2/delete", &owner, "").await;
    assert_eq!(s.number("SELECT COUNT(*) FROM forum_categories").await, 0);
}

#[tokio::test]
async fn pruning() {
    let (s, owner) = board().await;
    for (title, more) in [("Old", ""), ("New", ""), ("News", "&topictype=2")] { s.topic(&owner, 1, title, more).await; }
    sqlx::query("UPDATE forum_topics SET last_at = ? WHERE title <> 'New'").bind(now() - 40 * 86400).execute(&s.app.db).await.unwrap();
    s.post("/admin/forums/prune/1", &owner, "prunedays=3O").await;
    s.post("/admin/forums/prune/1", &owner, "").await;
    assert_eq!(s.number("SELECT COUNT(*) FROM forum_topics").await, 3, "a typing error deletes nothing");
    let form = "forumname=Talk&category=1&locked=0&prune=1&prune_every=1&prune_days=";
    assert!(s.post("/admin/forums/manage/1", &owner, &format!("{form}0")).await.body.contains("did not set a frequency"));
    s.post("/admin/forums/manage/1", &owner, &format!("{form}30")).await;
    blocks::upkeep(&s.app).await.unwrap();
    assert_eq!(s.number("SELECT COUNT(*) FROM forum_topics").await, 3, "switched off for the whole board");
    s.post("/admin/forums/config", &owner, "forum_prune=1").await;
    blocks::upkeep(&s.app).await.unwrap();
    assert_eq!(s.number("SELECT COUNT(*) FROM forum_topics").await, 2, "the announcement stays");
    s.post("/admin/forums/prune/0", &owner, "prunedays=").await;
    assert_eq!(s.number("SELECT COUNT(*) FROM forum_topics").await, 1);
}

#[tokio::test]
async fn unwanted() {
    let (s, owner) = board().await;
    let neo = s.member(&owner, "Neo").await;
    s.topic(&neo, 1, "Darned+darnit", "").await;
    s.post("/admin/forums/words/0", &owner, "word=darn*&replacement=%2A%2A%2A").await;
    let page = s.get("/forums/1", "").await.body;
    assert!(page.contains("*** ***") && !page.to_lowercase().contains("darn"), "{page}");
    s.post("/admin/forums/disallow", &owner, "disallowed_user=root*").await;
    assert!(s.post("/admin/forums/disallow", &owner, "disallowed_user=ne*").await.body.contains("could not be disallowed"));
    s.post("/admin/forums/ban", &owner, "username=Neo&ban_ip=203.0.113.0-203.0.113.255&ban_email=%2A@spam.example").await;
    let join = |name: &str, mail: &str| format!("username={name}&user_email={mail}&user_password=correct+horse&vpass=correct+horse&op=finish");
    for (name, mail) in [("Rooty", "a@ok.example"), ("Darnella", "b@ok.example"), ("Spammer", "x@spam.example")] {
        s.post("/your-account/new", "", &join(name, mail)).await;
        assert_eq!(s.number("SELECT (SELECT COUNT(*) FROM pending_users) + (SELECT COUNT(*) FROM users)").await, 2, "{name}");
    }
    assert_eq!(s.get("/forums", &neo).await.status, StatusCode::FORBIDDEN);
    assert_eq!(s.get("/private-messages", &neo).await.status, StatusCode::FORBIDDEN);
    let from = |ip: &str| Request::get("/forums").header("x-forwarded-for", ip).body(Body::empty()).unwrap();
    assert_eq!(s.send(from("203.0.113.9")).await.status, StatusCode::FORBIDDEN);
    assert_eq!(s.send(from("203.0.114.9")).await.status, StatusCode::OK);
    let page = s.get("/admin/forums/ban", &owner).await.body;
    assert!(page.contains("203.0.113.*") && page.contains("*@spam.example") && page.contains(">Neo<"));
    let id = s.number("SELECT id FROM forum_bans WHERE user_id IS NOT NULL").await;
    s.post("/admin/forums/ban", &owner, &format!("unban={id}")).await;
    assert_eq!(s.get("/forums", &neo).await.status, StatusCode::OK);
    s.post("/admin/forums/config", &owner, "forum_closed=1").await;
    assert_eq!((s.get("/forums", &neo).await.status, s.get("/forums", &owner).await.status), (StatusCode::SERVICE_UNAVAILABLE, StatusCode::OK));
}

#[tokio::test]
async fn pictures() {
    let (s, owner) = board().await;
    let p = s.upload("/admin/forums/images", &owner, &[("list", None, b"smilies"), ("id", None, b"0"), ("image", Some("a.gif"), b"<svg onload=alert(1)>")]).await;
    assert!(p.body.contains("must be a small GIF"));
    let p = s.upload("/admin/forums/images", &owner, &[("list", None, b"smilies"), ("id", None, b"0"), ("image", Some("my.gif"), GIF)]).await;
    assert_eq!(p.location, "/admin/forums/smilies/0?image=upload:1");
    assert_eq!(s.get("/forums/image/1", "").await.status, StatusCode::OK);
    assert!(s.get(&p.location, &owner).await.body.contains("<option value=\"upload:1\" selected>my.gif"));
    s.post("/admin/forums/smilies/0", &owner, "smile_code=:my:&smile_url=upload:1&smile_emotion=Mine").await;
    let pack = s.get("/admin/forums/smilies/export", &owner).await.body;
    assert!(pack.contains("my.gif=+:Mine=+::my:\n") && pack.contains("icon_smile.gif=+:Smile=+::)\n"), "{pack}");

    let pack = "new.gif=+:New=+::new:\r\nicon_smile.gif=+:Grin=+::)\nlost.gif=+:Lost=+::lost:\n";
    let p = s.upload("/admin/forums/smilies/import", &owner, &[("pack", Some("x.pak"), pack.as_bytes()), ("images", Some("new.gif"), GIF), ("images", Some("other.gif"), GIF), ("clear_current", None, b"1"), ("replace", None, b"1")]).await;
    assert!(p.body.contains("imported successfully") && p.body.contains("1 smileys were left out"), "{}", p.body);
    assert_eq!(s.number("SELECT COUNT(*) FROM forum_smilies").await, 2);
    assert_eq!(s.number("SELECT COUNT(*) FROM forum_images").await, 1, "pictures nobody shows are gone");
    let id = s.number("SELECT id FROM forum_smilies WHERE code = ':new:'").await;
    s.post(&format!("/admin/forums/smilies/{id}/delete"), &owner, "").await;
    assert_eq!(s.number("SELECT COUNT(*) FROM forum_images").await, 0);
}

#[tokio::test]
async fn rights() {
    let (s, owner) = board().await;
    let (neo, editor, chief) = (s.member(&owner, "Neo").await, s.admin(&owner, "Ed", "&right=News").await, s.admin(&owner, "Chief", "&right=Forums").await);
    let pages = ["", "/config", "/massemail", "/avatars", "/users", "/users/1", "/manage", "/manage/new", "/manage/1", "/manage/1/delete", "/manage/category/1", "/permissions", "/permissions/1",
        "/prune", "/prune/1", "/groups", "/groups/new", "/groupperms", "/userperms", "/userperms/1", "/ranks", "/ranks/1", "/smilies", "/smilies/export", "/smilies/import", "/smilies/1", "/words", "/words/0", "/disallow", "/ban"];
    for p in pages {
        let path = format!("/admin/forums{p}");
        assert_ne!(s.get(&path, &neo).await.status, StatusCode::OK, "{path}");
        assert_eq!(s.get(&path, &editor).await.status, StatusCode::FORBIDDEN, "{path}");
        assert_eq!(s.get(&path, &chief).await.status, StatusCode::OK, "{path}");
    }
    for p in ["/config", "/massemail", "/users/1", "/manage", "/manage/new", "/manage/1", "/manage/1/delete", "/manage/category/1", "/manage/category/1/delete", "/permissions/1", "/prune/0", "/groups/new",
        "/userperms/1", "/ranks/0", "/ranks/1/delete", "/smilies/0", "/smilies/1/delete", "/words/0", "/words/1/delete", "/disallow", "/ban"] {
        assert_eq!(s.post(&format!("/admin/forums{p}"), &editor, "x=1").await.status, StatusCode::FORBIDDEN, "{p}");
    }
    for p in ["/images", "/smilies/import"] { assert_eq!(s.upload(&format!("/admin/forums{p}"), &editor, &[("id", None, b"0")]).await.status, StatusCode::FORBIDDEN, "{p}"); }
    s.post("/admin/forums/massemail", &chief, "g=0&subject=Dear+all&message=Party").await;
    s.mail("Party").await;
    for _ in 0..100 { if s.mails().iter().filter(|m| m.contains("Party")).count() == 4 { return } tokio::time::sleep(std::time::Duration::from_millis(20)).await }
    panic!("everybody gets a mail: {:?}", s.mails());
}
