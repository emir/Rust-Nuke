//! From what people type to HTML: BBCode, a few HTML tags, smilies, links, censored words.
use crate::i18n::t;
use regex::{Regex, RegexBuilder};
use std::sync::LazyLock;

pub struct Smiley { pub code: String, pub url: String, pub emotion: String }
pub struct Word { pattern: Regex, replacement: String }
impl Word {
    /// `*` stands for any letters.
    pub fn new(word: &str, replacement: &str) -> Option<Self> {
        let pattern = regex::escape(word.trim()).replace(r"\*", r"\w*");
        if pattern.is_empty() { return None }
        // \b only works next to letters: a word may also begin or end with something else.
        let edge = |c: Option<char>| if c.is_some_and(|c| c.is_alphanumeric() || c == '*') { r"\b" } else { "" };
        let word = word.trim();
        let pattern = format!("{}{pattern}{}", edge(word.chars().next()), edge(word.chars().last()));
        Some(Self { pattern: RegexBuilder::new(&pattern).case_insensitive(true).build().ok()?, replacement: replacement.to_owned() })
    }
    pub fn found(&self, text: &str) -> bool { self.pattern.is_match(text) }
}
pub fn censor(text: &str, words: &[Word]) -> String {
    words.iter().fold(text.to_owned(), |text, w| w.pattern.replace_all(&text, regex::NoExpand(&w.replacement)).into_owned())
}

pub fn esc(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

/// HTML tags an administrator can allow. They never have attributes.
pub const HTML_TAGS: [&str; 12] = ["b", "i", "u", "s", "em", "strong", "pre", "tt", "sub", "sup", "small", "blockquote"];

pub struct Format<'a> {
    /// The allowed HTML tags.
    pub html: Vec<&'static str>,
    pub bbcode: bool,
    pub smilies: &'a [Smiley],
}

struct Open { name: &'static str, at: usize, html: String, close: &'static str }
struct Writer<'a> { format: &'a Format<'a>, parts: Vec<String>, open: Vec<Open> }

/// Tags are only opened if they are also closed, in the right order; everything else is shown as typed.
pub fn render(text: &str, format: &Format) -> String {
    let mut w = Writer { format, parts: vec![], open: vec![] };
    let (mut done, mut at) = (0, 0); // text[done..at] is ordinary text
    let mut code_ends = true;
    while let Some(next) = text[at..].find(['[', '<']) {
        at += next;
        let rest = &text[at..];
        let Some((tag, value, len)) = tag(rest) else { at += 1; continue };
        let before = &text[done..at];
        let used = if rest.starts_with('<') {
            match format.html.iter().find(|n| **n == tag.trim_start_matches('/')) {
                Some(name) if value.is_none() => {
                    w.text(before);
                    if tag.starts_with('/') { w.close(html_name(name), &rest[..len]) } else {
                        w.start(html_name(name), &rest[..len], format!("<{name}>"), html_close(name));
                    }
                    len
                }
                _ => 0,
            }
        } else if !format.bbcode { 0 } else if tag == "code" && value.is_none() && code_ends {
            match find_close(rest, "[/code]") {
                Some(end) => {
                    w.text(before);
                    let inside = esc(rest[len..end].trim_matches('\n')).replace("  ", "&nbsp; ").replace('\t', "&nbsp; &nbsp; ").replace('\n', "<br>");
                    w.parts.push(format!("{}{}</td></tr></table>", box_head(&format!("{}:", t("Code")), "code"), inside));
                    end + "[/code]".len()
                }
                None => { code_ends = false; 0 }
            }
        } else { w.bbcode(before, &tag, value, rest, len) };
        if used == 0 { at += 1; } else { at += used; done = at; }
    }
    w.text(&text[done..]);
    w.parts.concat()
}

/// The start of a quote or of code.
fn box_head(title: &str, class: &str) -> String {
    format!("<table class=\"bbquote\"><tr><td><span class=\"genmed\"><b>{title}</b></span></td></tr><tr><td class=\"{class}\">")
}

