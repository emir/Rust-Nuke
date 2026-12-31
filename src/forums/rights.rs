//! Who may do what in a forum.
use super::Board;
use crate::{db::Tx, error::Result, i18n::t};
use std::collections::HashMap;

/// The order is the one of the digits in `forums.levels` and of the bits in `forum_access.allowed`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act { View, Read, Post, Reply, Edit, Delete, Sticky, Announce, Vote, Poll }
use Act::*;
pub const ACTS: [(Act, &str); 10] = [
    (View, "View"), (Read, "Read"), (Post, "Post"), (Reply, "Reply"), (Edit, "Edit"), (Delete, "Delete"),
    (Sticky, "Sticky"), (Announce, "Announce"), (Vote, "Vote"), (Poll, "Poll create"),
];
/// Everything a usergroup or member can be allowed.
pub const FULL: i64 = (1 << ACTS.len()) - 1;

/// Everybody, members, those given access, moderators, administrators: the digits 0 to 4.
pub const LEVELS: [&str; 5] = ["ALL", "REG", "PRIVATE", "MOD", "ADMIN"];

/// Ready-made sets of levels ("Simple Mode").
pub const PRESETS: [(&str, &str); 7] = [
    ("Public", "0000113311"), ("Registered", "0011113311"), ("Registered [Hidden]", "1111113311"),
    ("Private", "0222222322"), ("Private [Hidden]", "2222222322"), ("Moderators", "0333333333"), ("Moderators [Hidden]", "3333333333"),
];
pub const DEFAULT: &str = PRESETS[1].1;

pub fn valid_levels(levels: &str) -> bool { levels.len() == ACTS.len() && levels.bytes().all(|b| (b'0'..=b'4').contains(&b)) }

#[derive(Clone, Copy, Default, Debug)]
pub struct Access { pub allowed: i64, pub moderator: bool }

/// What a member was given personally and through usergroups, per forum.
pub async fn of_member(db: &sqlx::SqlitePool, id: i64) -> Result<HashMap<i64, Access>> {
    let rows = sqlx::query!(
        "SELECT forum_id, allowed, moderator FROM forum_access
         WHERE user_id = ?1 OR group_id IN (SELECT group_id FROM usergroup_members WHERE user_id = ?1 AND NOT pending)", id
    ).fetch_all(db).await?;
    let mut all: HashMap<i64, Access> = HashMap::new();
    for r in rows {
        let a = all.entry(r.forum_id).or_default();
        a.allowed |= r.allowed;
        a.moderator |= r.moderator;
    }
    Ok(all)
}

pub fn allows(levels: &str, act: Act, member: bool, access: Access, admin: bool) -> bool {
    admin || match levels.as_bytes().get(act as usize) {
        Some(b'0') => true,
        Some(b'1') => member,
        Some(b'2') => access.moderator || access.allowed & (1 << act as i64) != 0,
        Some(b'3') => access.moderator,
        _ => false,
    }
}

/// "Sorry but only registered users can reply to topics in this forum"
pub fn refusal(levels: &str, act: Act) -> String {
    let who = match levels.as_bytes().get(act as usize) {
        Some(b'1') => "registered users", Some(b'2') => "users granted special access", Some(b'3') => "moderators", _ => "administrators",
    };
    let text = match act {
        View | Read => "Sorry but only {who} can read topics in this forum", Post => "Sorry but only {who} can post topics in this forum",
        Reply => "Sorry but only {who} can reply to topics in this forum", Edit => "Sorry but only {who} can edit posts in this forum",
        Delete => "Sorry but only {who} can delete posts in this forum", Sticky => "Sorry but only {who} can post sticky messages in this forum",
        Announce => "Sorry but only {who} can post announcements in this forum", Vote => "Sorry but only {who} can vote in polls in this forum",
        Poll => "Sorry but only {who} can post polls in this forum",
    };
    t(text).replace("{who}", &format!("<b>{}</b>", t(who)))
}

/// The list below a forum: "You can post new topics in this forum".
pub fn list(b: &Board, f: &super::Forum) -> String {
    let mut out = String::new();
    for (act, what) in [(Post, "post new topics in this forum"), (Reply, "reply to topics in this forum"), (Edit, "edit your posts in this forum"),
        (Delete, "delete your posts in this forum"), (Vote, "vote in polls in this forum")] {
        let can = if b.may(f, act) { "can" } else { "cannot" };
        out += &format!("{} <b>{}</b> {}<br>", t("You"), t(can), t(what));
    }
    if b.moderates(f) { out += &format!("{} <b>{}</b> <a href=\"/forums/{}/moderate\">{}</a><br>", t("You"), t("can"), f.id, t("moderate this forum")) }
    out
}

/// Stores the access of one usergroup or member to one forum.
pub async fn give(tx: &mut Tx, forum: i64, group: Option<i64>, user: Option<i64>, access: Access) -> sqlx::Result<()> {
    sqlx::query!("DELETE FROM forum_access WHERE forum_id = ? AND group_id IS ? AND user_id IS ?", forum, group, user).execute(&mut **tx).await?;
    if access.allowed != 0 || access.moderator {
        sqlx::query!("INSERT INTO forum_access (forum_id, group_id, user_id, allowed, moderator) VALUES (?, ?, ?, ?, ?)", forum, group, user, access.allowed, access.moderator)
            .execute(&mut **tx).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels() {
        let none = Access::default();
        let moderator = Access { moderator: true, ..none };
        let reader = Access { allowed: 1 << Read as i64, ..none };
        for (_, levels) in PRESETS { assert!(valid_levels(levels)) }
        assert!(!valid_levels("0000000005") && !valid_levels("00"));
        let private = PRESETS[3].1;
        assert!(allows(private, View, false, none, false) && !allows(private, Read, true, none, false));
        assert!(allows(private, Read, true, reader, false) && !allows(private, Reply, true, reader, false));
        assert!(allows(private, Reply, true, moderator, false) && allows(private, Announce, true, moderator, false));
        assert!(!allows("4444444444", View, true, moderator, false) && allows("4444444444", View, true, none, true));
        assert!(allows(DEFAULT, Read, false, none, false) && !allows(DEFAULT, Post, false, none, false) && allows(DEFAULT, Post, true, none, false));
    }
}
