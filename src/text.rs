//! What people write, and how dates are shown.
use crate::{i18n::t, settings::Settings};
use jiff::{Timestamp, civil::{Date, DateTime}, tz::TimeZone};

/// How the writer meant the text: HTML tags shown as they are, HTML only, or plain text with a few tags.
pub const FORMATS: &[(&str, &str)] = &[("exttrans", "Extrans (html tags to text)"), ("html", "HTML Formated"), ("plaintext", "Plain Old Text")];
pub const ALLOWED: &str = "<b> <i> <a> <em> <br> <strong> <blockquote> <tt> <li> <ol> <ul>";
const LONGEST: usize = 65_000;

/// Text ready to be stored. `members::clean_html` still has to be used when it is shown.
pub fn prepare(site: &Settings, text: &str, format: &str) -> String {
    let text = censor(site, &crate::members::cut(text.trim(), LONGEST).replace("\r\n", "\n"));
    match format {
        "exttrans" => text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;"),
        "html" => text.replace('\n', " "),
        _ => text,
    }
}

/// A text with several pages; administrators separate them with this mark.
pub fn page_of(text: &str, page: i64) -> (&str, i64, i64) {
    let parts: Vec<&str> = text.split("<!--pagebreak-->").collect();
    let pages = parts.len() as i64;
    let page = page.clamp(1, pages);
    (parts[page as usize - 1], page, pages)
}
/// What titles can start with, in two rows.
pub fn letters(first_row: usize) -> [Vec<char>; 2] {
    let all: Vec<char> = ('A'..='Z').chain('1'..='9').chain(['0']).collect();
    [all[..first_row].to_vec(), all[first_row..].to_vec()]
}
/// A date as administrators type it.
pub fn read_date(text: &str) -> Option<i64> {
    seconds(Date::strptime("%Y-%m-%d", text.trim()).ok()?.at(0, 0, 0, 0))
}
fn seconds(date: DateTime) -> Option<i64> { Some(TimeZone::UTC.to_timestamp(date).ok()?.as_second()) }
/// The first second of a day, if there is such a day.
pub fn midnight(year: i64, month: i64, day: i64) -> Option<i64> {
    seconds(Date::new(year.try_into().ok()?, month.try_into().ok()?, day.try_into().ok()?).ok()?.at(0, 0, 0, 0))
}

/// The words PHP-Nuke masked.
const CENSORED: [&str; 14] =
    ["motherfucker", "fucker", "fucking", "fuking", "fuck", "fuk", "cunt", "pussy", "cock", "c0ck", "cum", "twat", "clit", "bitch"];

pub fn censor(site: &Settings, text: &str) -> String {
    if site.censor_mode == 0 { return text.to_owned() }
    let mut out = String::with_capacity(text.len());
    let (mut rest, mut inside) = (text, false); // inside: the character before `rest` belongs to a word
    while let Some(c) = rest.chars().next() {
        let hit = CENSORED.iter().find(|w| {
            rest.get(..w.len()).is_some_and(|r| r.eq_ignore_ascii_case(w)) && match site.censor_mode {
                1 => !inside && !rest[w.len()..].starts_with(char::is_alphanumeric),
                2 => !inside,
                _ => true,
            }
        });
        let len = match hit {
            Some(word) => { out.push_str(&site.censor_replace); word.len() }
            None => { out.push(c); c.len_utf8() }
        };
        inside = hit.is_some() || c.is_alphanumeric();
        rest = &rest[len..];
    }
    out
}

/// Date and time in UTC.
pub fn date(time: i64) -> DateTime { TimeZone::UTC.to_datetime(Timestamp::from_second(time).unwrap_or(Timestamp::UNIX_EPOCH)) }
fn named(time: i64, name: &str) -> String { t(&date(time).strftime(name).to_string()) }

