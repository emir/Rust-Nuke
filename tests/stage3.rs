//! News, topics, submissions, surveys, and the comments they share.
mod common;
use axum::{body::Body, http::{Request, StatusCode}};
use common::Site;
use rust_nuke::{blocks, db::now};

const STORY: &str = "subject=First+story&topic=1&hometext=Short+intro&bodytext=Long+text&ihome=1&acomm=1&automated=0";

async fn publish(s: &Site, who: &str, form: &str) -> i64 {
    let p = s.post("/admin/news", who, &format!("{form}&op=post")).await;
    assert_eq!((p.status, p.location.as_str()), (StatusCode::SEE_OTHER, "/admin"), "{}", p.body);
    s.number("SELECT MAX(id) FROM stories").await
}

#[tokio::test]
async fn stories() {
    let s = Site::new().await;
    let owner = s.owner().await;
    let p = s.post("/admin/news", &owner, &format!("{STORY}&op=preview")).await;
    assert!(p.body.contains("Preview Story") && p.body.contains("Long text"));
    for bad in ["subject=&topic=1&hometext=x", "subject=x&topic=99&hometext=x", "subject=x&topic=1&hometext=x&catid=7", "subject=x&topic=1&hometext=x&automated=1&year=2030&month=2&day=30",
        "subject=x&topic=1&hometext=x&pollTitle=P&option1=only+one"] {
        assert_eq!(s.post("/admin/news", &owner, &format!("{bad}&op=post")).await.status, StatusCode::OK, "{bad}");
    }
    assert_eq!(s.number("SELECT COUNT(*) FROM stories").await, 0);

    let id = publish(&s, &owner, &format!("{STORY}&assotop=1&pollTitle=Good%3F&option1=Yes&option2=No")).await;
    let home = s.get("/", "").await.body;
    assert!(home.contains("First story") && home.contains("Short intro") && !home.contains("Long text") && home.contains("bytes more"));
    let page = s.get(&format!("/news/{id}"), "").await.body;
    for text in ["Long text", "Good?", "Associated Topics", "Article Rating", "Related Links"] { assert!(page.contains(text), "{text}"); }
    assert!(!page.contains("/friend\""), "only members send mail");
    assert_eq!(s.number("SELECT reads FROM stories").await, 1);
    assert!(s.get(&format!("/news/{id}/print"), "").await.body.contains("The URL for this story is:"));
    let feed = s.get("/backend.xml", "").await.body;
    assert!(feed.starts_with("<?xml") && feed.contains("<title>First story</title>"));

    // Published later, by the clock.
    let later = publish(&s, &owner, "subject=Tomorrow&topic=1&hometext=x&automated=1&year=2099&month=1&day=1&hour=0&min=0").await;
    assert_eq!(s.get(&format!("/news/{later}"), "").await.status, StatusCode::NOT_FOUND);
    assert!(!s.get("/news", "").await.body.contains("Tomorrow") && s.get("/admin", &owner).await.body.contains("2099-01-01@00:00:00"));
    sqlx::query("UPDATE stories SET published_at = ? WHERE id = ?").bind(now() - 5).bind(later).execute(&s.app.db).await.unwrap();
    blocks::upkeep(&s.app).await.unwrap();
    assert_eq!(s.get(&format!("/news/{later}"), "").await.status, StatusCode::OK);

    let form = STORY.replace("First", "Changed");
    assert_eq!(s.post(&format!("/admin/news/{id}"), &owner, &form).await.location, format!("/news/{id}"));
    assert!(s.get(&format!("/news/{id}"), "").await.body.contains("Changed story"));

    // News administrators keep to their own stories, others stay out.
    let news = s.admin(&owner, "Editor", "&right=News").await;
    let other = s.admin(&owner, "Clerk", "&right=FAQ").await;
    for (who, path) in [(&news, format!("/admin/news/{id}")), (&news, format!("/admin/news/{id}/delete")), (&other, "/admin/news".into()), (&other, "/admin/submissions".into()), (&other, "/admin/topics".into())] {
        assert_eq!(s.get(&path, who).await.status, StatusCode::FORBIDDEN, "{path}");
    }
    assert_eq!(s.post(&format!("/admin/news/{id}/delete"), &news, "").await.status, StatusCode::FORBIDDEN);
    let own = publish(&s, &news, STORY).await;
    assert_eq!(s.post(&format!("/admin/news/{own}/delete"), &news, "").await.status, StatusCode::SEE_OTHER);
    assert_eq!(s.number("SELECT COUNT(*) FROM stories").await, 2);
}

