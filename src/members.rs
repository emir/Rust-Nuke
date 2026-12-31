//! What a member is: profile, points, karma, subscription.
use crate::{App, auth, ctx::{Ctx, Fields}, db::{Tx, now}, error::Result, i18n::t};
use regex::Regex;
use sqlx::SqlitePool;
use std::{collections::HashSet, sync::LazyLock};

#[derive(Clone, Debug, Default)]
pub struct Member {
    pub id: i64,
    pub username: String,
    pub name: String,
    pub email: String,
    pub fake_email: String,
    pub url: String,
    pub icq: String,
    pub aim: String,
    pub yim: String,
    pub msnm: String,
    pub location: String,
    pub occupation: String,
    pub interests: String,
    pub signature: String,
    pub bio: String,
    pub avatar: String,
    pub points: i64,
    pub karma: i64,
    pub last_ip: String,
    pub newsletter: bool,
    pub show_email: bool,
    pub hide_online: bool,
    pub broadcast: bool,
    pub news_num: i64,
    pub custom_box: String,
    pub custom_box_on: bool,
    pub notify_reply: bool,
    pub notify_pm: bool,
    pub popup_pm: bool,
    pub attach_sig: bool,
    pub allow_bbcode: bool,
    pub allow_html: bool,
    pub allow_smile: bool,
    pub timezone: i64,
    pub date_format: String,
    pub comment_mode: String,
    pub comment_order: i64,
    pub threshold: i64,
    pub hide_scores: bool,
    pub comment_max: i64,
    pub subscribed_until: Option<i64>,
}

impl Member {
    pub async fn load(db: &SqlitePool, id: i64) -> Result<Option<Self>> {
        let now = now();
        Ok(sqlx::query_as!(Member,
            r#"SELECT u.id, username, name, email, fake_email, url, icq, aim, yim, msnm, location, occupation, interests, signature, bio, avatar,
                 points, karma, last_ip, newsletter, show_email, hide_online, broadcast, news_num, custom_box, custom_box_on, notify_reply, notify_pm,
                 popup_pm, attach_sig, allow_bbcode, allow_html, allow_smile, timezone, date_format, comment_mode, comment_order, threshold, hide_scores,
                 comment_max, s.expires_at AS "subscribed_until?"
               FROM users u LEFT JOIN subscriptions s ON s.user_id = u.id AND s.expires_at > ? WHERE u.id = ?"#, now, id
        ).fetch_optional(db).await?)
    }
    pub async fn find(db: &SqlitePool, username: &str) -> Result<Option<Self>> {
        match sqlx::query_scalar!("SELECT id FROM users WHERE username = ?", username).fetch_optional(db).await? {
            Some(id) => Self::load(db, id).await,
            None => Ok(None),
        }
    }
    pub fn avatar_url(&self) -> String { avatar_url(self.id, &self.avatar) }
    /// The address everybody may see.
    pub fn public_email(&self) -> &str {
        if !self.fake_email.is_empty() { &self.fake_email } else if self.show_email { &self.email } else { "" }
    }
    pub fn signature_html(&self) -> String { clean_html(&self.signature) }
    pub fn bio_html(&self) -> String { clean_html(&self.bio) }
    /// "199 days, 23 hours, 52 minutes, 8 seconds"
    pub fn subscription_left(&self) -> Option<String> {
        let s = self.subscribed_until? - now();
        Some(format!("{} {}, {} {}, {} {}, {} {}", s / 86400, t("days"), s / 3600 % 24, t("hours"), s / 60 % 60, t("minutes"), s % 60, t("seconds")))
    }
}

pub fn avatar_url(id: i64, avatar: &str) -> String {
    match avatar.strip_prefix("upload:") {
        Some(time) => format!("/avatar/{id}?{time}"),
        None if avatar.is_empty() => format!("{GALLERY}blank.gif"),
        None => format!("{GALLERY}{avatar}"),
    }
}
pub const GALLERY: &str = "/static/modules/Forums/images/avatars/gallery/";

// ---- checks for new accounts

