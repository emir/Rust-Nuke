//! A whole site with its own empty database, driven through its router.
#![allow(dead_code)] // not every test file uses everything
use axum::{body::Body, http::{Request, StatusCode, header}};
use http_body_util::BodyExt;
use rust_nuke::{App, config::Config, web};
use std::sync::atomic::{AtomicU32, Ordering};
use tower::ServiceExt;

pub struct Page { pub status: StatusCode, pub body: String, pub location: String, pub cookie: Option<String> }
pub struct Site { pub app: App, pub dir: std::path::PathBuf }
impl Drop for Site { fn drop(&mut self) { std::fs::remove_dir_all(&self.dir).ok(); } }

pub const PASSWORD: &str = "correct horse";

impl Site {
    pub async fn new() -> Self { Self::with_smtp(None).await }
    pub async fn with_smtp(smtp: Option<String>) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!("rustnuke-test-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        let config = Config { addr: "127.0.0.1:0".parse().unwrap(), data_dir: dir.clone(), trust_proxy: true, smtp };
        Self { app: App::new(config).await.unwrap(), dir }
    }
    pub async fn send(&self, req: Request<Body>) -> Page {
        let res = web::router(self.app.clone()).oneshot(req).await.unwrap();
        let (status, location, cookie) = {
            let get = |n| res.headers().get(n).map(|v| v.to_str().unwrap().to_owned());
            (res.status(), get(header::LOCATION).unwrap_or_default(), get(header::SET_COOKIE).map(|c| c.split(';').next().unwrap().to_owned()))
        };
        let body = String::from_utf8_lossy(&res.into_body().collect().await.unwrap().to_bytes()).into_owned();
        Page { status, body, location, cookie }
    }
    pub async fn get(&self, path: &str, cookie: &str) -> Page {
        self.send(Request::get(path).header("cookie", cookie).body(Body::empty()).unwrap()).await
    }
    pub async fn post(&self, path: &str, cookie: &str, form: &str) -> Page {
        self.send(Request::post(path).header("cookie", cookie).header("content-type", "application/x-www-form-urlencoded")
            .header("sec-fetch-site", "same-origin").body(Body::from(form.to_owned())).unwrap()).await
    }
    /// Creates the Super User; returns the session cookie.
    pub async fn owner(&self) -> String {
        let p = self.post("/admin/first", "", &format!("name=Boss&email=boss@example.com&pwd={PASSWORD}")).await;
        assert_eq!((p.status, p.location.as_str()), (StatusCode::SEE_OTHER, "/admin"));
        p.cookie.unwrap()
    }
    pub async fn admin(&self, owner: &str, name: &str, extra: &str) -> String {
        let p = self.post("/admin/authors", owner, &format!("nickname={name}&email={name}@example.com&pwd={PASSWORD}{extra}")).await;
        assert_eq!(p.location, "/admin/authors", "{}", p.body);
        self.post("/admin/login", "", &format!("aid={name}&pwd={PASSWORD}")).await.cookie.unwrap()
    }
    pub async fn number(&self, sql: &'static str) -> i64 { sqlx::query_scalar(sql).fetch_one(&self.app.db).await.unwrap() }
    /// Another visitor: requests come from the address `ip`.
    pub async fn post_from(&self, ip: &str, path: &str, form: &str) -> Page {
        self.send(Request::post(path).header("x-forwarded-for", ip).header("content-type", "application/x-www-form-urlencoded")
            .header("sec-fetch-site", "same-origin").body(Body::from(form.to_owned())).unwrap()).await
    }
    /// A member made by the owner; returns the session cookie.
    pub async fn member(&self, owner: &str, name: &str) -> String {
        let p = self.post("/admin/your-account", owner, &format!("username={name}&user_email={name}@example.com&user_password={PASSWORD}")).await;
        assert_eq!(p.status, StatusCode::SEE_OTHER, "{}", p.body);
        self.login(name, PASSWORD).await.expect("signed in")
    }
    pub async fn login(&self, name: &str, password: &str) -> Option<String> {
        self.post("/login", "", &format!("username={name}&user_password={password}")).await.cookie
    }
    pub fn mails(&self) -> Vec<String> {
        let Ok(folder) = std::fs::read_dir(self.dir.join("mail")) else { return vec![] };
        folder.map(|f| std::fs::read_to_string(f.unwrap().path()).unwrap()).collect()
    }
    /// The mail containing this text; it is sent in the background, so wait a little.
    pub async fn mail(&self, text: &str) -> String {
        for _ in 0..200 {
            if let Some(m) = self.mails().into_iter().find(|m| m.contains(text)) { return m }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        panic!("no mail with {text:?} in {:?}", self.mails());
    }
}
