//! Search, Top 10, members list, statistics, feedback, recommendations, AvantGo and advertising.
mod common;
use axum::{body::Body, http::{Request, StatusCode}};
use common::{PASSWORD, Page, Site};

const MODULES: [&str; 14] = [
    "Advertising", "AvantGo", "Content", "Downloads", "Encyclopedia", "Feedback", "Members_List", "Recommend_Us", "Reviews", "Search", "Statistics", "Surveys", "Top", "Web_Links",
];
async fn site() -> (Site, String) {
    let s = Site::new().await;
    let owner = s.owner().await;
    for module in MODULES { s.post(&format!("/admin/modules/{module}/status"), &owner, "active=1").await; }
    (s, owner)
}
fn main(p: &Page) -> &str { p.body.split("<main").nth(1).unwrap_or(&p.body) }
#[track_caller]
fn has(p: &Page, texts: &[&str]) { for t in texts { assert!(main(p).contains(t), "no {t:?} in {}", main(p)) } }
#[track_caller]
fn lacks(p: &Page, texts: &[&str]) { for t in texts { assert!(!main(p).contains(t), "{t:?} in {}", main(p)) } }
async fn sql(s: &Site, q: &'static str) { sqlx::raw_sql(q).execute(&s.app.db).await.unwrap(); }

/// Three stories: two of topic 1 and one that is not live, with comments.
async fn stories() -> (Site, String) {
    let (s, owner) = site().await;
    s.member(&owner, "Neo").await;
    sql(&s, "INSERT INTO topics (id, name, title, image) VALUES (11, 'one', 'First Topic', ''), (12, 'two', 'Second Topic', '');
        INSERT INTO categories (id, title) VALUES (7, 'Tips');
        INSERT INTO stories (id, topic_id, category_id, admin_id, admin, author_id, author, title, intro, body, live, published_at, reads) VALUES
          (101, 11, 7, 1, 'Boss', 2, 'Neo', 'Green <apples>', 'They are 100% round', '', 1, unixepoch() - 86400 * 20, 9),
          (102, 12, NULL, 1, 'Boss', 1, 'Boss', 'Pears', 'Like apples', 'More', 1, unixepoch(), 3),
          (103, 11, NULL, 1, 'Boss', 1, 'Boss', 'Secret apples', 'Later', '', 0, unixepoch() + 9999, 0);
        INSERT INTO story_votes (story_id, ip, score, created_at) VALUES (101, 'a', 5, 1), (101, 'b', 4, 1);
        INSERT INTO comments (id, story_id, user_id, name, ip, subject, body, approved, created_at) VALUES
          (201, 101, 2, 'Neo', '', 'Good', 'I like apples', 1, unixepoch()), (202, 101, NULL, '', '', 'Waiting', 'bad apples', 0, unixepoch()),
          (203, 103, NULL, '', '', 'Hidden', 'secret apples', 1, unixepoch());").await;
    (s, owner)
}

/// The module of the home page is always open, so another one takes its place first.
async fn close_news(s: &Site, owner: &str) {
    s.post("/admin/modules/Feedback/home", owner, "").await;
    s.post("/admin/modules/News/status", owner, "active=0").await;
    assert_eq!(s.get("/news", "").await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn searching_stories_and_comments() {
    let (s, owner) = stories().await;
    has(&s.get("/search", "").await, &["Search in All Topics", "First Topic", "Tips"]);
    lacks(&s.get("/search", "").await, &["Search Results"]);
    let p = s.get("/search?query=APPLES", "").await;
    has(&p, &["Search Results", "Green &#60;apples&#62;", "Match on Title", "Pears", "Match on Article", "1 Comment)", "/downloads/search?query=APPLES"]);
    lacks(&p, &["Secret", "Edit</a>", "<apples>", "next matches"]);
    has(&s.get("/search?query=apples", &owner).await, &["/admin/news/101/delete"]);
    // Characters with a meaning in SQL have none here.
    has(&s.get("/search?query=100%25", "").await, &["Green"]);
    has(&s.get("/search?query=%25%25%25", "").await, &["No matches found"]);
    has(&s.get("/search?query=ap", "").await, &["at least 3 characters"]);
    // Filters.
    let p = s.get("/search?query=apples&topic=12", "").await;
    has(&p, &["Search in Second Topic", "Pears"]);
    lacks(&p, &["Green"]);
    lacks(&s.get("/search?query=apples&category=7", "").await, &["Pears"]);
    lacks(&s.get("/search?query=apples&days=7", "").await, &["Green"]);
    has(&s.get("/search?query=&author=Boss", "").await, &["Green", "Pears"]);
    has(&s.get("/search?query=apples&author=Nobody&topic=x&days=-4&page=0&type=zzz", "").await, &["Green", "Pears"]);
    // Comments that wait or belong to a hidden story are not found.
    let p = s.get("/search?query=apples&type=comments", "").await;
    has(&p, &["/news/101/comments/201", "Attached to Article:", "0 Replies"]);
    lacks(&p, &["Waiting", "Hidden"]);
    has(&s.get("/search?query=apples&sid=101", "").await, &["Search All Comments in Story: Green"]);
    has(&s.get("/search?query=apples&sid=103", "").await, &["Search in All Topics"]);
    // Whoever may not read the news finds nothing of it.
    close_news(&s, &owner).await;
    for path in ["/search?query=apples", "/search?query=apples&type=comments", "/search?query=apples&sid=101", "/top"] { lacks(&s.get(path, "").await, &["Green", "Pears", "Good"]) }
}

#[tokio::test]
async fn searching_members_and_pages_of_results() {
    let (s, owner) = site().await;
    for i in 0..12 { s.member(&owner, &format!("agent{i:02}")).await; }
    let p = s.get("/search?query=agent&type=users", "").await;
    has(&p, &["agent00", "agent09", "No name entered", "next matches", "type=users"]);
    lacks(&p, &["agent10", "previous matches", "/admin/", "@example.com"]);
    let p = s.get("/search?query=agent&type=users&page=2", &owner).await;
    has(&p, &["agent10", "agent11", "previous matches", "/admin/your-account/"]);
    lacks(&p, &["agent09", "next matches"]);
    // An address is no way to find a member.
    has(&s.get("/search?query=example.com&type=users", "").await, &["No matches found"]);
    lacks(&s.get("/search?query=agent&type=reviews", "").await, &["value=\"reviews\""]);
    sql(&s, "INSERT INTO reviews (title, body, reviewer, email, score, approved, created_at) VALUES ('Film', 'a<!--pagebreak-->b', 'Ann', '', 9, 1, 1), ('Film two', 'x', 'Ann', '', 9, 0, 1)").await;
    let p = s.get("/search?query=film&type=reviews", "").await;
    has(&p, &["/reviews/1", "2 Pages", "9/10"]);
    lacks(&p, &["Film two"]);
}

#[tokio::test]
async fn top_ten() {
    let (s, owner) = stories().await;
    let p = s.get("/top", "").await;
    has(&p, &["10 most read stories", "(9 reads)", "10 most voted stories", "(2 votes)", "(4.5 points)", "(1 comments)", "/news/category/7", "(9 Hits)", "(1 news sent)", "(2 news published)"]);
    lacks(&p, &["Secret", "most voted polls", "most downloaded files", "<apples>"]);
    s.post("/admin/downloads/category", &owner, "title=Themes&cdescription=").await;
    s.post("/admin/downloads/add", &owner, "title=Blue&url=https://example.com/b.zip&cat=1&description=x&hits=4").await;
    has(&s.get("/top", "").await, &["(Category: Themes) - (4 downloads)"]);
    s.post("/admin/modules/Downloads/status", &owner, "active=0").await;
    lacks(&s.get("/top", "").await, &["Blue"]);
}

#[tokio::test]
async fn members_list() {
    let (s, owner) = site().await;
    assert_eq!(s.get("/members", "").await.status, StatusCode::FORBIDDEN);
    s.member(&owner, "Zoe").await;
    let adam = s.member(&owner, "Adam").await;
    sql(&s, "UPDATE users SET show_email = 0, location = 'Oslo' WHERE username = 'Zoe'; UPDATE users SET show_email = 1, url = 'https://adam.example' WHERE username = 'Adam';").await;
    let place = |p: &Page, name: &str| main(p).find(&format!("/your-account/user/{name}\"")).unwrap_or_else(|| panic!("no {name}"));
    let p = s.get("/members", &adam).await;
    has(&p, &["Members List", "Oslo", "https://adam.example", "Page <b>1</b> of <b>1</b>"]);
    assert!(place(&p, "Zoe") < place(&p, "Adam"));
    lacks(&p, &["zoe@example.com", "Zoe@example.com", "/forums/email/Zoe"]);
    let p = s.get("/members?mode=username&order=DESC", &adam).await;
    assert!(place(&p, "Zoe") < place(&p, "Boss") && place(&p, "Boss") < place(&p, "Adam"));
    // A hidden address does not show in the order either.
    let p = s.get("/members?mode=email&order=ASC", &adam).await;
    assert!(place(&p, "Zoe") < place(&p, "Adam"));
    assert_eq!(main(&s.get("/members", &owner).await).matches("icon_email.gif").count(), 3);
    for path in ["/members?mode=topten", "/members?mode=x'&order=y&page=99", "/members?page=-1"] { has(&s.get(path, &adam).await, &["Zoe"]) }
}

#[tokio::test]
async fn statistics_count_and_show() {
    let (s, owner) = site().await;
    let before = s.number("SELECT COALESCE(SUM(hits), 0) FROM hits").await;
    let get = async |path: &str, agent: &str| s.send(Request::get(path).header("user-agent", agent).body(Body::empty()).unwrap()).await;
    get("/", "Mozilla/5.0 (Windows NT 10.0) Firefox/140.0").await;
    get("/no/such/page", "Mozilla/5.0 (Windows NT 10.0) Firefox/140.0").await;
    get("/static/theme.css", "Mozilla/5.0 (Windows NT 10.0) Firefox/140.0").await;
    assert_eq!(s.number("SELECT SUM(hits) FROM hits").await, before + 2);
    assert_eq!(s.number("SELECT hits FROM visitors WHERE name = 'FireFox'").await, 2);
    assert_eq!(s.number("SELECT hits FROM visitors WHERE name = 'Windows'").await, 2);

    sql(&s, "DELETE FROM hits; INSERT INTO hits VALUES (unixepoch('2003-03-05 13:00') / 3600, 30), (unixepoch('2003-03-06 01:00') / 3600, 10), (unixepoch('2003-12-31 23:00') / 3600, 60);").await;
    has(&s.get("/statistics", "").await, &["We received <b>100</b> page views", "Internet Explorer", "Registered Users:", "Links in Web Links:"]);
    let p = s.get("/statistics/detailed", "").await;
    has(&p, &["Busiest Month:", "December 2003 (60 Hits)", "31 December 2003 (60 Hits)", "23:00 - 23:59 on December 31, 2003", "/statistics/2003\"", "Yearly Stats", "Hourly Stats for"]);
    let p = s.get("/statistics/2003", "").await;
    has(&p, &["/statistics/2003/3\"", "/statistics/2003/12\"", "(40)", "width:80px", "(0)"]);
    lacks(&p, &["January"]);
    let p = s.get("/statistics/2003/3", "").await;
    has(&p, &["/statistics/2003/3/5\"", "75% (30)", "25% (10)", "/statistics/2003/3/31\""]);
    lacks(&p, &["/statistics/2003/3/4\"", "/statistics/2003/3/32"]);
    has(&s.get("/statistics/2003/3/5", "").await, &["13:00 - 13:59", "100% (30)"]);
    for path in ["2002", "2003/2", "2003/13", "2003/3/4", "2003/2/30", "9999", "2147483647", "-2147483648", "2147483647/12", "2003/4294967295"] {
        assert_eq!(s.get(&format!("/statistics/{path}"), "").await.status, StatusCode::NOT_FOUND, "{path}");
    }
    has(&s.get("/advertising/stats", "").await, &["Current registered users: <b>1</b>"]);
    let block = s.post("/admin/blocks", &owner, "title=Hits&blockfile=total_hits&bposition=l&active=1").await;
    assert_eq!(block.status, StatusCode::SEE_OTHER, "{}", block.body);
    assert!(s.get("/", "").await.body.contains("<a href=\"/statistics\">"));
}

#[tokio::test]
async fn feedback_and_recommendations() {
    let (s, owner) = site().await;
    let neo = s.member(&owner, "Neo").await;
    has(&s.get("/feedback", &neo).await, &["value=\"Neo\"", "value=\"Neo@example.com\""]);
    let p = s.post("/feedback", "", "sender_name=&sender_email=&message=").await;
    has(&p, &["enter your name!", "enter your e-mail address!", "enter a message!"]);
    has(&s.post("/feedback", "", "sender_name=Ann%0ABcc:x&sender_email=ann@example.com&message=Hello+there").await, &["Mail has been sent!"]);
    let m = s.mail("Hello there").await;
    assert!(m.contains("Sender Name: Ann Bcc:x") && !m.contains("\nBcc"), "{m}");

    has(&s.get("/recommend-us", &neo).await, &["name=\"yname\"", "name=\"fmail\"", "value=\"Neo\""]);
    has(&s.post("/recommend-us", "", "yname=a&ymail=a@example.com&fname=&fmail=").await, &["Error sending the recommendation", "/recommend-us"]);
    has(&s.post("/recommend-us", "", "yname=a&ymail=a@example.com&fname=b&fmail=nothing").await, &["Invalid Email"]);
    has(&s.post("/recommend-us", &neo, "yname=Neo&ymail=neo@example.com&fname=Trin&fmail=trin@example.com").await, &["has been sent to Trin..."]);
    let m = s.mail("To: trin@example.com").await;
    assert!(m.contains("Hello Trin:") && m.contains("Interesting Site:"), "{m}");
    // Nobody sends mails without end.
    for _ in 0..30 { s.post_from("9.9.9.9", "/feedback", "sender_name=a&sender_email=a@example.com&message=again").await; }
    has(&s.post_from("9.9.9.9", "/feedback", "sender_name=a&sender_email=a@example.com&message=again").await, &["Too many attempts"]);
}

#[tokio::test]
async fn avantgo() {
    let (s, owner) = stories().await;
    let p = s.get("/avantgo", "").await;
    assert!(p.body.contains("/avantgo/101") && p.body.contains("Pears") && !p.body.contains("Secret") && !p.body.contains("<main"), "{}", p.body);
    let p = s.get("/avantgo/101", "").await;
    assert!(p.body.contains("Green &#60;apples&#62;") && p.body.contains("/news/101"), "{}", p.body);
    for id in [103, 999] { assert_eq!(s.get(&format!("/avantgo/{id}"), "").await.location, "/avantgo") }
    close_news(&s, &owner).await;
    assert!(!s.get("/avantgo/101", "").await.body.contains("100% round"));
    assert!(!s.get("/avantgo", "").await.body.contains("Pears"));
}

// ---- advertising

const CLIENT: &str = "name=Acme&contact=Wile&email=wile@example.com&login=acme&passwd=road+runner+1&extrainfo=";
const BANNER: &str = "cid=1&adname=Anvils&imptotal=3&ad_class=image&imageurl=/static/images/logo.gif&ad_width=100&ad_height=50&clickurl=https://acme.example/a?b=1%262&alttext=Buy+%22now%22&position=0&active=1";
/// A site with a client and an image banner above every page, for three impressions.
async fn ads() -> (Site, String) {
    let (s, owner) = site().await;
    assert_eq!(s.post("/admin/advertising/clients/add", &owner, CLIENT).await.location, "/admin/advertising");
    assert_eq!(s.post("/admin/advertising/add", &owner, BANNER).await.location, "/admin/advertising");
    (s, owner)
}
async fn client(s: &Site) -> String {
    let p = s.post("/advertising/client", "", "login=ACME&pass=road+runner+1").await;
    assert_eq!(p.location, "/advertising/client", "{}", p.body);
    p.cookie.unwrap()
}

#[tokio::test]
async fn banners_are_shown_counted_and_finished() {
    let (s, owner) = ads().await;
    // Administrators see it without using it up.
    assert!(s.get("/", &owner).await.body.contains("href=\"/ads/1\""));
    assert_eq!(s.number("SELECT made FROM banners").await, 0);
    let p = s.get("/", "").await;
    assert!(p.body.contains("alt=\"Buy &#34;now&#34;\"") && p.body.contains("width=\"100\""), "{}", p.body);
    let neo = s.member(&owner, "Neo").await;
    let click = s.get("/ads/1", &neo).await;
    assert_eq!(click.location, "https://acme.example/a?b=1&2");
    assert_eq!(s.number("SELECT clicks FROM banners").await, 1);
    let made = s.number("SELECT made FROM banners").await;
    for _ in made..3 { assert!(s.get("/", "").await.body.contains("/ads/1")) }
    assert!(!s.get("/", "").await.body.contains("/ads/1"));
    assert_eq!((s.number("SELECT made FROM banners").await, s.number("SELECT active FROM banners").await), (3, 0));
    let m = s.mail("Banners Ads Finished").await;
    assert!(m.contains("To: wile@example.com") && m.contains("Total Impression Made: 3"), "{m}");
    // Used up: it cannot simply be switched on again, but more can be bought.
    has(&s.post("/admin/advertising/1/toggle", &owner, "").await, &["no impressions left"]);
    s.post("/admin/advertising/1", &owner, &format!("{BANNER}&impadded=2")).await;
    assert_eq!((s.number("SELECT purchased FROM banners").await, s.number("SELECT active FROM banners").await), (5, 1));
    s.post("/admin/advertising/1", &owner, &format!("{BANNER}&impadded=X")).await;
    assert_eq!(s.number("SELECT purchased FROM banners").await, 0);
    s.post("/admin/advertising/1", &owner, &format!("{BANNER}&impadded=10")).await;
    assert_eq!(s.number("SELECT purchased - made FROM banners").await, 10);
    assert_eq!(s.get("/ads/99", "").await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn banners_in_blocks_and_subscribers() {
    let (s, owner) = ads().await;
    s.post("/admin/advertising/positions", &owner, "ad_position_name=Middle").await;
    let code = "cid=1&adname=Code&imptotal=&ad_class=code&ad_code=%3Cb+id%3D%22own%22%3EOwn+code%3C/b%3E&active=1&position=";
    s.post("/admin/advertising/add", &owner, &format!("{code}2")).await;
    let block = s.post("/admin/blocks", &owner, "title=Mine&content=before+ads(2);+after+ads(9);&bposition=l&active=1").await;
    assert_eq!(block.status, StatusCode::SEE_OTHER, "{}", block.body);
    let p = s.get("/", "").await;
    assert!(p.body.contains("<b id=\"own\">Own code</b>") && !p.body.contains("ads(2)") && !p.body.contains("ads(9)"), "{}", p.body);
    // A banner of code has no address to go to.
    assert_eq!(s.get("/ads/2", "").await.status, StatusCode::NOT_FOUND);
    // Subscribers have paid for a site without banners.
    let neo = s.member(&owner, "Neo").await;
    sql(&s, "INSERT INTO subscriptions (user_id, expires_at) SELECT id, unixepoch() + 9999 FROM users WHERE username = 'Neo'").await;
    let p = s.get("/", &neo).await;
    assert!(!p.body.contains("Own code") && !p.body.contains("/ads/1"), "{}", p.body);
}

#[tokio::test]
async fn clients_see_only_their_own() {
    let (s, owner) = ads().await;
    s.post("/admin/advertising/clients/add", &owner, "name=Other&contact=Bugs&email=&login=other&passwd=carrots+for+me&extrainfo=").await;
    s.post("/admin/advertising/add", &owner, &BANNER.replace("cid=1", "cid=2").replace("Anvils", "Carrots")).await;
    let wrong = s.post("/advertising/client", "", "login=acme&pass=nothing").await;
    assert_eq!((wrong.status, wrong.cookie.is_none()), (StatusCode::UNAUTHORIZED, true));
    assert_eq!(s.get("/advertising/banner/1", "").await.location, "/advertising/client");
    let acme = client(&s).await;
    let p = s.get("/advertising/client", &acme).await;
    has(&p, &["Current Active Banners for Acme", "Anvils"]);
    lacks(&p, &["Carrots"]);
    has(&s.get("/advertising/banner/1", &acme).await, &["Your Banner: Anvils"]);
    let p = s.get("/advertising/banner/2", &acme).await;
    has(&p, &["assigned to your account"]);
    lacks(&p, &["Carrots"]);
    assert_eq!(s.post("/advertising/banner/2/report", &acme, "").await.status, StatusCode::NOT_FOUND);
    has(&s.post("/advertising/banner/1/report", &acme, "").await, &["wile@example.com"]);
    let m = s.mail("Your Banner Statistics at").await;
    assert!(m.contains("Impressions Purchased: 3") && m.contains("Report Generated on"), "{m}");
    // A client is nobody on the rest of the site.
    assert_ne!(s.get("/admin", &acme).await.status, StatusCode::OK);
    assert_eq!(s.number("SELECT COUNT(*) FROM ad_clients WHERE password_hash LIKE '%road%'").await, 0);
    // A new password ends the session; so does leaving.
    let edit = "name=Acme&contact=Wile&email=wile@example.com&login=acme&extrainfo=&passwd=";
    s.post("/admin/advertising/clients/1", &owner, edit).await;
    has(&s.get("/advertising/client", &acme).await, &["Anvils"]);
    s.post("/admin/advertising/clients/1", &owner, &format!("{edit}road+runner+1")).await;
    lacks(&s.get("/advertising/client", &acme).await, &["Anvils"]);
    let acme = client(&s).await;
    s.get("/advertising/logout", &acme).await;
    assert_eq!(s.number("SELECT COUNT(*) FROM ad_sessions").await, 0);
    let acme = client(&s).await;
    sql(&s, "UPDATE ad_sessions SET expires_at = unixepoch() - 1").await;
    lacks(&s.get("/advertising/client", &acme).await, &["Anvils"]);
    for _ in 0..30 { s.post_from("8.8.8.8", "/advertising/client", "login=acme&pass=guess").await; }
    assert_eq!(s.post_from("8.8.8.8", "/advertising/client", "login=acme&pass=road+runner+1").await.status, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn administration_of_banners() {
    let (s, owner) = ads().await;
    // Banners can hold any HTML: only Super Users.
    let all: String = MODULES.iter().map(|m| format!("&mod_{m}=1&auth_modules={m}")).collect();
    let helper = s.admin(&owner, "Helper", &all).await;
    for path in ["", "/add", "/1", "/clients/1", "/positions", "/terms", "/plans"] { assert_ne!(s.get(&format!("/admin/advertising{path}"), &helper).await.status, StatusCode::OK, "{path}") }
    assert_ne!(s.post("/admin/advertising/add", &helper, BANNER).await.status, StatusCode::SEE_OTHER);
    assert_eq!(s.number("SELECT COUNT(*) FROM banners").await, 1);
    assert!(!s.get("/admin", &helper).await.body.contains("/admin/advertising") && s.get("/admin", &owner).await.body.contains("/admin/advertising"));

    has(&s.get("/admin/advertising", &owner).await, &["Anvils", "Acme", "wile@example.com", "Page Top"]);
    for bad in [
        BANNER.replace("cid=1", "cid=9"), BANNER.replace("position=0", "position=5"), BANNER.replace("Anvils", ""), BANNER.replace("/static/images/logo.gif", "javascript:alert(1)"),
        BANNER.replace("https://acme.example/a", "javascript:alert(1)"), BANNER.replace("https://acme.example/a", "//evil.example"), BANNER.replace("ad_width=100", "ad_width="), BANNER.replace("imptotal=3", "imptotal=-3"),
    ] { has(&s.post("/admin/advertising/add", &owner, &bad).await, &["Banner Information is Incomplete!"]) }
    has(&s.post("/admin/advertising/clients/add", &owner, CLIENT).await, &["already in use"]);

    // Positions.
    has(&s.post("/admin/advertising/positions", &owner, "ad_position_name=").await, &["can&#39;t be empty"]);
    has(&s.get("/admin/advertising/positions/0/delete", &owner).await, &["Move Ads To:", "Delete All Banners (1)"]);
    s.post("/admin/advertising/positions/0/delete", &owner, "new_pos=7&active=same").await;
    assert_eq!(s.number("SELECT COUNT(*) FROM ad_positions").await, 2);
    s.post("/admin/advertising/positions/0/delete", &owner, "new_pos=1&active=0").await;
    assert_eq!((s.number("SELECT position FROM banners").await, s.number("SELECT active FROM banners").await), (1, 0));
    has(&s.post("/admin/advertising/positions/1/delete", &owner, "active=delete").await, &["delete ALL positions"]);
    assert_eq!(s.number("SELECT COUNT(*) FROM banners").await, 1);

    // Plans and terms.
    let plan = "name=Gold&description=%3Cb%3EBest%3C/b%3E&delivery=1000&type=0&price=10&buy_links=%3Ca+href%3D%22/x%22%3EBuy%3C/a%3E&status=1";
    has(&s.post("/admin/advertising/plans", &owner, "name=Gold").await, &["One or more fields are empty"]);
    has(&s.get("/advertising/plans", "").await, &["have any advertising plans"]);
    s.post("/admin/advertising/plans", &owner, plan).await;
    has(&s.get("/advertising/plans", "").await, &["Gold", "<b>Best</b>", "Impressions", "<a href=\"/x\">Buy</a>"]);
    s.post("/admin/advertising/plans/1/toggle", &owner, "").await;
    lacks(&s.get("/advertising/plans", "").await, &["Gold"]);
    s.post("/admin/advertising/plans/1/delete", &owner, "").await;
    assert_eq!(s.number("SELECT COUNT(*) FROM ad_plans").await, 0);
    s.post("/admin/advertising/terms", &owner, "terms_body=Rules+of+[sitename]+in+[country]&country=Norway").await;
    let p = s.get("/advertising/terms", "").await;
    has(&p, &["Rules of ", " in Norway", "Norway, "]);
    lacks(&p, &["[sitename]", "[country]"]);

    has(&s.get("/admin/advertising/clients/1/delete", &owner).await, &["Delete Advertising Client: Acme"]);
    s.post("/admin/advertising/clients/1/delete", &owner, "").await;
    assert_eq!(s.number("SELECT COUNT(*) FROM banners").await, 0);
    has(&s.get("/admin/advertising/add", &owner).await, &["any Advertising Client"]);
}

#[tokio::test]
async fn every_module_can_be_the_home_page() {
    let (s, owner) = stories().await;
    for module in ["Advertising", "AvantGo", "Feedback", "Members_List", "Recommend_Us", "Search", "Statistics", "Top"] {
        s.post(&format!("/admin/modules/{module}/home"), &owner, "").await;
        let p = s.get("/", "").await;
        assert_eq!(p.status, if module == "AvantGo" { StatusCode::SEE_OTHER } else { StatusCode::OK }, "{module}");
    }
    assert_eq!(s.number("SELECT COUNT(*) FROM settings WHERE key = 'home_module' AND value = 'Top'").await, 1);
    assert_eq!(s.get("/nothing-here", "").await.status, StatusCode::NOT_FOUND);
    assert_eq!(s.get("/advertising", "").await.status, StatusCode::OK);
    assert!(s.get("/advertising/client", "").await.body.contains("Client Login") && !PASSWORD.is_empty());
}
