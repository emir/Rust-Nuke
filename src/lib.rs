pub mod account;
pub mod admin;
pub mod advertising;
pub mod auth;
pub mod avantgo;
pub mod blocks;
pub mod catalog;
pub mod comments;
pub mod config;
pub mod content;
pub mod ctx;
pub mod db;
pub mod encyclopedia;
pub mod error;
pub mod faq;
pub mod feedback;
pub mod forums;
pub mod i18n;
pub mod journal;
pub mod mail;
pub mod members;
pub mod modules;
pub mod news;
pub mod private_messages;
pub mod reviews;
pub mod search;
pub mod settings;
pub mod statistics;
pub mod surveys;
pub mod text;
pub mod top;
pub mod visits;
pub mod web;

use config::Config;
use settings::Settings;
use std::{ops::Deref, sync::{Arc, RwLock}, time::Duration};

#[derive(Clone)]
pub struct App(Arc<Inner>);
pub struct Inner {
    pub db: sqlx::SqlitePool,
    pub config: Config,
    pub http: reqwest::Client,
    /// For addresses a member typed in: only reaches the public internet.
    pub public_http: reqwest::Client,
    pub mailer: mail::Mailer,
    /// Failed sign-ins and wrong codes.
    pub limiter: auth::Limiter,
    /// Registrations and forgotten passwords: things that send mail.
    pub mail_limiter: auth::Limiter,
    pub feed_limiter: auth::Limiter,
    /// Comments and stories.
    pub post_limiter: auth::Limiter,
    settings: RwLock<Arc<Settings>>,
    saving: tokio::sync::Mutex<()>,
}
impl Deref for App {
    type Target = Inner;
    fn deref(&self) -> &Inner { &self.0 }
}

impl App {
    pub async fn new(config: Config) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        std::fs::create_dir_all(&config.data_dir)?;
        let db = db::open(&config.data_dir.join("rustnuke.db")).await?;
        let settings = Settings::load(&db).await?;
        let http = reqwest::Client::builder().user_agent("Rust-Nuke").timeout(Duration::from_secs(10)).build()?;
        let mailer = mail::Mailer::new(&config)?;
        Ok(Self(Arc::new(Inner {
            db, config, http, public_http: blocks::public_client()?, mailer,
            limiter: auth::Limiter::new(10, 15 * 60), mail_limiter: auth::Limiter::new(10, 3600), feed_limiter: auth::Limiter::new(30, 600), post_limiter: auth::Limiter::new(20, 600),
            settings: RwLock::new(Arc::new(settings)), saving: Default::default(),
        })))
    }
    pub fn settings(&self) -> Arc<Settings> { self.settings.read().unwrap_or_else(|e| e.into_inner()).clone() }

    pub async fn change_settings(&self, change: impl FnOnce(&mut Settings)) -> sqlx::Result<()> {
        let _one_at_a_time = self.saving.lock().await;
        let mut settings = (*self.settings()).clone();
        change(&mut settings);
        settings.save(&self.db).await?;
        *self.settings.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(settings);
        Ok(())
    }
}
