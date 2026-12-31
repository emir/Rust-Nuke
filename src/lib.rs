pub mod admin;
pub mod auth;
pub mod blocks;
pub mod config;
pub mod ctx;
pub mod db;
pub mod error;
pub mod i18n;
pub mod modules;
pub mod settings;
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
    pub limiter: auth::Limiter,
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
        Ok(Self(Arc::new(Inner {
            db, config, http, limiter: Default::default(),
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
