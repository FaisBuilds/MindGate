//! Block-list matching. Pure, testable, I/O-free logic — moved out of
//! `proxy.rs` so the proxy only *transports* and this module *decides*.
//! Everything here works on the daemon's [`crate::config::Blocklist`].

use crate::config::Blocklist;

/// Lowercases a host, strips any `:port` and IPv6 brackets.
pub fn normalize_host(host: &str) -> String {
    host.split_once(':')
        .map(|(host, _)| host)
        .unwrap_or(host)
        .trim_matches(['[', ']'])
        .to_ascii_lowercase()
}

/// Normalizes a URL/path to a comparable form: strips the scheme, the
/// host portion, and query/fragment, producing a `"/path"` string.
pub fn normalize_path(path: &str) -> String {
    let path = path.trim();
    let path = path.strip_prefix("http://").unwrap_or(path);
    let path = path.strip_prefix("https://").unwrap_or(path);
    let path = path.split(['?', '#']).next().unwrap_or(path);
    let path = path
        .split_once('/')
        .map(|(_, remainder)| format!("/{remainder}"))
        .unwrap_or_else(|| "/".to_string());
    path.to_ascii_lowercase()
}

pub fn host_is_blocked(host: &str, rules: &Blocklist) -> bool {
    let host = normalize_host(host);
    rules.domains.iter().any(|rule| {
        let rule = rule.trim_matches('/').to_ascii_lowercase();
        !rule.is_empty() && (host == rule || host.ends_with(&format!(".{rule}")))
    })
}

pub fn path_is_blocked(url: &str, rules: &Blocklist) -> bool {
    let path = normalize_path(url);
    rules.paths.iter().any(|rule| {
        let rule = rule.trim_matches('/').to_ascii_lowercase();
        if rule.is_empty() {
            return false;
        }
        let prefixed = format!("/{rule}");
        path == prefixed || path.starts_with(&format!("{prefixed}/"))
    })
}

pub fn keyword_is_blocked(url: &str, rules: &Blocklist) -> bool {
    let url = url.to_ascii_lowercase();
    rules.keywords.iter().any(|rule| {
        let rule = rule.to_ascii_lowercase();
        !rule.is_empty() && url.contains(&rule)
    })
}

pub fn subreddit_is_blocked(url: &str, rules: &Blocklist) -> bool {
    let url = url.to_ascii_lowercase();
    rules.subreddits.iter().any(|rule| {
        let rule = rule
            .trim_matches('/')
            .trim_start_matches("r/")
            .to_ascii_lowercase();
        !rule.is_empty()
            && (url.contains(&format!("/r/{rule}")) || url.contains(&format!("r/{rule}")))
    })
}

/// Extracts the host from the first line of an HTTP request (or CONNECT).
pub fn request_host(request: &str) -> Option<String> {
    let first_line = request.lines().next()?;
    let mut parts = first_line.split_whitespace();
    let method = parts.next()?;
    let target = parts.next()?;
    if method.eq_ignore_ascii_case("CONNECT") {
        return Some(target.to_string());
    }
    request
        .lines()
        .find_map(|line| line.strip_prefix("Host:").or_else(|| line.strip_prefix("host:")))
        .map(|host| host.trim().to_string())
}

/// Builds the effective request URL for matching: for CONNECT it's just the
/// host; for absolute-form requests it's the URL itself; for origin-form it
/// is reconstructed from the Host header.
pub fn request_url(request: &str, host_hint: &str) -> String {
    let first_line = request.lines().next().unwrap_or_default();
    let mut parts = first_line.split_whitespace();
    let method = parts.next().unwrap_or_default();
    let target = parts.next().unwrap_or_default();

    if method.eq_ignore_ascii_case("CONNECT") {
        return host_hint.to_string();
    }

    if target.starts_with("http://") || target.starts_with("https://") {
        return target.to_string();
    }

    let host = request_host(request).unwrap_or_else(|| host_hint.to_string());
    if target.starts_with('/') || target.is_empty() {
        format!("http://{host}{target}")
    } else {
        format!("http://{host}/{target}")
    }
}

/// The single block decision used by the proxy: does this request match any
/// rule? Called only while a lock is active.
pub fn request_is_blocked(request: &str, host: &str, rules: &Blocklist) -> bool {
    let url = request_url(request, host);
    host_is_blocked(host, rules)
        || path_is_blocked(&url, rules)
        || keyword_is_blocked(&url, rules)
        || subreddit_is_blocked(&url, rules)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_domains_and_subdomains() {
        let rules = Blocklist {
            domains: vec!["example.com".to_string()],
            ..Default::default()
        };
        assert!(host_is_blocked("example.com:443", &rules));
        assert!(host_is_blocked("www.example.com", &rules));
        assert!(!host_is_blocked("notexample.com", &rules));
    }

    #[test]
    fn reads_connect_host() {
        assert_eq!(
            request_host("CONNECT example.com:443 HTTP/1.1\r\n\r\n"),
            Some("example.com:443".into())
        );
    }

    #[test]
    fn matches_path_keyword_and_subreddit_rules() {
        let rules = Blocklist {
            domains: vec!["reddit.com".to_string()],
            paths: vec!["/search".to_string()],
            keywords: vec!["facebook".to_string()],
            subreddits: vec!["askscience".to_string()],
        };

        assert!(path_is_blocked("http://example.com/search?q=test", &rules));
        assert!(keyword_is_blocked("https://example.com/search?query=facebook", &rules));
        assert!(subreddit_is_blocked("http://reddit.com/r/askscience/new", &rules));

        let request = "GET http://reddit.com/r/askscience/new HTTP/1.1\r\nHost: reddit.com\r\n\r\n";
        assert!(request_is_blocked(request, "reddit.com", &rules));
    }

    #[test]
    fn empty_rules_block_nothing() {
        let rules = Blocklist::default();
        assert!(!host_is_blocked("example.com", &rules));
        assert!(!path_is_blocked("http://example.com/search", &rules));
        assert!(!request_is_blocked(
            "GET http://example.com/ HTTP/1.1\r\n\r\n",
            "example.com",
            &rules
        ));
    }
}