/// Name, value and length of the tag at the start of the text.
fn tag(text: &str) -> Option<(String, Option<&str>, usize)> {
    let end = text.bytes().take(400).position(|b| b == if text.starts_with('<') { b'>' } else { b']' })?;
    let inside = &text[1..end];
    if inside.contains('\n') { return None }
    let (name, value) = match inside.split_once('=') { Some((n, v)) => (n, Some(v)), None => (inside, None) };
    (name.len() <= 11 && !name.is_empty()).then(|| (name.to_lowercase(), value, end + 1))
}
fn find_close(text: &str, tag: &str) -> Option<usize> {
    text.as_bytes().windows(tag.len()).position(|w| w.eq_ignore_ascii_case(tag.as_bytes()))
}

macro_rules! names { ($($n:literal)*) => {
    fn html_name(name: &str) -> &'static str { match name { $($n => concat!("<", $n),)* _ => "" } }
    fn html_close(name: &str) -> &'static str { match name { $($n => concat!("</", $n, ">"),)* _ => "" } }
} }
names!("b" "i" "u" "s" "em" "strong" "pre" "tt" "sub" "sup" "small" "blockquote");

/// An address fit for a link, or nothing.
fn link(url: &str) -> Option<String> {
    let url = url.trim().trim_matches('"');
    let url = if url.get(..4).is_some_and(|s| s.eq_ignore_ascii_case("www.")) { format!("http://{url}") } else { url.to_owned() };
    let low = url.to_lowercase();
    let ok = (low.starts_with("http://") || low.starts_with("https://")) && low.len() > 8 && !url.contains(|c: char| c.is_whitespace() || c.is_control());
    ok.then(|| esc(&url))
}
fn anchor(url: &str) -> String { format!("<a href=\"{url}\" target=\"_blank\" rel=\"nofollow noopener\" class=\"postlink\">") }

const DEEPEST: usize = 30;