pub fn valid_email(email: &str) -> bool {
    let parts = email.split_once('@').is_some_and(|(a, b)| !a.is_empty() && b.contains('.') && !b.contains('@'));
    parts && email.len() <= 255 && email.parse::<lettre::Address>().is_ok()
}
/// A homepage: http(s) or nothing.
pub fn clean_url(url: &str) -> &str { if crate::blocks::web_url(url) && url.len() > 8 && url.len() <= 255 { url } else { "" } }

/// Checks the fields every new account needs.
pub fn account_problem(ctx: &Ctx, name: &str, email: &str, password: &str) -> Option<String> {
    if name.is_empty() || email.is_empty() || password.is_empty() { return Some(t("You must complete all compulsory fields")) }
    if !auth::valid_username(name) { return Some(t("ERROR: Invalid Nickname")) }
    if !valid_email(email) { return Some(t("ERROR: Invalid Email")) }
    auth::password_problem(password, ctx.settings.min_pass)
}

/// Is the nickname or e-mail address in use, by a member or by somebody about to become one?
pub async fn taken(tx: &mut Tx, username: &str, email: &str) -> Result<Option<String>> {
    let r = sqlx::query!(
        r#"SELECT EXISTS (SELECT 1 FROM users WHERE username = ?1) OR EXISTS (SELECT 1 FROM pending_users WHERE mailed AND username = ?1) AS "name!: bool",
                  EXISTS (SELECT 1 FROM users WHERE email = ?2) OR EXISTS (SELECT 1 FROM pending_users WHERE mailed AND email = ?2) AS "email!: bool""#,
        username, email
    ).fetch_one(&mut **tx).await?;
    Ok(if r.name { Some(t("ERROR: Nickname already taken")) } else if r.email { Some(t("ERROR: Email address already registered")) } else { None })
}

/// At most `max` characters.
pub fn cut(text: &str, max: usize) -> String { text.chars().take(max).collect() }

/// The part of the profile that members and administrators both can change.
pub async fn save_profile(tx: &mut Tx, id: i64, form: &Fields) -> Result<()> {
    let f = |name, max| cut(form.get(name), max);
    let (name, email, fake, url) = (f("realname", 60), form.get("user_email"), f("femail", 255), clean_url(form.get("user_website")));
    let (icq, aim, yim, msnm) = (f("user_icq", 100), f("user_aim", 100), f("user_yim", 100), f("user_msnm", 100));
    let (location, occupation, interests, signature) = (f("user_from", 100), f("user_occ", 100), f("user_interests", 255), f("user_sig", 255));
    let (newsletter, show_email) = (form.yes("newsletter"), form.yes("user_viewemail"));
    sqlx::query!(
        "UPDATE users SET name = ?, email = ?, fake_email = ?, url = ?, icq = ?, aim = ?, yim = ?, msnm = ?, location = ?, occupation = ?,
         interests = ?, signature = ?, newsletter = ?, show_email = ? WHERE id = ?",
        name, email, fake, url, icq, aim, yim, msnm, location, occupation, interests, signature, newsletter, show_email, id
    ).execute(&mut **tx).await?;
    Ok(())
}

/// Member-written HTML, reduced to the harmless tags PHP-Nuke allowed. Line breaks are kept; paragraphs become empty lines.
pub fn clean_html(text: &str) -> String {
    static CLEANER: LazyLock<ammonia::Builder<'static>> = LazyLock::new(|| {
        let tags = ["b", "i", "u", "strike", "em", "strong", "tt", "br", "p", "div", "blockquote", "ul", "ol", "li", "a"];
        let mut b = ammonia::Builder::empty();
        b.tags(HashSet::from(tags)).add_tag_attributes("a", ["href", "title"]).add_tag_attributes("div", ["align"])
            .url_schemes(HashSet::from(["http", "https", "mailto"])).url_relative(ammonia::UrlRelative::PassThrough)
            .link_rel(Some("nofollow noopener"));
        b
    });
    static PARAGRAPH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s*(?:</?p>\s*)+").unwrap());
    static BLOCK_BEFORE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"</?(?:div|blockquote|ul|ol|li)[^<>]*>$").unwrap());
    static BLOCK_AFTER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^</?(?:div|blockquote|ul|ol|li)\b").unwrap());
    let html = CLEANER.clean(text).to_string();
    let mut out = String::with_capacity(html.len());
    for part in PARAGRAPH.split(&html).filter(|p| !p.is_empty()) {
        // Next to a list or a quotation the line ends anyway.
        if !out.is_empty() && !BLOCK_BEFORE.is_match(&out) && !BLOCK_AFTER.is_match(part) { out += "<br><br>" }
        out += part;
    }
    out.replace('\n', "<br>\n")
}

