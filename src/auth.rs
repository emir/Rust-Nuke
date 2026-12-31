//! Passwords, sessions and the sign-in limiter.
use crate::{db::now, error::Result};
use argon2::{Argon2, PasswordHasher, PasswordVerifier, password_hash::phc::PasswordHash};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use std::{collections::HashMap, sync::{LazyLock, Mutex}};

pub const COOKIE: &str = "rustnuke";
pub const SESSION_LIFE: i64 = 30 * 86400;
/// The administration closes after this many idle seconds; the member stays signed in.
pub const ADMIN_IDLE: i64 = 2 * 3600;
const MAX_PASSWORD: usize = 128;

/// Hashing takes 19 MB each time: a flood of sign-ins has to queue up instead of filling the memory.
static HASHING: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);

pub async fn hash_password(password: String) -> Result<String> {
    let _turn = HASHING.acquire().await;
    tokio::task::spawn_blocking(move || Argon2::default().hash_password(password.as_bytes()).map(|h| h.to_string()))
        .await?
        .map_err(|e| std::io::Error::other(e.to_string()).into())
}

/// Checks a name and password; unknown names take as long as wrong passwords.
pub async fn check_password(db: &SqlitePool, username: &str, password: String) -> Result<Option<i64>> {
    let row = sqlx::query!("SELECT id, password_hash FROM users WHERE username = ?", username).fetch_optional(db).await?;
    verify(row.map(|r| (r.id, r.password_hash)), password).await
}
/// The id, if the password belongs to this account.
pub async fn verify(account: Option<(i64, String)>, password: String) -> Result<Option<i64>> {
    static NOBODY: LazyLock<String> =
        LazyLock::new(|| Argon2::default().hash_password(b"nobody").expect("default parameters").to_string());
    if password.len() > MAX_PASSWORD { return Ok(None) }
    let (id, hash) = account.unzip();
    let _turn = HASHING.acquire().await;
    let ok = tokio::task::spawn_blocking(move || {
        PasswordHash::new(hash.as_deref().unwrap_or(&NOBODY))
            .is_ok_and(|h| Argon2::default().verify_password(password.as_bytes(), &h).is_ok())
    })
    .await?;
    Ok(id.filter(|_| ok))
}

/// What is wrong with a new password, if anything.
pub fn password_problem(password: &str, min: i64) -> Option<String> {
    if (password.chars().count() as i64) < min {
        Some(crate::i18n::t("Your password must be at least {n} characters long").replace("{n}", &min.to_string()))
    } else if password.len() > MAX_PASSWORD {
        Some(crate::i18n::t("This password is too long"))
    } else {
        None
    }
}

pub fn valid_username(name: &str) -> bool {
    (2..=25).contains(&name.chars().count()) && name.starts_with(char::is_alphanumeric) && name.chars().all(|c| c.is_alphanumeric() || "_-.".contains(c))
}

pub fn token_hash(token: &str) -> String {
    Sha256::digest(token).iter().map(|b| format!("{b:02x}")).collect()
}

/// Letters and digits nobody can guess, without the ones that look alike (5 bits each).
pub fn random_text(len: usize) -> Result<String> {
    let mut bytes = vec![0u8; len];
    getrandom::fill(&mut bytes).map_err(|e| std::io::Error::other(e.to_string()))?;
    Ok(bytes.iter().map(|b| b"abcdefghijkmnpqrstuvwxyz23456789"[(b % 32) as usize] as char).collect())
}

/// Stores a new password and signs the account out everywhere except in the session `keep`.
pub async fn set_password(tx: &mut crate::db::Tx, user_id: i64, hash: &str, keep: Option<&str>) -> Result<()> {
    let keep = keep.map(token_hash);
    sqlx::query!("UPDATE users SET password_hash = ? WHERE id = ?", hash, user_id).execute(&mut **tx).await?;
    sqlx::query!("DELETE FROM sessions WHERE user_id = ? AND token_hash IS NOT ?", user_id, keep).execute(&mut **tx).await?;
    sqlx::query!("DELETE FROM password_codes WHERE user_id = ?", user_id).execute(&mut **tx).await?;
    Ok(())
}

/// Always a new token, so a cookie planted before sign-in is worthless afterwards.
pub async fn start_session(db: &SqlitePool, user_id: i64, admin: bool, old: Option<&str>) -> Result<String> {
    let token = random_text(43)?;
    let (hash, now) = (token_hash(&token), now());
    let admin_seen = admin.then_some(now);
    if let Some(old) = old { end_session(db, old).await? }
    sqlx::query!(
        "INSERT INTO sessions (token_hash, user_id, created_at, last_seen, admin_seen) VALUES (?, ?, ?, ?, ?)",
        hash, user_id, now, now, admin_seen
    ).execute(db).await?;
    Ok(token)
}

pub async fn end_session(db: &SqlitePool, token: &str) -> Result<()> {
    let hash = token_hash(token);
    sqlx::query!("DELETE FROM sessions WHERE token_hash = ?", hash).execute(db).await?;
    Ok(())
}

/// Counts events per address (or any other key) and says when there were too many.
pub struct Limiter { max: u32, window: i64, seen: Mutex<HashMap<String, (u32, i64)>> }

impl Limiter {
    pub fn new(max: u32, window: i64) -> Self { Self { max, window, seen: Default::default() } }
    pub fn blocked(&self, key: &str) -> bool {
        let key = &visitor(key);
        let map = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        map.get(key).is_some_and(|(n, since)| *n >= self.max && now() - since < self.window)
    }
    pub fn hit(&self, key: &str) { self.allow(key); }
    /// Counts and answers in one step, so that many requests at the same moment do not all get through.
    pub fn allow(&self, key: &str) -> bool {
        let mut map = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        let now = now();
        map.retain(|_, (_, since)| now - *since < self.window);
        let count = &mut map.entry(visitor(key)).or_insert((0, now)).0;
        *count = count.saturating_add(1);
        *count <= self.max
    }
    /// Takes back one count. The others stay: signing in to one's own account does not buy new guesses at another.
    pub fn forgive(&self, key: &str) {
        if let Some((n, _)) = self.seen.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&visitor(key)) { *n = n.saturating_sub(1) }
    }
}
/// One IPv6 visitor has a whole network of addresses.
fn visitor(key: &str) -> String { key.parse().map_or_else(|_| key.to_owned(), crate::visits::network) }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn limits() {
        let l = Limiter::new(2, 60);
        assert_eq!([l.allow("a"), l.allow("a"), l.allow("a"), l.allow("b")], [true, true, false, true]);
        assert!(l.blocked("a") && !l.blocked("b"));
        l.allow("2001:db8::1");
        l.forgive("2001:db8::2");
        assert!(l.allow("2001:db8::3") && l.allow("2001:db8::4") && !l.allow("2001:db8::5") && l.allow("2001:db8:0:1::1"));
    }
}
