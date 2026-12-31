//! Downloads, web links, reviews, content, encyclopedia, FAQ and journals, with their administration.
mod common;
use axum::{body::Body, http::{Request, StatusCode}};
use common::{Page, Site};

async fn site() -> (Site, String) {
    let s = Site::new().await;
    let owner = s.owner().await;
    for module in ["Content", "Encyclopedia", "Reviews", "FAQ", "Journal", "Downloads", "Web_Links"] { s.post(&format!("/admin/modules/{module}/status"), &owner, "active=1").await; }
    (s, owner)
}
/// Both catalogs with the category 1 (downloads) and 2 (links).
async fn catalogs() -> (Site, String) {
    let (s, owner) = site().await;
    s.post("/admin/downloads/category", &owner, "title=Themes&cdescription=All+themes").await;
    s.post("/admin/web-links/category", &owner, "title=Sites&cdescription=All+sites").await;
    assert_eq!(s.number("SELECT COUNT(*) FROM catalog_categories").await, 2);
    (s, owner)
}
const ITEM: &str = "title=Blue&url=https://example.com/blue.zip&cat=1&description=A+theme&auth_name=Ann&email=ann@example.com&filesize=2,048&version=1.0&homepage=https://example.com";
fn main(p: &Page) -> &str { p.body.split("<main").nth(1).unwrap_or(&p.body) }
#[track_caller]
fn has(p: &Page, texts: &[&str]) { for t in texts { assert!(p.body.contains(t), "no {t:?} in {}", main(p)) } }
#[track_caller]
fn lacks(p: &Page, texts: &[&str]) { for t in texts { assert!(!p.body.contains(t), "{t:?} in {}", main(p)) } }