/// Longer texts by administrators: also headings, pictures and tables, but no scripts.
pub fn page_html(text: &str) -> String {
    static CLEANER: LazyLock<ammonia::Builder<'static>> = LazyLock::new(|| {
        let mut b = ammonia::Builder::default();
        b.link_rel(Some("noopener")).add_generic_attributes(["align"]);
        b
    });
    let html = CLEANER.clean(text).to_string();
    // Somebody who writes paragraphs does not want more line breaks.
    if ["<p", "<br", "<div", "<table", "<ul", "<ol", "<h"].iter().any(|tag| html.contains(tag)) { html } else { html.replace('\n', "<br>\n") }
}

// ---- points

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Activity {
    Journal, JournalComment, Recommend, Story, NewsComment, NewsFriend, NewsVote, PollVote, PollComment, ForumTopic, ForumReply,
    ReviewComment, PageView, LinkVisit, LinkVote, LinkComment, Download, DownloadVote, DownloadComment, Broadcast, Banner,
}
use Activity::*;

/// Key, name and description of everything that can earn points.
pub const ACTIVITIES: &[(Activity, &str, &str, &str)] = &[
    (Journal, "journal", "Journal Entry", "Personal user's Journal entry. Valid for publics and privates entries"),
    (JournalComment, "journal_comment", "Journal Comment", "Each comment posted in a public user's Journal"),
    (Recommend, "recommend", "Recommendation to a Friend", "Each time a user send the link to our site to a friend via Recommend Us Module"),
    (Story, "story", "News Submission Published", "News that the user sends from Submit News module and then published by the administrator"),
    (NewsComment, "news_comment", "News Comment", "Comment published for any article and/or news"),
    (NewsFriend, "news_friend", "News Sent to a Friend", "Each article's or news has an option to send it to a friend. Points valid for each time the user sends the article to a friend"),
    (NewsVote, "news_vote", "News Article Rating", "Each time a user votes for any article"),
    (PollVote, "poll_vote", "Vote in Surveys", "Each vote registered for any survey, actual or old ones are valid"),
    (PollComment, "poll_comment", "Comment in Surveys", "Comment published for any actual or old survey"),
    (ForumTopic, "forum_topic", "Forum New Post", "Each time the user opens a new thread in the Forums"),
    (ForumReply, "forum_reply", "Forum Answer Post", "Forums threads answered or replied"),
    (ReviewComment, "review_comment", "Review Comment", "Comment published for any review in the Reviews module"),
    (PageView, "page_view", "Page View", "Get points for each page view generated by the user. Valid for any page of the site"),
    (LinkVisit, "link_visit", "Visit to a WebLink", "Each time a user clicks to visit any resource on WebLinks module"),
    (LinkVote, "link_vote", "Rate to any WebLink", "Each time a user votes for a resource in WebLinks module"),
    (LinkComment, "link_comment", "Comment to any WebLink", "Comments posted on any resource in the WebLink module"),
    (Download, "download", "Download of a File", "Each time a user clicks to download any file or resource on Downloads module"),
    (DownloadVote, "download_vote", "Rate to any Download", "Each time a user votes for a resource in Downloads module"),
    (DownloadComment, "download_comment", "Comment to any Download", "Comments posted on any resource in the Downloads module"),
    (Broadcast, "broadcast", "Broadcast Message", "Each time a user publish a public message using the Broadcast message system"),
    (Banner, "banner", "Click on any Banner", "The best way to give back a user something is to give him some points for banner clicks on your site"),
];