/// "Thursday, May 22 @ 14:05:12 UTC"
pub fn long_date(time: i64) -> String {
    format!("{}, {} {}", named(time, "%A"), named(time, "%B"), date(time).strftime("%d @ %H:%M:%S UTC"))
}
/// "Tuesday, March 04"
pub fn day(time: i64) -> String { format!("{}, {} {}", named(time, "%A"), named(time, "%B"), date(time).strftime("%d")) }
/// "December 28, 2003"
pub fn plain_date(time: i64) -> String { format!("{} {}", named(time, "%B"), date(time).strftime("%d, %Y")) }
/// Makes every place where a word appears bold, but never inside a tag or a character like `&amp;`.
pub fn highlight(html: &str, word: &str) -> String {
    let word = word.trim().replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    if word.is_empty() { return html.to_owned() }
    let find = regex::Regex::new(&format!("(?i)<[^>]*>|({})|&#?[a-z0-9]+;", regex::escape(&word))).expect("escaped");
    find.replace_all(html, |c: &regex::Captures| match c.get(1) { Some(w) => format!("<b>{}</b>", w.as_str()), None => c[0].to_owned() }).into_owned()
}
/// For LIKE … ESCAPE '\\': contains this text.
pub fn contains(text: &str) -> String { format!("%{}%", text.replace('\\', r"\\").replace('%', r"\%").replace('_', r"\_")) }
/// Any other format, for digits only.
pub fn short_date(time: i64, format: &str) -> String { date(time).strftime(format).to_string() }
pub fn month_name(month: i64) -> String {
    midnight(2000, month, 1).map_or(String::new(), |d| named(d, "%B"))
}

/// The format of PHP's date(), which members can choose for the forums. `zone`: hours from GMT.
pub fn php_date(time: i64, format: &str, zone: i64) -> String {
    let d = date(time + zone * 3600);
    let mut out = String::new();
    let mut letters = format.chars();
    while let Some(c) = letters.next() {
        let code = match c {
            'd' => "%d", 'j' => "%-d", 'm' => "%m", 'n' => "%-m", 'Y' => "%Y", 'y' => "%y", 'H' => "%H", 'G' => "%-H", 'h' => "%I", 'g' => "%-I",
            'i' => "%M", 's' => "%S", 'a' => "%P", 'A' => "%p", 'z' => "%-j", 'w' => "%w",
            'D' => "%a", 'l' => "%A", 'M' => "%b", 'F' => "%B",
            'S' => { out += match d.strftime("%-d").to_string().as_str() { "1" | "21" | "31" => "st", "2" | "22" => "nd", "3" | "23" => "rd", _ => "th" }; continue }
            '\\' => { out.extend(letters.next()); continue }
            _ => { out.push(c); continue }
        };
        let text = d.strftime(code).to_string();
        out += &if matches!(c, 'D' | 'l' | 'M' | 'F') { t(&text) } else { text };
    }
    out
}

/// An average as PHP-Nuke showed it: "4.25", "3.5", "5".
pub fn average(value: Option<f64>) -> String {
    let text = format!("{:.2}", (value.unwrap_or(0.0) * 100.0).floor() / 100.0);
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn censoring() {
        let mut site = Settings::default();
        let run = |site: &Settings| censor(site, "Fuck! cocktail çbitch bitchy");
        assert_eq!(run(&site), "*****! cocktail çbitch bitchy");
        site.censor_mode = 2;
        assert_eq!(run(&site), "*****! *****tail çbitch *****y");
        site.censor_mode = 3;
        assert_eq!(run(&site), "*****! *****tail ç***** *****y");
        site.censor_mode = 0;
        assert_eq!(run(&site), "Fuck! cocktail çbitch bitchy");
    }

    #[test]
    fn formats() {
        let site = Settings::default();
        assert_eq!(prepare(&site, "a <b>\nb", "exttrans"), "a &lt;b&gt;\nb");
        assert_eq!(prepare(&site, "a\r\nb", "html"), "a b");
        assert_eq!(prepare(&site, " a\r\nb ", "plaintext"), "a\nb");
    }

    #[test]
    fn dates_and_averages() {
        assert_eq!(long_date(1_053_612_312), "Thursday, May 22 @ 14:05:12 UTC");
        assert_eq!(php_date(1_053_612_312, "D M d, Y g:i a", 0), "Thu May 22, 2003 2:05 pm");
        assert_eq!(php_date(1_053_612_312, r"jS \d H:i", 10), "23rd d 00:05");
        assert_eq!([Some(4.259), Some(3.5), Some(5.0), None].map(average), ["4.25", "3.5", "5", "0"]);
    }
}
