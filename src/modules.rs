//! The modules compiled into this program, and who may open them.
use crate::{ctx::Ctx, error::Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Audience { All, Members, Admins, Guests, Subscribers }

impl Audience {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::All => "all", Self::Members => "members", Self::Admins => "admins",
            Self::Guests => "guests", Self::Subscribers => "subscribers",
        }
    }
    /// Anything unknown is treated as the most restricted.
    pub fn parse(s: &str) -> Self {
        match s {
            "all" => Self::All, "members" => Self::Members, "guests" => Self::Guests,
            "subscribers" => Self::Subscribers, _ => Self::Admins,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All Visitors", Self::Members => "Registered Users Only", Self::Admins => "Administrators Only",
            Self::Guests => "Anonymous Users Only", Self::Subscribers => "Subscribed Users Only",
        }
    }
    /// Administrators see everything.
    pub fn allows(self, ctx: &Ctx) -> bool {
        ctx.admin.is_some() || match self {
            Self::All => true,
            Self::Members => ctx.user.is_some(),
            Self::Guests => ctx.user.is_none(),
            Self::Subscribers => ctx.subscriber,
            Self::Admins => false,
        }
    }
}

pub struct Module {
    pub name: &'static str,
    pub title: &'static str,
    pub path: &'static str,
    pub active: bool,
    pub audience: Audience,
    /// Administration panel: icon and label. Its address is /admin/<path>.
    pub panel: Option<(&'static str, &'static str)>,
}

const fn module(
    name: &'static str, title: &'static str, path: &'static str, active: bool, audience: Audience,
    panel: Option<(&'static str, &'static str)>,
) -> Module {
    Module { name, title, path, active, audience, panel }
}

use Audience::{All, Members};
pub const ALL: &[Module] = &[
    module("Advertising", "Advertising", "advertising", true, All, Some(("banners", "Banners"))),
    module("AvantGo", "AvantGo", "avantgo", true, All, None),
    module("Content", "Content", "content", false, All, Some(("content", "Content"))),
    module("Downloads", "Downloads", "downloads", true, All, Some(("downloads", "Downloads"))),
    module("Encyclopedia", "Encyclopedia", "encyclopedia", false, All, Some(("encyclopedia", "Encyclopedia"))),
    module("FAQ", "FAQ", "faq", true, All, Some(("faq", "F.A.Q."))),
    module("Feedback", "Feedback", "feedback", true, All, None),
    module("Forums", "Forums", "forums", false, All, Some(("forums", "Forums"))),
    module("Journal", "Journal", "journal", true, All, None),
    module("Members_List", "Members List", "members", false, Members, None),
    module("News", "News", "news", true, All, Some(("stories", "News"))),
    module("Private_Messages", "Private Messages", "private-messages", true, All, None),
    module("Recommend_Us", "Recommend Us", "recommend-us", true, All, None),
    module("Reviews", "Reviews", "reviews", false, All, Some(("reviews", "Reviews"))),
    module("Search", "Search", "search", true, All, None),
    module("Statistics", "Statistics", "statistics", true, All, None),
    module("Stories_Archive", "Stories Archive", "stories-archive", true, All, None),
    module("Submit_News", "Submit News", "submit-news", true, All, None),
    module("Surveys", "Surveys", "surveys", true, All, Some(("surveys", "Polls/Surveys"))),
    module("Top", "Top 10", "top", true, All, None),
    module("Topics", "Topics", "topics", true, All, Some(("topics", "Topics"))),
    module("Web_Links", "Web Links", "web-links", true, All, Some(("weblinks", "Web Links"))),
    module("Your_Account", "Your Account", "your-account", true, All, Some(("users", "Users"))),
];

pub fn by_name(name: &str) -> Option<&'static Module> { ALL.iter().find(|m| m.name == name) }
pub fn by_path(path: &str) -> Option<&'static Module> { ALL.iter().find(|m| m.path == path) }

#[derive(Debug, PartialEq)]
pub enum Access { Granted, Inactive, Denied { audience: Audience, group: Option<String> } }

/// May this visitor open the module? Points decide whether a member belongs to the module's group.
pub async fn access(ctx: &Ctx, name: &str) -> Result<Access> {
    let row = sqlx::query!(
        r#"SELECT m.active, m.audience, g.name AS "group?", g.points AS "points?"
           FROM modules m LEFT JOIN groups g ON g.id = m.group_id WHERE m.name = ?"#, name
    ).fetch_optional(&ctx.app.db).await?;
    let Some(row) = row else { return Ok(Access::Inactive) };
    if ctx.admin.is_some() { return Ok(Access::Granted) }
    if !row.active { return Ok(Access::Inactive) }
    let audience = Audience::parse(&row.audience);
    let group = row.group.filter(|_| audience == Members);
    let in_group = group.is_none() || ctx.user.as_ref().is_some_and(|u| u.points >= row.points.unwrap_or(0));
    Ok(if audience.allows(ctx) && in_group { Access::Granted } else { Access::Denied { audience, group } })
}
