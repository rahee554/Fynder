//! Web keyword searches: `keyword query` opens a URL built from a template. Only http and https
//! are ever produced. Owner: SF-12.

use crate::clean::{clean_text, folded, is_http_url, valid_keyword, MAX_URL_BYTES};
use serde::{Deserialize, Serialize};

/// Placeholder replaced by the percent-encoded query.
pub const QUERY_PLACEHOLDER: &str = "{query}";
const MAX_QUERY_CHARS: usize = 1024;

/// The host that an http(s) address leads to, to show where a keyword goes. Empty if there is none.
pub fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or("", |(_, rest)| rest);
    let authority = &rest[..rest.find(['/', '\\', '?', '#']).unwrap_or(rest.len())];
    // `https://google.com@evil.example` leads to evil.example.
    authority.rsplit('@').next().unwrap_or_default()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WebKeyword {
    pub keyword: String,
    pub name: String,
    /// Contains `{query}` exactly once. Empty for a plain link that only opens `home_url`.
    pub url_template: String,
    pub home_url: Option<String>,
    pub enabled: bool,
}

impl Default for WebKeyword {
    fn default() -> Self {
        WebKeyword {
            keyword: String::new(),
            name: String::new(),
            url_template: String::new(),
            home_url: None,
            enabled: true,
        }
    }
}

impl WebKeyword {
    /// True when the entry can produce a URL. Invalid entries are dropped by settings validation.
    pub fn is_usable(&self) -> bool {
        let template_ok = if self.url_template.is_empty() {
            false
        } else {
            is_http_url(&self.url_template) && self.url_template.matches(QUERY_PLACEHOLDER).count() == 1
        };
        let home_ok = self.home_url.as_deref().is_some_and(is_http_url);
        valid_keyword(self.keyword.trim()) && (template_ok || (self.url_template.is_empty() && home_ok))
    }

    /// Cleans the entry in place and returns false when it can not be used.
    pub(crate) fn sanitize(&mut self) -> bool {
        self.keyword = self.keyword.trim().to_string();
        self.name = clean_text(&self.name, 100).unwrap_or_else(|| self.keyword.clone());
        self.url_template = self.url_template.trim().to_string();
        self.home_url =
            self.home_url.as_deref().map(str::trim).filter(|u| is_http_url(u)).map(str::to_string);
        self.is_usable()
    }
}

/// Built-in keywords. Chat assistants are plain links without a query.
pub fn default_keywords() -> Vec<WebKeyword> {
    const TABLE: &[(&str, &str, &str, &str)] = &[
        ("g", "Google", "https://www.google.com/search?q={query}", "https://www.google.com"),
        ("bing", "Bing", "https://www.bing.com/search?q={query}", "https://www.bing.com"),
        ("ddg", "DuckDuckGo", "https://duckduckgo.com/?q={query}", "https://duckduckgo.com"),
        (
            "wiki",
            "Wikipedia",
            "https://en.wikipedia.org/w/index.php?search={query}",
            "https://en.wikipedia.org",
        ),
        ("so", "Stack Overflow", "https://stackoverflow.com/search?q={query}", "https://stackoverflow.com"),
        ("gh", "GitHub", "https://github.com/search?q={query}", "https://github.com"),
        ("yt", "YouTube", "https://www.youtube.com/results?search_query={query}", "https://www.youtube.com"),
        ("maps", "Google Maps", "https://www.google.com/maps/search/{query}", "https://maps.google.com"),
        ("amazon", "Amazon", "https://www.amazon.com/s?k={query}", "https://www.amazon.com"),
        ("ebay", "eBay", "https://www.ebay.com/sch/i.html?_nkw={query}", "https://www.ebay.com"),
        ("imdb", "IMDb", "https://www.imdb.com/find/?q={query}", "https://www.imdb.com"),
        ("x", "X", "https://x.com/search?q={query}", "https://x.com"),
        ("gmail", "Gmail", "https://mail.google.com/mail/u/0/#search/{query}", "https://mail.google.com"),
        ("fb", "Facebook", "https://www.facebook.com/search/top/?q={query}", "https://www.facebook.com"),
        ("b", "Baidu", "https://www.baidu.com/s?wd={query}", "https://www.baidu.com"),
        ("yandex", "Yandex", "https://yandex.com/search/?text={query}", "https://yandex.com"),
        ("chatgpt", "ChatGPT", "", "https://chatgpt.com"),
        ("claude", "Claude", "", "https://claude.ai"),
    ];
    TABLE
        .iter()
        .map(|(keyword, name, template, home)| WebKeyword {
            keyword: (*keyword).to_string(),
            name: (*name).to_string(),
            url_template: (*template).to_string(),
            home_url: Some((*home).to_string()),
            enabled: true,
        })
        .collect()
}