/// Gives the signed-in member the points an administrator set for this activity, if any.
pub async fn award(ctx: &Ctx, activity: Activity) -> Result<()> {
    match &ctx.user { Some(user) => award_to(&ctx.app, user.id, activity).await, None => Ok(()) }
}
pub async fn award_to(app: &App, user: i64, activity: Activity) -> Result<()> {
    let key = ACTIVITIES.iter().find(|a| a.0 == activity).map_or("", |a| a.1);
    let points = sqlx::query_scalar!("SELECT points FROM activity_points WHERE activity = ?", key).fetch_optional(&app.db).await?.unwrap_or(0);
    if points > 0 {
        sqlx::query!("UPDATE users SET points = points + ? WHERE id = ?", points, user).execute(&app.db).await?;
    }
    Ok(())
}

// ---- karma

/// Name, what it says about the member, what it does.
pub const KARMA: [(&str, &str); 4] = [
    ("Good Karma", "This is a normal good user"),
    ("Regular Karma", "This user has been marked, requires atention"),
    ("Bad Karma", "This user is bad and his comments are moderated"),
    ("Devil Karma", "This user is a devil and his comments will not be published"),
];

// ---- subscriptions

/// Ends subscriptions that ran out and tells the members.
pub async fn end_subscriptions(app: &App) -> sqlx::Result<()> {
    let now = now();
    let ended = sqlx::query!(
        "SELECT u.id, u.username, u.email FROM subscriptions s JOIN users u ON u.id = s.user_id WHERE s.expires_at <= ?", now
    ).fetch_all(&app.db).await?;
    for u in ended {
        sqlx::query!("DELETE FROM subscriptions WHERE user_id = ? AND expires_at <= ?", u.id, now).execute(&app.db).await?;
        let site = app.settings();
        app.mail(&u.email, format!("{}: {}", site.site_name, t("Subscription Expired")), letter(app, &u.username,
            &t("This is an automated message to let you know that your subscription at {site} has expired.").replace("{site}", &site.site_name)));
    }
    Ok(())
}

/// Greeting, text, signature.
pub fn letter(app: &App, username: &str, text: &str) -> String {
    let site = app.settings();
    format!("{} {username}!\n\n{text}\n\n{} {}\n{}", t("Hello"), site.site_name, t("Team"), site.site_url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn member_html_is_harmless() {
        let html = clean_html("<b>hi</b>\n<script>alert(1)</script><img src=x onerror=alert(1)><a href=\"javascript:alert(1)\" onclick=\"x\">a</a><div style=\"position:fixed\">d");
        assert!(html.contains("<b>hi</b><br>") && html.contains("<div>d</div>"), "{html}");
        for bad in ["script", "img", "onclick", "style", "alert"] { assert!(!html.contains(bad), "{bad}: {html}") }
    }

    #[test]
    fn paragraphs_become_empty_lines() {
        for (text, html) in [
            ("<p>One.</p><p>Two.</p>", "One.<br><br>Two."), ("<p class=\"x\">One.</p>\n\n<p>Two.</p>\n", "One.<br><br>Two."), ("One.<p>Two.", "One.<br><br>Two."),
            ("<p>See:</p><ul><li>a</li></ul><p>End</p>", "See:<ul><li>a</li></ul>End"), ("One.\n\nTwo.", "One.<br>\n<br>\nTwo."), ("<p><b>One</b></p><p>Two</p>", "<b>One</b><br><br>Two"), ("&lt;p&gt;", "&lt;p&gt;"), ("<p></p>", ""),
        ] { assert_eq!(clean_html(text), html, "{text}") }
    }

    #[test]
    fn emails() {
        for bad in ["", "a", "a@b", "a@b.c d", "a b@c.de", "a@b@c.de", "a@b.de\r\nBcc: x@y.z"] { assert!(!valid_email(bad), "{bad}") }
        assert!(valid_email("some.one+tag@mail.example.com"));
    }
}