impl Writer<'_> {
    fn start(&mut self, name: &'static str, typed: &str, html: String, close: &'static str) {
        self.parts.push(esc(typed));
        if self.open.len() < DEEPEST { self.open.push(Open { name, at: self.parts.len() - 1, html, close }) }
    }
    fn close(&mut self, name: &str, typed: &str) {
        match self.open.iter().rposition(|o| o.name == name) {
            Some(i) => {
                let o = self.open.swap_remove(i);
                self.open.truncate(i); // opened later and still open: shown as typed
                self.parts[o.at] = o.html;
                self.parts.push(o.close.into());
            }
            None => self.parts.push(esc(typed)),
        }
    }

    /// Handles one BBCode tag; returns how much of `rest` it used, 0 for "not a tag".
    fn bbcode(&mut self, before: &str, tag: &str, value: Option<&str>, rest: &str, len: usize) -> usize {
        let typed = &rest[..len];
        if let Some(name) = tag.strip_prefix('/') {
            let Some(name) = ["b", "i", "u", "color", "size", "quote", "list", "url"].into_iter().find(|n| *n == name) else { return 0 };
            self.text(before);
            self.close(name, typed);
            return len;
        }
        let style = |css: String| Some((format!("<span style=\"{css}\">"), "</span>"));
        let opened = match (tag, value) {
            ("b", None) => style("font-weight:bold".into()).map(|s| ("b", s)),
            ("i", None) => style("font-style:italic".into()).map(|s| ("i", s)),
            ("u", None) => style("text-decoration:underline".into()).map(|s| ("u", s)),
            ("color", Some(c)) if (1..=20).contains(&c.len()) && c.strip_prefix('#').unwrap_or(c).bytes().all(|b| b.is_ascii_alphanumeric()) =>
                style(format!("color:{c}")).map(|s| ("color", s)),
            ("size", Some(n)) if n.parse().is_ok_and(|n: u8| (1..=29).contains(&n)) => style(format!("font-size:{n}px;line-height:normal")).map(|s| ("size", s)),
            ("quote", name) => {
                let title = match name { Some(n) => t("{name} wrote:").replace("{name}", &esc(n.trim_matches('"'))), None => format!("{}:", t("Quote")) };
                Some(("quote", (box_head(&title, "quote"), "</td></tr></table>")))
            }
            ("list", None) => Some(("list", ("<ul>".into(), "</ul>"))),
            ("list", Some("" | "1")) => Some(("list", ("<ol type=\"1\">".into(), "</ol>"))),
            ("list", Some("a")) => Some(("list", ("<ol type=\"a\">".into(), "</ol>"))),
            ("url", Some(url)) if !self.in_link() => link(url).map(|url| ("url", (anchor(&url), "</a>"))),
            _ => None,
        };
        if let Some((name, (html, close))) = opened {
            self.text(before);
            self.start(name, typed, html, close);
            return len;
        }
        if tag == "*" && value.is_none() && let Some(i) = self.open.iter().rposition(|o| o.name == "list") {
            self.text(before);
            self.open.truncate(i + 1);
            self.parts.push("<li>".into());
            return len;
        }
        // The rest have no tags inside: [url]address[/url]
        let Some(name) = ["url", "img", "email"].into_iter().find(|n| *n == tag && value.is_none()) else { return 0 };
        let near = rest.char_indices().nth(1000).map_or(rest, |(i, _)| &rest[..i]);
        let Some(end) = find_close(near, &format!("[/{name}]")) else { return 0 };
        let inside = rest[len..end].trim();
        let html = match name {
            "img" => link(inside).filter(|_| !inside.contains(['?', '&'])).map(|url| format!("<img src=\"{url}\" alt=\"\" loading=\"lazy\" referrerpolicy=\"no-referrer\">")),
            _ if self.in_link() => None,
            "email" => crate::members::valid_email(inside).then(|| format!("<a href=\"mailto:{0}\">{0}</a>", esc(inside))),
            _ => link(inside).map(|url| format!("{}{}</a>", anchor(&url), esc(inside))),
        };
        let Some(html) = html else { return 0 };
        self.text(before);
        self.parts.push(html);
        end + name.len() + 3
    }
    fn in_link(&self) -> bool { self.open.iter().any(|o| o.name == "url") }

    /// Ordinary text: addresses become links.
    fn text(&mut self, text: &str) {
        static LINK: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r#"(?i)(?:\bhttps?://|\bwww\.)[^\s<>"\[\]]+|\b[a-z0-9._+-]+@[a-z0-9-]+(?:\.[a-z0-9-]+)+"#).expect("valid pattern")
        });
        if text.is_empty() { return }
        let mut out = String::new();
        let mut done = 0;
        if !self.in_link() {
            for m in LINK.find_iter(text) {
                let found = m.as_str().trim_end_matches(['.', ',', ';', ':', '!', '?', '\'', ')']);
                let html = if found.contains('/') || found.get(..4).is_some_and(|s| s.eq_ignore_ascii_case("www.")) {
                    link(found).map(|url| format!("{}{}</a>", anchor(&url), esc(found)))
                } else {
                    Some(format!("<a href=\"mailto:{0}\">{0}</a>", esc(found)))
                };
                let Some(html) = html else { continue };
                self.plain(&text[done..m.start()], &mut out);
                out += &html;
                done = m.start() + found.len();
            }
        }
        self.plain(&text[done..], &mut out);
        self.parts.push(out);
    }
    /// Smilies stand on their own, not inside words.
    fn plain(&self, text: &str, out: &mut String) {
        let (mut done, mut before, mut skip) = (0, None::<char>, 0);
        for (i, c) in text.char_indices() {
            if i >= skip && !before.is_some_and(char::is_alphanumeric) {
                let hit = self.format.smilies.iter().filter(|s| {
                    text[i..].starts_with(s.code.as_str()) && !text[i + s.code.len()..].starts_with(char::is_alphanumeric)
                }).max_by_key(|s| s.code.len());
                if let Some(s) = hit {
                    *out += &esc(&text[done..i]).replace('\n', "<br>\n");
                    *out += &format!("<img src=\"{}\" alt=\"{1}\" title=\"{1}\">", esc(&s.url), esc(&s.emotion));
                    skip = i + s.code.len();
                    done = skip;
                }
            }
            before = Some(c);
        }
        *out += &esc(&text[done..]).replace('\n', "<br>\n");
    }
}