/// A URL to open, with a title for the result row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebHit {
    pub title: String,
    pub url: String,
}

/// Resolves `keyword query` (or a bare plain-link keyword) against enabled keywords.
pub fn resolve(input: &str, keywords: &[WebKeyword]) -> Option<WebHit> {
    let trimmed = input.trim();
    let (word, rest) = match trimmed.find(char::is_whitespace) {
        Some(i) => (&trimmed[..i], trimmed[i..].trim()),
        None => (trimmed, ""),
    };
    let word = folded(word);
    if word.is_empty() {
        return None;
    }
    let entry = keywords.iter().find(|k| k.enabled && folded(&k.keyword) == word && k.is_usable())?;
    if !rest.is_empty() {
        if entry.url_template.is_empty() || rest.chars().count() > MAX_QUERY_CHARS {
            return None;
        }
        let url = fill_template(&entry.url_template, rest);
        return (url.len() <= MAX_URL_BYTES && is_http_url(&url))
            .then(|| WebHit { title: format!("{}: {}", entry.name, rest), url });
    }
    if entry.url_template.is_empty() {
        let home = entry.home_url.as_deref()?;
        return Some(WebHit { title: entry.name.clone(), url: home.to_string() });
    }
    None
}

/// Replaces the placeholder with the encoded query. Other text of the template is kept.
pub fn fill_template(template: &str, query: &str) -> String {
    template.replace(QUERY_PLACEHOLDER, &encode_query(query))
}