#[tokio::test]
async fn a_download_from_submission_to_list() {
    let (s, owner) = catalogs().await;
    let neo = s.member(&owner, "Neo").await;
    // Guests cannot send anything.
    s.post("/downloads/add", "", ITEM).await;
    assert_eq!(s.number("SELECT COUNT(*) FROM catalog_items").await, 0);
    has(&s.post("/downloads/add", &neo, "title=&url=https://x.example&cat=1&description=x").await, &["need to type a TITLE"]);
    has(&s.post("/downloads/add", &neo, "title=x&url=javascript:alert(1)&cat=1&description=x").await, &["need to type a URL"]);
    // A category of the other catalog does not count.
    s.post("/downloads/add", &neo, "title=x&url=https://x.example&cat=2&description=x").await;
    assert_eq!(s.number("SELECT COUNT(*) FROM catalog_items").await, 0);
    has(&s.post("/downloads/add", &neo, ITEM).await, &["We received your Download submission"]);
    has(&s.post("/downloads/add", &neo, ITEM).await, &["already listed"]);

    // It waits for an administrator.
    lacks(&s.get("/downloads/category/1", "").await, &["Blue"]);
    assert_eq!(s.get("/downloads/1", "").await.status, StatusCode::NOT_FOUND);
    assert_eq!(s.get("/downloads/1/visit", "").await.status, StatusCode::NOT_FOUND);
    has(&s.get("/admin/downloads", &owner).await, &["Blue"]);
    assert_eq!(s.post("/admin/downloads/1", &neo, ITEM).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(s.number("SELECT COUNT(*) FROM catalog_items WHERE approved").await, 0);
    s.post("/admin/downloads/1", &owner, ITEM).await;
    has(&s.get("/downloads/category/1", "").await, &["Blue", "A theme"]);
    has(&s.get("/downloads", "").await, &["Themes"]);
    has(&s.get("/downloads/search?query=blu", "").await, &["Blu</b>e", "/downloads/1/visit"]);
    lacks(&s.get("/downloads/search?query=%25", "").await, &["blue.zip", "/downloads/1/visit"]);
    // The same address below /web-links does not exist.
    assert_eq!(s.get("/web-links/1", "").await.status, StatusCode::NOT_FOUND);

    let visit = s.get("/downloads/1/visit", "").await;
    assert_eq!(visit.location, "https://example.com/blue.zip");
    assert_eq!(s.number("SELECT hits FROM catalog_items").await, 1);
}

#[tokio::test]
async fn votes_on_items() {
    let (s, owner) = catalogs().await;
    let (neo, trin) = (s.member(&owner, "Neo").await, s.member(&owner, "Trin").await);
    s.post("/downloads/add", &neo, ITEM).await;
    s.post("/admin/downloads/1", &owner, ITEM).await;
    has(&s.post("/downloads/1/rate", &neo, "rating=10").await, &["cannot vote on a link you submitted"]);
    has(&s.post("/downloads/1/rate", &trin, "rating=11").await, &["No rating selected"]);
    s.post("/downloads/1/rate", &trin, "rating=10&ratingcomments=Nice+%3Cscript%3Ealert(1)%3C/script%3E").await;
    has(&s.post("/downloads/1/rate", &trin, "rating=1").await, &["only once"]);
    s.post_from("5.5.5.5", "/downloads/1/rate", "rating=1&ratingcomments=ignored").await;
    s.post_from("5.5.5.5", "/downloads/1/rate", "rating=1").await;
    // 10 x 20 + 1 x 2, divided by 22
    assert_eq!(s.number("SELECT COUNT(*) FROM catalog_votes").await, 2);
    assert_eq!(s.number("SELECT CAST(rating * 100 AS INTEGER) FROM catalog_items").await, 918);
    // From another site: allowed for this address only, and never as a member.
    let outside = |path: &str| Request::post(path.to_owned()).header("cookie", trin.clone()).header("sec-fetch-site", "cross-site").header("content-type", "application/x-www-form-urlencoded").body(Body::from("rating=4")).unwrap();
    assert_eq!(s.send(outside("/downloads/1/rate")).await.status, StatusCode::FORBIDDEN);
    assert_eq!(s.send(outside("/downloads/1/rate/outside")).await.status, StatusCode::OK);
    assert_eq!(s.number("SELECT COUNT(*) FROM catalog_votes WHERE voter = 'outside' AND user_id IS NULL").await, 1);
    let page = s.get("/downloads/1/comments", "").await;
    has(&page, &["Nice", "Trin"]);
    lacks(&page, &["<script>alert", "ignored"]);
    // Deleting a vote counts again.
    s.post("/admin/downloads/1/votes/1/delete", &owner, "").await;
    assert_eq!(s.number("SELECT votes FROM catalog_items").await, 2);
    // An editorial.
    s.post("/admin/downloads/1/editorial", &owner, "editorialtitle=Our+view&editorialtext=Good+work").await;
    has(&s.get("/downloads/1/editorial", "").await, &["Our view", "Good work"]);
}

#[tokio::test]
async fn reports_changes_and_categories() {
    let (s, owner) = catalogs().await;
    let neo = s.member(&owner, "Neo").await;
    let link = "title=Site&url=https://example.com&cat=2&description=About&auth_name=Ann&email=ann@example.com";
    s.post("/admin/web-links/add", &owner, link).await;
    assert_eq!(s.number("SELECT COUNT(*) FROM catalog_items WHERE approved AND kind = 'links'").await, 1);
    assert_eq!(s.get("/web-links/random", "").await.location, "https://example.com");
    for _ in 0..2 { s.post("/web-links/1/broken", &neo, "").await; }
    s.post("/web-links/1/broken", "", "").await;
    assert_eq!(s.number("SELECT COUNT(*) FROM catalog_reports").await, 1);
    has(&s.get("/admin/web-links/broken", &owner).await, &["Site", "Neo"]);
    s.post("/admin/web-links/1/ignore", &owner, "").await;
    assert_eq!(s.number("SELECT COUNT(*) FROM catalog_reports").await, 0);

    s.post("/web-links/1/modify", &neo, "title=Better&url=https://example.com&cat=2&description=About").await;
    has(&s.get("/web-links/1", "").await, &["Site"]);
    has(&s.get("/admin/web-links/requests", &owner).await, &["Better"]);
    let id = s.number("SELECT id FROM catalog_changes").await;
    s.post(&format!("/admin/web-links/requests/{id}/accept"), &owner, "").await;
    has(&s.get("/web-links/1", "").await, &["Better"]);
    assert_eq!(s.number("SELECT COUNT(*) FROM catalog_changes").await, 0);

    // A category below another; deleting the upper one takes everything along.
    s.post("/admin/web-links/category", &owner, "title=Sub&parent=2&cdescription=").await;
    s.post("/admin/web-links/transfer", &owner, "from=2&to=3").await;
    has(&s.get("/web-links/category/3", "").await, &["Better"]);
    // Categories of the other catalog cannot be touched from here.
    s.post("/admin/web-links/category/1/delete", &owner, "").await;
    s.post("/admin/web-links/category/2/delete", &owner, "").await;
    assert_eq!((s.number("SELECT COUNT(*) FROM catalog_categories").await, s.number("SELECT COUNT(*) FROM catalog_items").await), (1, 0));
}

#[tokio::test]
async fn reviews() {
    let (s, owner) = site().await;
    let neo = s.member(&owner, "Neo").await;
    let review = "title=Movie&text=Good+%3Cb%3Efilm%3C/b%3E+%3Cscript%3Ealert(1)%3C/script%3E&reviewer=Ann&email=ann@example.com&score=9&url=&url_title=";
    has(&s.post("/reviews/write", "", "title=&text=&reviewer=&email=&score=0&url=https://example.com&url_title=").await, &["Invalid Title", "Invalid Review Text", "Invalid Score", "both your name and your email", "enter BOTH"]);
    has(&s.post("/reviews/write", "", review).await, &["Does this looks right?"]);
    assert_eq!(s.number("SELECT COUNT(*) FROM reviews").await, 0);
    has(&s.post("/reviews/write", "", &format!("{review}&op=ok")).await, &["The editors will look"]);
    assert_eq!(s.get("/reviews/1", "").await.status, StatusCode::NOT_FOUND);
    has(&s.get("/admin/reviews", &owner).await, &["Movie", "ann@example.com"]);
    s.post("/admin/reviews/1/add", &owner, &format!("{review}&date=2003-06-21")).await;
    let page = s.get("/reviews/1", "").await;
    has(&page, &["Movie", "<b>film</b>", "June 21st 2003", "bluehalf.gif"]);
    lacks(&page, &["<script>alert", "/admin/reviews/1"]);
    has(&s.get("/reviews/letter/m", "").await, &["Movie", "1 Total Review"]);
    has(&s.get("/reviews/letter/Q", "").await, &["There isn't any Review for letter"].map(|t| t.split('\'').next().unwrap()));
    // An administrator's own review needs no approval.
    has(&s.post("/reviews/write", &owner, &format!("{}&op=ok", review.replace("Movie", "Book"))).await, &["now available"]);
    has(&s.get("/reviews", "").await, &["Movie", "Book", "There are 2 Reviews"]);

    // Comments: guests only if the site allows it.
    assert_eq!(s.post("/reviews/1/comment", "", "comments=Hi&score=5").await.status, StatusCode::FORBIDDEN);
    s.post("/reviews/1/comment", &neo, "comments=Agreed&score=11").await;
    assert_eq!(s.number("SELECT COUNT(*) FROM review_comments").await, 0);
    s.post("/reviews/1/comment", &neo, "comments=Agreed&score=8").await;
    has(&s.get("/reviews/1", "").await, &["Agreed", "/your-account/user/Neo"]);
    // Bad karma: a moderator looks first.
    sqlx::query("UPDATE users SET karma = 2 WHERE username = 'Neo'").execute(&s.app.db).await.unwrap();
    has(&s.post("/reviews/1/comment", &neo, "comments=Later&score=8").await, &["Approval Pending"]);
    lacks(&s.get("/reviews/1", "").await, &["Later"]);
    has(&s.get("/admin/moderation/reviews", &owner).await, &["Later", "Movie"]);
    s.post("/admin/moderation/reviews/2/approve", &owner, "").await;
    has(&s.get("/reviews/1", "").await, &["Later"]);
    assert_eq!(s.post("/reviews/comments/2/delete", &neo, "").await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(s.number("SELECT COUNT(*) FROM review_comments").await, 2);
    s.post("/reviews/comments/2/delete", &owner, "").await;
    assert_eq!(s.number("SELECT COUNT(*) FROM review_comments").await, 1);

    // Changing, the cover, deleting.
    let change = review.replace("Movie", "Film") + "&hits=77&date=2003-06-21";
    has(&s.post("/admin/reviews/1", &owner, &change).await, &["immediately modified"]);
    has(&s.post("/admin/reviews/1", &owner, &format!("{change}&op=ok")).await, &["review modification"]);
    assert_eq!(s.number("SELECT hits FROM reviews WHERE id = 1 AND title = 'Film'").await, 77);
    let upload = |data: &'static [u8]| {
        let mut body = b"--XX\r\nContent-Disposition: form-data; name=\"image\"; filename=\"a.gif\"\r\n\r\n".to_vec();
        body.extend(data);
        body.extend(b"\r\n--XX--\r\n");
        Request::post("/admin/reviews/1/cover").header("cookie", owner.clone()).header("content-type", "multipart/form-data; boundary=XX").header("sec-fetch-site", "same-origin").body(Body::from(body)).unwrap()
    };
    s.send(upload(b"<svg onload=alert(1)>")).await;
    assert_eq!(s.get("/reviews/1/cover", "").await.status, StatusCode::NOT_FOUND);
    s.send(upload(b"GIF89a\x01\x00\x01\x00\x00\x00\x00;")).await;
    assert_eq!(s.get("/reviews/1/cover", "").await.status, StatusCode::OK);
    has(&s.get("/reviews/1", "").await, &["/reviews/1/cover?"]);
    s.post("/admin/reviews/1/delete", &owner, "").await;
    assert_eq!((s.number("SELECT COUNT(*) FROM review_comments").await, s.number("SELECT COUNT(*) FROM review_covers").await), (0, 0));
}

#[tokio::test]
async fn content_and_faq() {
    let (s, owner) = site().await;
    s.post("/admin/content/category", &owner, "cat_title=Guides&description=Help").await;
    lacks(&s.get("/content", "").await, &["Guides"]);
    let page = "title=Install&subtitle=Steps&cid=1&page_header=Top&text=One%3C!--pagebreak--%3ETwo%3Cscript%3Ex%3C/script%3E&page_footer=Bottom&signature=Boss";
    s.post("/admin/content", &owner, &format!("{page}&active=0")).await;
    assert_eq!(s.get("/content/1", "").await.status, StatusCode::NOT_FOUND);
    has(&s.get("/content/1", &owner).await, &["Install"]);
    s.post("/admin/content/1/toggle", &owner, "").await;
    has(&s.get("/content", "").await, &["Guides"]);
    let list = s.get("/content/category/1", "").await;
    has(&list, &["Install", "(Steps)"]);
    lacks(&list, &["/admin/content"]);
    let (one, two) = (s.get("/content/1", "").await, s.get("/content/1?page=2", "").await);
    has(&one, &["Top", "One", "1/2"]);
    lacks(&one, &["Two", "Bottom"]);
    has(&two, &["Two", "Bottom", "2 reads"]);
    lacks(&two, &["<script>x"]);
    // Pages outlive their category.
    s.post("/admin/content/category/1/delete", &owner, "").await;
    has(&s.get("/content", "").await, &["Install"]);
    s.post("/admin/content/1/delete", &owner, "").await;
    assert_eq!(s.get("/content/1", &owner).await.status, StatusCode::NOT_FOUND);

    s.post("/admin/faq", &owner, "categories=General").await;
    s.post("/admin/faq/1", &owner, "question=What%3F&answer=This+%3Cb%3Ething%3C/b%3E").await;
    has(&s.get("/faq", "").await, &["General"]);
    has(&s.get("/faq/1", "").await, &["What?", "<b>thing</b>"]);
    s.post("/admin/faq/questions/1", &owner, "question=Why%3F&answer=So").await;
    has(&s.get("/faq/1", "").await, &["Why?"]);
    s.post("/admin/faq/1/delete", &owner, "").await;
    assert_eq!(s.number("SELECT COUNT(*) FROM faq_questions").await, 0);

    // An administrator of one module has no say in the others.
    let ann = s.admin(&owner, "Ann", "&auth_modules=FAQ").await;
    s.post("/admin/content", &ann, page).await;
    s.post("/admin/encyclopedia", &ann, "title=x&active=1").await;
    s.post("/admin/downloads/category", &ann, "title=x").await;
    s.post("/admin/reviews", &ann, "title=Mine&description=x").await;
    assert_eq!(s.number("SELECT (SELECT COUNT(*) FROM pages) + (SELECT COUNT(*) FROM encyclopedias) + (SELECT COUNT(*) FROM catalog_categories)").await, 0);
    lacks(&s.get("/reviews", "").await, &["Mine"]);
}

#[tokio::test]
async fn encyclopedia() {
    let (s, owner) = site().await;
    for e in ["title=Net&description=Words&active=1", "title=Secret&description=x&active=0"] { s.post("/admin/encyclopedia", &owner, e).await; }
    for t in ["eid=1&title=Browser&text=Shows+pages", "eid=1&title=404&text=Not+found+in+browser", "eid=2&title=Hidden&text=browser"] { s.post("/admin/encyclopedia/terms", &owner, t).await; }
    lacks(&s.get("/encyclopedia", "").await, &["Secret"]);
    has(&s.get("/encyclopedia/1", "").await, &["/encyclopedia/1/letter/B\"", "/encyclopedia/1/letter/4\""]);
    lacks(&s.get("/encyclopedia/1", "").await, &["/letter/A\""]);
    has(&s.get("/encyclopedia/1/letter/b", "").await, &["Browser"]);
    has(&s.get("/encyclopedia/2", "").await, &["active right now"]);
    let hidden = s.get("/encyclopedia/term/3", "").await;
    has(&hidden, &["this page is not active"]);
    lacks(&hidden, &["Hidden"]);
    has(&s.get("/encyclopedia/term/3", &owner).await, &["Hidden"]);
    let found = s.get("/encyclopedia/search?query=browser", "").await;
    has(&found, &["Browser", "404"]);
    lacks(&found, &["Hidden"]);
    has(&s.get("/encyclopedia/term/2?query=browser", "").await, &["browser</"]);
    has(&s.get("/encyclopedia/search", "").await, &["complete. Please try again"]);
    s.post("/admin/encyclopedia/move", &owner, "eid=2&new_eid=1").await;
    has(&s.get("/encyclopedia/term/3", "").await, &["Hidden"]);
    s.post("/admin/encyclopedia/1/delete", &owner, "").await;
    assert_eq!(s.number("SELECT COUNT(*) FROM encyclopedia_terms").await, 0);
}

#[tokio::test]
async fn journals() {
    let (s, owner) = site().await;
    let (neo, trin) = (s.member(&owner, "Neo").await, s.member(&owner, "Trin").await);
    assert_eq!(s.post("/journal/add", "", "title=x&bodytext=y").await.status, StatusCode::FORBIDDEN);
    s.post("/journal/add", &neo, "title=Open&bodytext=Text+%3Cscript%3Ealert(1)%3C/script%3E&mood=../../x&status=yes").await;
    s.post("/journal/add", &neo, "title=Diary&bodytext=Nobody+knows&mood=Happy&status=no").await;
    assert_eq!(s.number("SELECT COUNT(*) FROM journal_entries WHERE mood = ''").await, 1);
    let page = s.get("/journal/1", "").await;
    has(&page, &["Open", "Text"]);
    lacks(&page, &["<script>alert"]);
    // A private entry: only for its author, and no search gives it away.
    for who in ["", &trin, &owner] {
        let p = s.get("/journal/2", who).await;
        assert_eq!(p.status, StatusCode::FORBIDDEN);
        lacks(&p, &["Diary", "Nobody"]);
        lacks(&s.get("/journal/user/Neo", who).await, &["Diary"]);
        lacks(&s.get("/journal/search?forwhat=nobody&bywhat=bodytext", who).await, &["Diary"]);
        assert_eq!(s.get("/journal/2/friend", who).await.status, StatusCode::FORBIDDEN);
    }
    has(&s.get("/journal/2", &neo).await, &["Diary", "Happy.gif"]);
    has(&s.get("/journal/mine?all=1", &neo).await, &["Diary", "1 Public Entries - 1 Private Entries - 2 Total Entries"]);
    has(&s.get("/journal", "").await, &["Neo"]);
    has(&s.get("/your-account/user/Neo", "").await, &["Read My Journal"]);
    lacks(&s.get("/your-account/user/Trin", "").await, &["Read My Journal"]);

    // Comments: the author of the entry may delete them, others may not.
    s.post("/journal/1/comment", &trin, "comment=Welcome").await;
    assert_eq!(s.post("/journal/2/comment", &trin, "comment=Peek").await.status, StatusCode::FORBIDDEN);
    has(&s.get("/journal/search?forwhat=welc&bywhat=comment", "").await, &["Open"]);
    s.post("/journal/comments/1/delete", &trin, "").await;
    assert_eq!(s.number("SELECT COUNT(*) FROM journal_comments").await, 1);
    s.post("/journal/comments/1/delete", &neo, "").await;
    assert_eq!(s.number("SELECT COUNT(*) FROM journal_comments").await, 0);

    // Changes are up to the author.
    s.post("/journal/1/edit", &trin, "title=Mine&bodytext=x&status=yes").await;
    s.post("/journal/1/delete", &trin, "").await;
    has(&s.get("/journal/1", "").await, &["Open"]);
    s.post("/journal/1/edit", &neo, "title=Changed&bodytext=x&status=yes").await;
    has(&s.get("/journal/1", "").await, &["Changed"]);

    has(&s.post("/journal/1/friend", "", "yname=Ann&ymail=ann@example.com&fname=Bob&fmail=bob@example.com").await, &["message has been sent"]);
    let mail = s.mail("Changed").await;
    assert!(mail.contains("/journal/1") && mail.contains("bob@example.com"));
    s.post("/journal/1/delete", &neo, "").await;
    assert_eq!(s.get("/journal/1", &neo).await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn home_and_blocks() {
    let (s, owner) = catalogs().await;
    s.post("/admin/web-links/add", &owner, "title=Site&url=https://example.com&cat=2&description=About&auth_name=&email=").await;
    s.post("/admin/content", &owner, "title=Install&text=x&active=1").await;
    s.post("/admin/encyclopedia", &owner, "title=Net&active=1").await;
    for (file, text) in [("top10_links", "Site"), ("content", "Install"), ("encyclopedia", "Net")] {
        s.post("/admin/blocks", &owner, &format!("title=B-{file}&blockfile={file}&bposition=r&active=1&view=all")).await;
        has(&s.get("/", "").await, &[&format!("B-{file}"), text]);
    }
    for (module, text) in [("Downloads", "Themes"), ("Web_Links", "Sites"), ("Reviews", "Welcome to Reviews Section"), ("Content", "Pages List"), ("Encyclopedia", "available Encyclopedias"), ("FAQ", "Frequently Asked"), ("Journal", "Journal Directory")] {
        s.post(&format!("/admin/modules/{module}/home"), &owner, "").await;
        has(&s.get("/", "").await, &[text]);
    }
}
