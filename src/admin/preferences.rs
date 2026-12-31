use super::go;
use crate::{ctx::{Fields, SuperCtx}, error::Result, i18n::{self, filters, t}, settings::Settings};
use askama::Template;
use axum::{Router, routing::get};

pub fn router() -> Router { Router::new().route("/preferences", get(show).post(save)) }

#[derive(Template)]
#[template(path = "admin/preferences.html")]
struct Page<'a> { s: &'a Settings, languages: Vec<(String, String)> }

const COUNTS: &[(i64, &str)] = &[(5, "5"), (10, "10"), (15, "15"), (20, "20"), (25, "25"), (30, "30")];
const OLD: &[(i64, &str)] = &[(10, "10"), (20, "20"), (30, "30"), (40, "40"), (50, "50")];
const REFERERS: &[(i64, &str)] = &[(100, "100"), (250, "250"), (500, "500"), (1000, "1000"), (2000, "2000")];
const PASSWORD: &[(i64, &str)] = &[(5, "5"), (8, "8"), (10, "10"), (12, "12")];
const MODERATE: &[(i64, &str)] = &[(1, "Moderation by Admin"), (2, "Moderation by Users"), (0, "No Moderation")];
const CENSOR: &[(i64, &str)] = &[(0, "No filtering"), (1, "Exact match"), (2, "Match word at the beginning"), (3, "Match anywhere in the text")];

fn languages() -> Vec<(String, String)> {
    i18n::languages().into_iter().map(|l| {
        let mut label = l.clone();
        if let Some(first) = label.get_mut(..1) { first.make_ascii_uppercase() }
        (l, label)
    }).collect()
}

async fn show(SuperCtx(ctx): SuperCtx) -> Result {
    ctx.page(&t("Web Site Configuration"), Page { s: &ctx.settings, languages: languages() }).await
}

/// Is this value one the form offers? Free texts always are.
fn allowed(key: &str, value: &str) -> bool {
    let one_of = |list: &[(i64, &str)]| value.parse().is_ok_and(|v: i64| list.iter().any(|(n, _)| *n == v));
    match key {
        "home_module" => false, // changed in Modules
        "site_name" | "anonymous" => !value.is_empty(),
        "site_url" => crate::blocks::web_url(value),
        "admin_email" | "notify_email" => crate::members::valid_email(value),
        "top" | "story_home" => one_of(COUNTS),
        "old_num" => one_of(OLD),
        "http_ref_max" => one_of(REFERERS),
        "min_pass" => one_of(PASSWORD),
        "moderate" => one_of(MODERATE),
        "censor_mode" => one_of(CENSOR),
        "comment_limit" => value.parse().is_ok_and(|v: i64| (100..=1_000_000).contains(&v)),
        "theme" => value == "DeepBlue",
        "language" => i18n::languages().iter().any(|l| l == value),
        _ => true,
    }
}

async fn save(SuperCtx(ctx): SuperCtx, form: Fields) -> Result {
    ctx.app.change_settings(|s| {
        for (key, value) in form.iter().filter(|(k, v)| allowed(k, v)) { s.set(key, value) }
    }).await?;
    go("/admin/preferences")
}
