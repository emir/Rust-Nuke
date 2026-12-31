//! Site preferences: one typed struct, stored as key/value rows. Missing rows use the default.
use sqlx::SqlitePool;

pub trait Value: Sized {
    fn parse(s: &str) -> Option<Self>;
    fn text(&self) -> String;
}
impl Value for String {
    fn parse(s: &str) -> Option<Self> { Some(s.to_owned()) }
    fn text(&self) -> String { self.clone() }
}
impl Value for i64 {
    fn parse(s: &str) -> Option<Self> { s.trim().parse().ok() }
    fn text(&self) -> String { self.to_string() }
}
impl Value for bool {
    fn parse(s: &str) -> Option<Self> { match s { "1" => Some(true), "0" => Some(false), _ => None } }
    fn text(&self) -> String { if *self { "1" } else { "0" }.into() }
}

macro_rules! settings {
    ($($name:ident: $ty:ty = $default:expr;)*) => {
        #[derive(Clone, Debug)]
        pub struct Settings { $(pub $name: $ty),* }
        impl Default for Settings {
            fn default() -> Self { Self { $($name: $default.into()),* } }
        }
        impl Settings {
            /// Unknown keys and values that do not parse are ignored.
            pub fn set(&mut self, key: &str, value: &str) {
                match key {
                    $(stringify!($name) => if let Some(v) = <$ty as Value>::parse(value) { self.$name = v },)*
                    _ => {}
                }
            }
            pub fn pairs(&self) -> Vec<(&'static str, String)> {
                vec![$((stringify!($name), self.$name.text())),*]
            }
        }
    };
}

settings! {
    home_module: String = "News";
    site_name: String = "Rust-Nuke Powered Site";
    reviews_title: String = "Reviews Section Title";
    reviews_text: String = "Reviews Section Long Description";
    site_url: String = "http://localhost:8080";
    slogan: String = "Your slogan here";
    start_date: String = jiff::Timestamp::now().strftime("%B %Y").to_string();
    admin_email: String = "webmaster@example.com";
    top: i64 = 10;
    story_home: i64 = 10;
    old_num: i64 = 30;
    ultramode: bool = false;
    anon_post: bool = false;
    theme: String = "DeepBlue";
    language: String = "english";
    multilingual: bool = true;
    use_flags: bool = false;
    foot1: String = "All logos and trademarks in this site are property of their respective owner. The comments are property of their posters.";
    foot2: String = "";
    foot3: String = "";
    backend_title: String = "Rust-Nuke Powered Site";
    backend_language: String = "en-us";
    notify: bool = false;
    notify_email: String = "webmaster@example.com";
    notify_subject: String = "NEWS for my site";
    notify_message: String = "Hey! You got a new submission for your site.";
    notify_from: String = "webmaster";
    moderate: i64 = 1;
    comment_limit: i64 = 4096;
    anonymous: String = "Anonymous";
    admin_graphic: bool = true;
    http_ref: bool = true;
    http_ref_max: i64 = 1000;
    poll_comm: bool = true;
    article_comm: bool = true;
    min_pass: i64 = 8;
    broadcast_msg: bool = true;
    my_headlines: bool = true;
    user_news: bool = true;
    censor_mode: i64 = 1;
    censor_replace: String = "*****";
    forum_closed: bool = false;
    forum_email: bool = false;
    forum_flood: i64 = 15;
    forum_topics: i64 = 50;
    forum_posts: i64 = 15;
    forum_hot: i64 = 25;
    forum_date: String = "D M d, Y g:i a";
    forum_zone: i64 = 0;
    forum_prune: bool = false;
    forum_poll_options: i64 = 10;
    forum_html: bool = true;
    forum_html_tags: String = "b,i,u,pre";
    forum_bbcode: bool = true;
    forum_smilies: bool = true;
    forum_signatures: bool = true;
    forum_record: i64 = 0;
    forum_record_at: i64 = 0;
    pm_on: bool = true;
    pm_inbox: i64 = 100;
    pm_sentbox: i64 = 100;
    pm_savebox: i64 = 100;
    optimize_runs: i64 = 0;
    optimize_saved: i64 = 0;
}

impl Settings {
    pub async fn load(db: &SqlitePool) -> sqlx::Result<Self> {
        let mut s = Self::default();
        for row in sqlx::query!("SELECT key, value FROM settings").fetch_all(db).await? {
            s.set(&row.key, &row.value);
        }
        Ok(s)
    }

    pub async fn save(&self, db: &SqlitePool) -> sqlx::Result<()> {
        let mut tx = crate::db::write(db).await?;
        for (key, value) in self.pairs() {
            sqlx::query!(
                "INSERT INTO settings (key, value) VALUES (?, ?) ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                key, value
            )
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await
    }
}

/// A line of the logo: as large as its place allows.
pub struct Line<'a> { pub text: &'a str, pub size: String, pub width: i64 }
impl<'a> Line<'a> {
    /// `letter` is the usual width of a letter, compared to the size.
    fn new(text: &'a str, largest: f64, letter: f64, stretch: f64, place: f64) -> Self {
        let letters = text.chars().count().max(1) as f64 * letter;
        let size = largest.min(place / (letters * 0.85));
        Self { text, size: format!("{size:.1}"), width: place.min(letters * size * stretch).round() as i64 }
    }
}
impl Settings {
    /// Name and slogan for the logo on every page; the program's own until the site has them.
    pub fn logo(&self) -> (Line<'_>, Line<'_>) {
        let default = Self::default();
        let name = if self.site_name.trim().is_empty() || self.site_name == default.site_name { "Rust-Nuke" } else { self.site_name.trim() };
        let slogan = if self.slogan.trim().is_empty() || self.slogan == default.slogan { "advanced content management system" } else { self.slogan.trim() };
        (Line::new(name, 44.0, 0.47, 1.0, 159.0), Line::new(slogan, 8.5, 0.6, 1.3, 208.0))
    }
}