/// Percent-encodes UTF-8 bytes. Only RFC 3986 unreserved characters pass; a space becomes `%20`
/// so that `+` is never ambiguous.
pub fn encode_query(query: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(query.len());
    for &byte in query.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push(HEX[usize::from(byte >> 4)] as char);
            out.push(HEX[usize::from(byte & 0x0F)] as char);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defaults() -> Vec<WebKeyword> {
        default_keywords()
    }

    #[test]
    fn host_is_where_the_address_leads() {
        for (url, expected) in [
            ("https://www.google.com/search?q={query}", "www.google.com"),
            ("https://google.com@evil.example/?q=a@b", "evil.example"),
            ("https://evil.example?x=https://google.com/", "evil.example"),
            ("http://localhost:8080", "localhost:8080"),
            ("nothing", ""),
        ] {
            assert_eq!(host(url), expected);
        }
    }

    #[test]
    fn defaults_are_all_usable_and_unique() {
        let list = defaults();
        assert_eq!(list.len(), 18);
        assert!(list.iter().all(WebKeyword::is_usable));
        let mut kws: Vec<String> = list.iter().map(|k| folded(&k.keyword)).collect();
        kws.sort();
        kws.dedup();
        assert_eq!(kws.len(), 18);
    }

    #[test]
    fn encodes_reserved_characters() {
        assert_eq!(encode_query("a&b#c?d+e%f"), "a%26b%23c%3Fd%2Be%25f");
        assert_eq!(encode_query("a b/c=d"), "a%20b%2Fc%3Dd");
        assert_eq!(encode_query("A-z._~9"), "A-z._~9");
    }

    #[test]
    fn encodes_unicode_as_utf8() {
        assert_eq!(encode_query("ü 漢"), "%C3%BC%20%E6%BC%A2");
        assert_eq!(encode_query("😀"), "%F0%9F%98%80");
        assert_eq!(encode_query("\n\t"), "%0A%09");
    }

    #[test]
    fn resolves_keyword_and_query() {
        let hit = resolve("g rust & c++ #1?", &defaults()).unwrap();
        assert_eq!(hit.url, "https://www.google.com/search?q=rust%20%26%20c%2B%2B%20%231%3F");
        assert_eq!(hit.title, "Google: rust & c++ #1?");
        let hit = resolve("YT  café", &defaults()).unwrap();
        assert_eq!(hit.url, "https://www.youtube.com/results?search_query=caf%C3%A9");
    }

    #[test]
    fn plain_links_open_home_only_without_query() {
        let hit = resolve("chatgpt", &defaults()).unwrap();
        assert_eq!(hit.url, "https://chatgpt.com");
        assert!(resolve("chatgpt hello", &defaults()).is_none());
        assert!(resolve("g", &defaults()).is_none(), "query keywords need a query");
    }

    #[test]
    fn rejects_non_http_templates_and_bad_placeholders() {
        let bad = [
            WebKeyword {
                keyword: "js".into(),
                url_template: "javascript:{query}".into(),
                ..Default::default()
            },
            WebKeyword {
                keyword: "file".into(),
                url_template: "file:///C:/{query}".into(),
                ..Default::default()
            },
            WebKeyword {
                keyword: "two".into(),
                url_template: "https://x.com/{query}/{query}".into(),
                ..Default::default()
            },
            WebKeyword {
                keyword: "none".into(),
                url_template: "https://x.com/".into(),
                ..Default::default()
            },
            WebKeyword {
                keyword: "bad home".into(),
                url_template: String::new(),
                home_url: Some("ftp://x".into()),
                ..Default::default()
            },
            WebKeyword {
                keyword: "empty".into(),
                url_template: String::new(),
                home_url: None,
                ..Default::default()
            },
        ];
        for k in &bad {
            assert!(!k.is_usable(), "{k:?}");
        }
        assert!(resolve("js alert", &bad).is_none());
        assert!(resolve("file x", &bad).is_none());
        assert!(resolve("two a", &bad).is_none());
    }

    #[test]
    fn disabled_and_unknown_keywords_do_not_resolve() {
        let mut list = defaults();
        list[0].enabled = false;
        assert!(resolve("g rust", &list).is_none());
        assert!(resolve("nosuch rust", &list).is_none());
        assert!(resolve("   ", &list).is_none());
    }

    #[test]
    fn hostile_query_is_fully_encoded() {
        let list = defaults();
        let q = "\"><script>&amp;'\u{0}";
        let hit = resolve(&format!("g {q}"), &list).unwrap();
        assert!(hit.url.starts_with("https://www.google.com/search?q="));
        assert!(!hit.url.contains(['"', '<', '>', ' ', '\'', '\u{0}']));
        let too_long = "x".repeat(MAX_QUERY_CHARS + 1);
        assert!(resolve(&format!("g {too_long}"), &list).is_none());
    }

    #[test]
    fn sanitize_trims_and_drops_bad_home() {
        let mut k = WebKeyword {
            keyword: "  Gx ".into(),
            name: "  ".into(),
            url_template: " https://x.example/?q={query} ".into(),
            home_url: Some("javascript:1".into()),
            enabled: true,
        };
        assert!(k.sanitize());
        assert_eq!(k.keyword, "Gx");
        assert_eq!(k.name, "Gx");
        assert_eq!(k.url_template, "https://x.example/?q={query}");
        assert_eq!(k.home_url, None);
    }
}
