//! Interface texts. The English text is the key, so English needs no file.
//! To add a language, put `locales/<name>.json` ({"English text": "translation"}) in the source tree.
use rust_embed::RustEmbed;
use std::{collections::HashMap, sync::LazyLock};

#[derive(RustEmbed)]
#[folder = "locales/"]
#[include = "*.json"]
struct Files;

static CATALOG: LazyLock<HashMap<String, HashMap<String, String>>> = LazyLock::new(|| {
    Files::iter()
        .filter_map(|file| {
            let name = file.strip_suffix(".json")?.to_owned();
            match serde_json::from_slice(&Files::get(&file)?.data) {
                Ok(texts) => Some((name, texts)),
                Err(e) => {
                    tracing::error!("locales/{file}: {e}");
                    None
                }
            }
        })
        .collect()
});

tokio::task_local! {
    /// Language of the request being answered.
    pub static LANG: String;
}

pub fn languages() -> Vec<String> {
    let mut all: Vec<_> = CATALOG.keys().cloned().chain(["english".into()]).collect();
    all.sort();
    all.dedup();
    all
}

pub fn t(text: &str) -> String {
    LANG.try_with(|lang| CATALOG.get(lang)?.get(text).cloned()).ok().flatten().unwrap_or_else(|| text.to_owned())
}

/// `{{ "Some text"|t }}` in templates.
pub mod filters {
    #[askama::filter_fn]
    pub fn t<T: std::fmt::Display>(text: T, _: &dyn askama::Values) -> askama::Result<String> {
        Ok(super::t(&text.to_string()))
    }
    /// Fills a place like `{n}` in a translated text.
    #[askama::filter_fn]
    pub fn replace<T: std::fmt::Display>(text: T, _: &dyn askama::Values, place: &str, value: &str) -> askama::Result<String> {
        Ok(text.to_string().replace(place, value))
    }
}