#[tokio::test]
async fn rating_and_friends() {
    let s = Site::new().await;
    let owner = s.owner().await;
    let id = publish(&s, &owner, STORY).await;
    let neo = s.member(&owner, "Neo").await;
    let rate = format!("/news/{id}/rate");
    assert!(s.post(&rate, &neo, "score=9").await.body.contains("any score"));
    assert!(s.post(&rate, &neo, "score=4").await.body.contains("Thanks for voting"));
    assert!(s.post(&rate, &neo, "score=1").await.body.contains("already voted"));
    assert!(s.post_from("10.0.0.1", &rate, "score=5").await.body.contains("Thanks for voting"));
    assert!(s.post_from("10.0.0.1", &rate, "score=5").await.body.contains("already voted"));
    sqlx::query("UPDATE story_votes SET created_at = created_at - 90000").execute(&s.app.db).await.unwrap();
    assert!(s.post_from("10.0.0.1", &rate, "score=5").await.body.contains("Thanks for voting"), "another day");
    assert!(s.post(&rate, &neo, "score=1").await.body.contains("already voted"), "members only once");
    assert_eq!(s.number("SELECT SUM(score) FROM story_votes").await, 14);

    let friend = format!("/news/{id}/friend");
    assert_eq!(s.get(&friend, "").await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(s.post(&friend, "", "yname=a&ymail=a@example.com&fname=b&fmail=b@example.com").await.status, StatusCode::UNAUTHORIZED);
    assert!(s.post(&friend, &neo, "yname=Neo&ymail=neo@example.com&fname=Tri&fmail=wrong").await.body.contains("Invalid Email"));
    s.post(&friend, &neo, "yname=Neo%0D%0ABcc: x@example.com&ymail=neo@example.com&fname=Tri&fmail=tri@example.com").await;
    let mail = s.mail("To: tri@example.com").await;
    assert!(mail.contains("First story") && !mail.contains("\nBcc:"));
}

#[tokio::test]
async fn categories() {
    let s = Site::new().await;
    let owner = s.owner().await;
    for name in ["Tips", "Notes"] { assert!(s.post("/admin/news/categories/add", &owner, &format!("title={name}")).await.body.contains("New Category Added!")); }
    assert!(s.post("/admin/news/categories/add", &owner, "title=Tips").await.body.contains("already exists!"));
    assert!(s.post("/admin/news/categories/edit", &owner, "id=2&title=Tips").await.body.contains("already exists!"));
    assert!(s.post("/admin/news/categories/edit", &owner, "id=2&title=Remarks").await.body.contains("Category Saved!"));
    let id = publish(&s, &owner, "subject=Hidden&topic=1&hometext=x&catid=1&ihome=0&acomm=1").await;
    assert!(!s.get("/news", "").await.body.contains("Hidden"), "not for the first page");
    assert!(s.get("/news/category/1", "").await.body.contains("Hidden"));
    assert!(s.post("/admin/news/categories/delete", &owner, "id=1").await.body.contains("Move my Stories"));
    assert!(s.post("/admin/news/categories/1/move", &owner, "to=2").await.body.contains("move has been completed"));
    assert!(s.get("/news/category/2", "").await.body.contains("Hidden"));
    assert_eq!(s.get("/news/category/1", "").await.status, StatusCode::NOT_FOUND);
    assert!(s.post("/admin/news/categories/delete", &owner, "id=2&all=1").await.body.contains("Category Deleted!"));
    assert_eq!(s.get(&format!("/news/{id}"), "").await.status, StatusCode::NOT_FOUND, "deleted with its category");
}

#[tokio::test]
async fn submissions() {
    let s = Site::new().await;
    let owner = s.owner().await;
    let neo = s.member(&owner, "Neo").await;
    let text = "subject=Big+news&topic=1&story=%3Cscript%3Ealert(1)%3C/script%3EHello&storyext=&posttype=html";
    let p = s.post("/submit-news", &neo, &format!("{text}&op=preview")).await;
    assert!(p.body.contains("News Submission Preview") && !p.body.contains("<script>alert"));
    assert!(s.post("/submit-news", &neo, "subject=&story=x&op=ok").await.body.contains("compulsory"));
    s.post("/submit-news", "", &format!("{text}&op=ok&website=spam")).await;
    assert_eq!(s.number("SELECT COUNT(*) FROM submissions").await, 0);
    for who in [neo.as_str(), "", ""] { assert!(s.post("/submit-news", who, &format!("{text}&op=ok")).await.body.contains("Thanks for your submission!")); }
    assert!(!s.get("/news", "").await.body.contains("Big news"));
    assert!(s.get("/admin/submissions", &owner).await.body.contains("Big news"));
    s.post("/admin/groups/points", &owner, "story=5").await;
    let before = s.number("SELECT points FROM users WHERE username = 'Neo'").await;
    let post = "subject=Big+news&topic=1&hometext=Hello&notes=Edited&ihome=1&acomm=1&op=post";
    assert!(s.get("/admin/submissions/1", &owner).await.body.contains("Hello"));
    assert_eq!(s.post("/admin/submissions/1", &owner, post).await.location, "/admin/submissions");
    assert_eq!(s.post("/admin/submissions/1", &owner, post).await.status, StatusCode::NOT_FOUND, "published once");
    let page = s.get("/news", "").await.body;
    assert!(page.contains("/your-account/user/Neo") && page.contains("Edited"));
    assert!(s.number("SELECT points FROM users WHERE username = 'Neo'").await > before);
    assert!(s.get("/your-account/user/Neo", "").await.body.contains("Last 10 News Submissions"));
    assert_eq!(s.post("/admin/submissions/2", &owner, "op=delete").await.location, "/admin/submissions");
    s.post("/admin/submissions/delete", &owner, "").await;
    assert_eq!(s.number("SELECT COUNT(*) FROM submissions").await, 0);
}

#[tokio::test]
async fn archive_and_topics() {
    let s = Site::new().await;
    let owner = s.owner().await;
    let id = publish(&s, &owner, STORY).await;
    sqlx::query("UPDATE stories SET published_at = 1078358400").execute(&s.app.db).await.unwrap(); // 2004-03-04
    assert!(s.get("/stories-archive", "").await.body.contains("March, 2004"));
    assert!(s.get("/stories-archive/2004/3", "").await.body.contains("First story"));
    assert!(!s.get("/stories-archive/2004/4", "").await.body.contains("/news/1\""));
    assert!(s.get("/stories-archive/all", "").await.body.contains("First story"));
    for bad in ["/stories-archive/2004/13", "/stories-archive/2004/0", "/stories-archive/999999999/12"] { assert_eq!(s.get(bad, "").await.status, StatusCode::NOT_FOUND, "{bad}"); }

    assert_eq!(s.post("/admin/topics", &owner, "topicname=ga+mes&topictext=Games&topicimage=../../x").await.location, "/admin/topics");
    assert!(s.post("/admin/topics", &owner, "topicname=games&topictext=Again").await.body.contains("already exists"));
    s.post("/admin/topics/2", &owner, "topicname=games&topictext=Games&name=Site&url=javascript:alert(1)").await;
    assert_eq!(s.number("SELECT COUNT(*) FROM topic_links WHERE url LIKE 'javascript%'").await, 0);
    s.post("/admin/topics/1", &owner, "topicname=rustnuke&topictext=Rust-Nuke&name=Site&url=https://example.com/a").await;
    assert!(s.get(&format!("/news/{id}"), "").await.body.contains("https://example.com/a"));

    // The smallest GIF there is, and something that is no picture.
    let gif = b"GIF89a\x01\x00\x01\x00\x00\x00\x00;";
    for (bytes, good) in [(&gif[..], true), (&b"<svg onload=alert(1)>"[..], false)] {
        let mut body = b"--X\r\nContent-Disposition: form-data; name=\"image\"; filename=\"a.gif\"\r\n\r\n".to_vec();
        body.extend_from_slice(bytes); body.extend_from_slice(b"\r\n--X--\r\n");
        let req = Request::post("/admin/topics/2/image").header("cookie", &owner).header("sec-fetch-site", "same-origin").header("content-type", "multipart/form-data; boundary=X");
        assert_eq!(s.send(req.body(Body::from(body)).unwrap()).await.status == StatusCode::SEE_OTHER, good);
    }
    assert_eq!(s.get("/topics/2/image", "").await.status, StatusCode::OK);
    assert!(s.get("/topics", "").await.body.contains("/topics/2/image?"));
    s.post("/admin/topics/1/delete", &owner, "").await;
    assert_eq!(s.number("SELECT COUNT(*) FROM stories").await, 0);
}

#[tokio::test]
async fn surveys() {
    let s = Site::new().await;
    let owner = s.owner().await;
    let neo = s.member(&owner, "Neo").await;
    assert!(s.get("/", "").await.body.contains("action=\"/surveys/1/vote\""), "in a block");
    for (who, vote) in [(neo.as_str(), 1), (neo.as_str(), 2), ("", 2)] {
        assert_eq!(s.post("/surveys/1/vote", who, &format!("voteID={vote}")).await.location, "/surveys/1/results");
    }
    assert_eq!(s.number("SELECT COUNT(*) FROM poll_votes").await, 1, "signing out gives no second vote");
    for vote in [99, 2, 1] { s.post_from("10.0.0.1", "/surveys/1/vote", &format!("voteID={vote}")).await; }
    assert_eq!(s.number("SELECT COUNT(*) FROM poll_votes").await, 2);
    assert!(s.get("/surveys/1/results", "").await.body.contains("50.00% (1)"));
    assert_eq!(s.get("/surveys/9", "").await.status, StatusCode::NOT_FOUND);

    assert!(s.post("/admin/surveys", &owner, "pollTitle=New&option1=a").await.body.contains("at least two"));
    let form = "pollTitle=New&option1=a&option3=c&subject=Vote+now&topic=1&hometext=Please&ihome=1&acomm=1";
    assert_eq!(s.post("/admin/surveys", &owner, form).await.location, "/admin");
    assert!(s.get("/news", "").await.body.contains("Vote now") && s.get("/", "").await.body.contains("/surveys/2/vote"));
    s.post("/surveys/2/vote", &neo, "voteID=3").await;
    s.post("/admin/surveys/2", &owner, "pollTitle=Newer&option1=a&option2=b").await;
    assert_eq!(s.number("SELECT COUNT(*) FROM poll_votes WHERE poll_id = 2").await, 0, "votes go with their option");
    s.post("/admin/surveys/2/delete", &owner, "").await;
    assert_eq!(s.number("SELECT COUNT(*) FROM polls").await, 1);
}

#[tokio::test]
async fn comments() {
    let s = Site::new().await;
    let owner = s.owner().await;
    let (neo, tri) = (s.member(&owner, "Neo").await, s.member(&owner, "Trinity").await);
    let id = publish(&s, &owner, STORY).await;
    let (page, reply) = (format!("/news/{id}"), format!("/news/{id}/reply"));
    assert!(s.get(&reply, &neo).await.body.contains("Re: First story"));
    assert!(s.post(&reply, &neo, "subject=Hi&comment=Draft&op=preview").await.body.contains("Draft"));
    assert!(s.post(&reply, &neo, "subject=Hi&comment=&op=ok").await.body.contains("empty"));
    assert_eq!(s.number("SELECT COUNT(*) FROM comments").await, 0);
    s.post(&reply, &neo, "subject=Hi&comment=%3Cimg+src=x+onerror=alert(1)%3E%3Cb%3Ebold%3C/b%3E&posttype=html&op=ok").await;
    s.post(&reply, &tri, "subject=Answer&comment=Sure&op=ok&to=1").await;
    let body = s.get(&page, "").await.body;
    assert!(body.contains("<b>bold</b>") && !body.contains("onerror") && body.contains("Answer"));
    for mode in ["flat", "nested", "thread", "nocomments"] {
        assert_eq!(s.get(&format!("{page}?mode={mode}&order=2&thold=-1"), "").await.body.contains("Sure"), ["flat", "nested"].contains(&mode), "{mode}");
    }
    assert!(s.get(&format!("{page}/comments/2"), "").await.body.contains("Sure"));
    assert_eq!(s.get("/surveys/1/comments/2", "").await.status, StatusCode::NOT_FOUND, "belongs to a story");
    assert_eq!(s.post("/surveys/1/reply", &neo, "subject=x&comment=x&op=ok&to=1").await.status, StatusCode::NOT_FOUND);
    s.post("/surveys/1/reply", &neo, "subject=Poll&comment=Fine&op=ok").await;
    assert!(s.get("/surveys/1/results", "").await.body.contains("Fine"));
    // Guests write only when they are allowed to, and programs never.
    assert_eq!(s.post(&reply, "", "subject=x&comment=x&op=ok").await.status, StatusCode::FORBIDDEN);
    s.app.change_settings(|c| c.anon_post = true).await.unwrap();
    s.post(&reply, "", "subject=Spam&comment=x&op=ok&website=x").await;
    assert_eq!(s.number("SELECT COUNT(*) FROM comments").await, 3);
    assert!(s.get("/your-account/user/Neo", "").await.body.contains("Last 10 Comments"));

    s.post(&reply, "", "subject=Guest&comment=x&op=ok").await;
    assert!(s.get(&page, "").await.body.contains("Guest"));
    sqlx::query("DELETE FROM comments WHERE subject = 'Guest'").execute(&s.app.db).await.unwrap();

    // Members judge a comment once, and never their own.
    s.app.change_settings(|c| c.moderate = 2).await.unwrap();
    for who in [&neo, &tri, &tri] { s.post(&format!("{page}/moderate"), who, "dkn1=6").await; }
    assert_eq!(s.number("SELECT score FROM comments WHERE id = 1").await, 2);

    // Closed comments.
    let closed = publish(&s, &owner, &STORY.replace("acomm=1", "acomm=0")).await;
    assert!(s.get(&format!("/news/{closed}"), "").await.body.contains("Comments are not available"));
    assert_eq!(s.post(&format!("/news/{closed}/reply"), &neo, "subject=x&comment=x&op=ok").await.status, StatusCode::FORBIDDEN);

    // Deleting takes the answers along, and needs the right to it.
    let delete = "/admin/moderation/comments/1/delete";
    assert_ne!(s.post(delete, &tri, "").await.location, page);
    let clerk = s.admin(&owner, "Clerk", "&right=FAQ").await;
    assert_eq!(s.post(delete, &clerk, "").await.status, StatusCode::FORBIDDEN);
    assert_eq!(s.number("SELECT COUNT(*) FROM comments").await, 3);
    assert_eq!(s.post(delete, &owner, "").await.location, page);
    assert_eq!(s.number("SELECT COUNT(*) FROM comments").await, 1);
}

#[tokio::test]
async fn karma_and_approval() {
    let s = Site::new().await;
    let owner = s.owner().await;
    let id = publish(&s, &owner, STORY).await;
    let neo = s.member(&owner, "Neo").await;
    let (page, reply) = (format!("/news/{id}"), format!("/news/{id}/reply"));
    let points = "SELECT points FROM users WHERE username = 'Neo'";
    sqlx::query("UPDATE users SET karma = 2 WHERE username = 'Neo'").execute(&s.app.db).await.unwrap();
    s.post("/admin/groups/points", &owner, "news_comment=5").await;
    let before = s.number(points).await;
    for n in 1..=2 { assert!(s.post(&reply, &neo, &format!("subject=Bad{n}&comment=Waiting&op=ok")).await.body.contains("Approval Pending")); }
    assert!(!s.get(&page, &owner).await.body.contains("Bad1"));
    assert_eq!(s.number(points).await, before);
    assert!(s.get("/admin/moderation/news", &owner).await.body.contains("Bad1"));
    let view = s.get("/admin/moderation/comments/1", &owner).await.body;
    assert!(view.contains("Waiting") && view.contains("First story"));
    assert_ne!(s.post("/admin/moderation/comments/1/approve", &neo, "").await.location, "/admin/moderation/news");
    assert_eq!(s.number("SELECT COUNT(*) FROM comments WHERE approved").await, 0);
    for _ in 0..2 { s.post("/admin/moderation/comments/1/approve", &owner, "").await; }
    let after = s.number(points).await;
    assert!(after == before + 5 && s.get(&page, "").await.body.contains("Bad1"));
    assert_eq!(s.post("/admin/moderation/comments/2/delete", &owner, "").await.location, "/admin/moderation/news");
    sqlx::query("UPDATE users SET karma = 3 WHERE username = 'Neo'").execute(&s.app.db).await.unwrap();
    assert_eq!(s.post(&reply, &neo, "subject=Devil&comment=x&op=ok").await.status, StatusCode::SEE_OTHER);
    assert_eq!(s.number("SELECT COUNT(*) FROM comments").await, 1, "dropped without a word");
}

#[tokio::test]
async fn every_block_shows() {
    let s = Site::new().await;
    let owner = s.owner().await;
    s.post("/admin/news/categories/add", &owner, "title=Tips").await;
    publish(&s, &owner, &format!("{STORY}&catid=1")).await;
    for n in 0..12 { publish(&s, &owner, &STORY.replace("First", &format!("Number{n}"))).await; }
    for (n, file) in ["big_story", "categories", "last_articles", "old_articles", "random_headlines"].iter().enumerate() {
        sqlx::query("INSERT INTO blocks (kind, file, title, position, weight, active, audience) VALUES ('file', ?, ?, 'left', ?, 1, 'all')")
            .bind(file).bind(format!("Block {file}")).bind(50 + n as i64).execute(&s.app.db).await.unwrap();
    }
    let body = s.get("/", "").await.body;
    for text in ["most read Story", "All Categories", "More in News Section", "Older Articles", "Block random_headlines"] { assert!(body.contains(text), "{text}"); }
}