/// The words only, for search results and mails.
pub fn plain(text: &str) -> String {
    static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\[/?(?:b|i|u|color|size|quote|code|list|url|img|email|\*)(?:=[^\]\n]*)?\]|</?[a-z]+>").expect("valid pattern"));
    TAG.replace_all(text, " ").into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn html(text: &str) -> String {
        let smilies = [(":)", "smile"), (":D", "grin"), ("8)", "cool")].map(|(c, n)| Smiley { code: c.into(), url: format!("/{n}.gif"), emotion: n.into() });
        render(text, &Format { html: vec!["b", "i", "u", "pre"], bbcode: true, smilies: &smilies })
    }

    #[test]
    fn tags() {
        assert_eq!(html("[b]a[/b]"), "<span style=\"font-weight:bold\">a</span>");
        assert_eq!(html("[b]a"), "[b]a");
        assert_eq!(html("[/b]a"), "[/b]a");
        assert_eq!(html("[b][i]a[/b][/i]"), "<span style=\"font-weight:bold\">[i]a</span>[/i]");
        assert_eq!(html("<b>a</b><u>"), "<b>a</b>&lt;u&gt;");
        assert_eq!(html("[color=red]a[/color][color=red;x:y]b[/color]"), "<span style=\"color:red\">a</span>[color=red;x:y]b[/color]");
        assert_eq!(html("[size=99]a[/size]"), "[size=99]a[/size]");
        assert_eq!(html("[list][*]a[*]b[/list]"), "<ul><li>a<li>b</ul>");
        assert_eq!(html("[*]a"), "[*]a");
        assert!(html("[quote=\"Neo\"]a[/quote]").contains("Neo wrote:</b>"));
        assert!(html("[code][b]x[/b] :)[/code]").contains("[b]x[/b] :)"));
        assert_eq!(html("[ü] [é=x] <"), "[ü] [é=x] &lt;");
    }

    #[test]
    fn links_and_smilies() {
        let a = |url: &str, text: &str| format!("<a href=\"{url}\" target=\"_blank\" rel=\"nofollow noopener\" class=\"postlink\">{text}</a>");
        assert_eq!(html("see http://a.de/x?b=1&c=2."), format!("see {}.", a("http://a.de/x?b=1&amp;c=2", "http://a.de/x?b=1&amp;c=2")));
        assert_eq!(html("[url=http://a.de]www.b.de[/url]"), a("http://a.de", "www.b.de"));
        assert_eq!(html("[url]www.b.de[/url]"), a("http://www.b.de", "www.b.de"));
        assert_eq!(html("a@b.de"), "<a href=\"mailto:a@b.de\">a@b.de</a>");
        assert!(html("[img]http://a.de/x.gif[/img]").starts_with("<img src=\"http://a.de/x.gif\""));
        assert_eq!(html("hi :) x:) 18) a\nb"), "hi <img src=\"/smile.gif\" alt=\"smile\" title=\"smile\"> x:) 18) a<br>\nb");
    }

    #[test]
    fn nothing_harmful_comes_out() {
        let tags = Regex::new(r#"<(/?)([a-z]+)((?: [a-z]+="[^"<>]*")*)>"#).unwrap();
        for bad in ["<script>alert(1)</script>", "<b onclick=x>a</b>", "[url=javascript:alert(1)]a[/url]", "[url]javascript:alert(1)[/url]", "[img]javascript:x[/img]",
            "[url=http://a\"onmouseover=\"x]a[/url]", "[img]http://a/\"onerror=\"x[/img]", "[quote=\"<script>\"]a[/quote]", "[color=\"red]a[/color]",
            "[url=http://a.de][url=http://b.de]x[/url][/url]", "[img]http://a.de/[url=http://b.de/onerror=x]c[/url].gif[/img]"] {
            let out = html(bad);
            let rest = tags.replace_all(&out, "");
            assert!(!rest.contains(['<', '>']), "{bad}: {out}");
            for t in tags.captures_iter(&out) {
                assert!(!t[3].contains("javascript:") && !t[3].contains(" on") && &t[2] != "script", "{bad}: {out}");
            }
        }
    }

    #[test]
    fn long_and_nasty() {
        let start = std::time::Instant::now();
        for text in ["[quote]", "[code]", "[url]", "[/b][b]", "[", "<b>", ":) ", "http://a "] { html(&text.repeat(60_000 / text.len())); }
        assert!(start.elapsed().as_secs() < 10);
        assert!(html(&"[quote]".repeat(500)).matches("<table").count() == 0);
    }

    #[test]
    fn words() {
        let words = [Word::new("darn*", "****").unwrap(), Word::new("*spam*", "$1").unwrap(), Word::new("a.b", "x").unwrap()];
        assert_eq!(censor("Darnit, no undarn nospamhere a.b acb", &words), "****, no undarn $1 x acb");
        assert!(Word::new(" ", "x").is_none());
        assert_eq!(plain("[b]a[/b] [url=http://x]c[/url]").trim(), "a   c");
    }
}
