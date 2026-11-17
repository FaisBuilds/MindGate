//! mindgate-common
//!
//! Shared types used by the CLI, daemon, and browser extension.
//! This crate defines the IPC protocol and socket framing.
//! It deliberately knows nothing about blocking rules.

use serde::{Deserialize, Serialize};
use std::env;
use std::path::PathBuf;
use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};

/// The daemon needs enough time to distinguish a real extension outage from
/// transient browser and session activity.
pub const MIN_LOCK_DURATION_MS: u64 = 15 * 60 * 1000;

pub const MIN_LOCK_DURATION_MESSAGE: &str =
    "MindGate can't reliably enforce locks under 15 minutes; use a longer duration.";

/// Returns whether a newly-created finite lock meets the minimum duration.
pub fn lock_duration_is_valid(unlock_at: Option<u64>, now_ms: u64) -> bool {
    unlock_at.is_none()
        || unlock_at.is_some_and(|at| at >= now_ms.saturating_add(MIN_LOCK_DURATION_MS))
}

/// Represents the current lock state of the extension.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LockState {
    pub locked: bool,
    /// Milliseconds since epoch. None means locked forever.
    pub unlock_at: Option<u64>,
}

/// Requests sent to the daemon via the Unix domain socket.
/// Note: `content = "args"` was removed to allow the browser extension
/// to send a flat JSON object: { "cmd": "ExtensionHeartbeat", "lockState": ... }
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd")]
pub enum Request {
    /// Simple connectivity check from CLI.
    Ping,
    /// Request daemon version info.
    Version,
    /// Sent by the browser extension to prove it is alive.
    ExtensionHeartbeat {
        #[serde(default, rename = "lockState")]
        lock_state: Option<LockState>,
    },
    /// Request current daemon and extension status (for `mindgate status`/`doctor`).
    Status,
    /// Create the root-owned v2 timed lock.
    V2StartLock { unlock_at_ms: u64 },
    /// Add a rule to the root-owned v2 blocklist.
    V2AddRule { rule: Rule },
    /// Remove a rule from the v2 blocklist while unlocked.
    V2RemoveRule { rule: Rule },
    /// Return the root-owned v2 blocklist.
    V2Blocklist,
    /// Instruct the daemon to shut down gracefully (for `mindgate stop`).
    Shutdown,
}

/// Status information returned by the daemon.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatusInfo {
    pub daemon_running: bool,
    pub extension_connected: bool,
    #[serde(default)]
    pub lock_state: Option<LockState>,
    #[serde(default)]
    pub v2_lock_state: Option<V2LockState>,
    #[serde(default)]
    pub v2_enforcement_status: Option<V2EnforcementStatus>,
}

/// Responses sent from the daemon to the CLI or extension.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "result", content = "data")]
pub enum Response {
    Ok,
    Pong,
    Version { daemon: String, protocol: u16 },
    Status(StatusInfo),
    V2Blocklist { rules: Vec<Rule> },
    Error { message: String },
}

/// Returns the path to the Unix domain socket.
/// Can be overridden via the `MINDGATE_SOCKET` environment variable,
/// which is useful for testing or non-standard installations.
pub fn socket_path() -> PathBuf {
    if let Ok(path) = env::var("MINDGATE_SOCKET") {
        return PathBuf::from(path);
    }
    // Default path for a root/systemd-managed daemon
    PathBuf::from("/run/mindgate/mindgate.sock")
}

/// Shared test vectors for the v2 matcher.
/// The file intentionally lives at the repo root so both the Rust code and the
/// browser extension can load the same cases without drift.
pub fn matching_cases() -> serde_json::Value {
    serde_json::from_str(include_str!("../../matching.json")).expect("matching.json is valid JSON")
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RuleKind {
    Domain,
    Keyword,
    Path,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct V2LockState {
    pub locked: bool,
    pub unlock_at_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum DnsEnforcementMode {
    #[default]
    Inactive,
    Primary,
    StaticFallback,
    FailOpen,
    Unavailable,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct V2EnforcementStatus {
    pub active_lock: bool,
    pub dns_mode: DnsEnforcementMode,
    pub firewall_active: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Rule {
    pub kind: RuleKind,
    pub value: String,
}

impl Rule {
    pub fn detect(thing: &str) -> Self {
        let trimmed = thing.trim();
        if trimmed.is_empty() {
            return Self {
                kind: RuleKind::Keyword,
                value: String::new(),
            };
        }

        if trimmed
            .get(..2)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("r/"))
        {
            return Self::detect_as(thing, RuleKind::Path);
        }

        let lower = trimmed.to_ascii_lowercase();
        let looks_like_path =
            lower.contains('/') || lower.starts_with("http://") || lower.starts_with("https://");
        if looks_like_path {
            return Self::detect_as(thing, RuleKind::Path);
        }

        if lower.contains('.') && !trimmed.contains(char::is_whitespace) && !lower.contains('/') {
            return Self::detect_as(thing, RuleKind::Domain);
        }

        Self::detect_as(thing, RuleKind::Keyword)
    }

    pub fn detect_as(thing: &str, kind: RuleKind) -> Self {
        let trimmed = thing.trim();
        let value = match &kind {
            RuleKind::Domain => canonicalize_domain(trimmed),
            RuleKind::Keyword => normalize_text(trimmed),
            RuleKind::Path => {
                let path_rule = if trimmed
                    .get(..2)
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case("r/"))
                {
                    format!("reddit.com/{trimmed}")
                } else {
                    trimmed.to_string()
                };
                canonicalize_path_rule(&path_rule)
            }
        };
        Self { kind, value }
    }
}

pub fn default_blocklist_path() -> PathBuf {
    if let Ok(path) = env::var("MINDGATE_BLOCKLIST") {
        return PathBuf::from(path);
    }

    PathBuf::from("/var/lib/mindgate/blocklist.json")
}

pub fn load_blocklist() -> anyhow::Result<Vec<Rule>> {
    let path = default_blocklist_path();
    if !path.exists() {
        return Ok(Vec::new());
    }
    let bytes = std::fs::read(&path)?;
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    let rules: Vec<Rule> = serde_json::from_slice(&bytes)?;
    Ok(rules)
}

pub fn save_blocklist(rules: &[Rule]) -> anyhow::Result<()> {
    let path = default_blocklist_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    write_root_state(path, &serde_json::to_vec_pretty(rules)?)?;
    Ok(())
}

pub fn v2_lock_path() -> PathBuf {
    if let Ok(path) = env::var("MINDGATE_V2_LOCK") {
        return PathBuf::from(path);
    }
    PathBuf::from("/var/lib/mindgate/v2-lock.json")
}

pub fn save_v2_lock(unlock_at_ms: u64) -> anyhow::Result<()> {
    let path = v2_lock_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let state = V2LockState {
        locked: true,
        unlock_at_ms: Some(unlock_at_ms),
    };
    write_root_state(path, &serde_json::to_vec_pretty(&state)?)?;
    Ok(())
}

pub fn read_v2_lock_state() -> anyhow::Result<Option<V2LockState>> {
    let path = v2_lock_path();
    if !path.exists() {
        return Ok(None);
    }

    let bytes = std::fs::read(path)?;
    if bytes.is_empty() {
        return Ok(None);
    }

    let state: V2LockState = serde_json::from_slice(&bytes)?;
    Ok(Some(state))
}

pub fn clear_v2_lock() -> anyhow::Result<()> {
    let path = v2_lock_path();
    if path.exists() {
        std::fs::remove_file(path)?;
    }
    Ok(())
}

pub fn read_v2_lock() -> anyhow::Result<Option<serde_json::Value>> {
    let path = v2_lock_path();
    if !path.exists() {
        return Ok(None);
    }
    let bytes = std::fs::read(path)?;
    if bytes.is_empty() {
        return Ok(None);
    }
    Ok(Some(serde_json::from_slice(&bytes)?))
}

fn write_root_state(path: PathBuf, bytes: &[u8]) -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
        if parent == std::path::Path::new("/var/lib/mindgate") {
            std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o755))?;
        }
    }

    let temp_path = path.with_extension("tmp");
    std::fs::write(&temp_path, bytes)?;
    std::fs::set_permissions(&temp_path, std::fs::Permissions::from_mode(0o644))?;
    std::fs::rename(temp_path, path)?;
    Ok(())
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock is before Unix epoch")
        .as_millis() as u64
}

/// Normalize a rule or URL into the canonical token stream used by ~all matchers.
/// This matches v2 scope: lowercase, repeated URL-decoding, accent stripping,
/// separators collapsed to a single token boundary, and punctuation treated as a
/// separator.
pub fn normalize_text(value: &str) -> String {
    let mut decoded = value.to_string();
    for _ in 0..4 {
        let next = decode_percent_chunks(&decoded);
        if next == decoded {
            break;
        }
        decoded = next;
    }

    let decomposed = decoded
        .to_lowercase()
        .nfd()
        .filter(|ch| !is_combining_mark(*ch))
        .collect::<String>();

    let mut out = String::new();
    for ch in decomposed.chars() {
        let is_separator = matches!(
            ch,
            '-' | '_'
                | '.'
                | '+'
                | '%'
                | '/'
                | '?'
                | '='
                | '&'
                | '#'
                | ':'
                | ';'
                | ' '
                | '\t'
                | '\n'
                | '\r'
        );
        if is_separator {
            if !out.ends_with(' ') {
                out.push(' ');
            }
        } else if ch.is_ascii_alphanumeric() || ch.is_alphanumeric() {
            out.push(ch);
        } else if !out.ends_with(' ') {
            out.push(' ');
        }
    }

    let parts = out
        .split_whitespace()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>();
    parts.join(" ")
}

/// Common domain matching logic used by the v2 matcher.
/// A domain rule like `example.com` also matches subdomains such as `a.example.com`.
pub fn domain_matches(rule: &str, host: &str) -> bool {
    let rule_normalized = normalize_text(rule);
    let host_normalized = normalize_text(host);

    let rule_tokens = rule_normalized
        .split_whitespace()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>();
    let host_tokens = host_normalized
        .split_whitespace()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>();

    if rule_tokens.is_empty() || host_tokens.is_empty() {
        return false;
    }

    let min_len = rule_tokens.len();
    if host_tokens.len() < min_len {
        return false;
    }

    host_tokens
        .windows(min_len)
        .any(|window| window == rule_tokens)
}

/// Whole-word-wide keyword matching by default; substring mode is opt-in for the
/// future v2 CLI, but this helper keeps the core logic explicit and testable.
pub fn keyword_matches(keyword: &str, text: &str, substring: bool) -> bool {
    let normalized_keyword = normalize_text(keyword);
    if normalized_keyword.is_empty() {
        return false;
    }

    let normalized_text = normalize_text(text);
    let tokens = normalized_text
        .split_whitespace()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>();
    if tokens.is_empty() {
        return false;
    }

    if substring {
        return tokens
            .iter()
            .any(|token| token.contains(&normalized_keyword));
    }

    tokens.iter().any(|token| *token == normalized_keyword)
}

/// Path rule matching for v2 rules such as `reddit.com/r/foo`.
pub fn path_matches(rule: &str, url_or_path: &str) -> bool {
    let (rule_host, rule_path) = split_path_rule(rule);
    let (actual_host, actual_path) = split_path_rule(url_or_path);
    if rule_path.is_empty() || actual_path.is_empty() {
        return false;
    }
    if let Some(rule_host) = rule_host {
        let Some(actual_host) = actual_host else {
            return false;
        };
        if !host_matches(&rule_host, &actual_host) {
            return false;
        }
    }
    actual_path == rule_path
        || actual_path
            .strip_prefix(&rule_path)
            .is_some_and(|suffix| suffix.starts_with('/'))
}

fn canonicalize_path(input: &str) -> String {
    let without_fragment = input.split('#').next().unwrap_or(input);
    let without_query = without_fragment
        .split('?')
        .next()
        .unwrap_or(without_fragment);
    let trimmed = without_query.trim();

    let without_scheme = strip_http_scheme(trimmed);

    let after_host = without_scheme
        .split('/')
        .skip(1)
        .collect::<Vec<_>>()
        .join("/");
    let normalized = normalize_text(&after_host).replace(' ', "/");
    let cleaned = normalized.trim_matches('/');
    if cleaned.is_empty() {
        return String::new();
    }
    format!("/{cleaned}")
}

fn canonicalize_path_rule(input: &str) -> String {
    let trimmed = input.trim();
    let without_fragment = trimmed.split('#').next().unwrap_or(trimmed);
    let without_query = without_fragment
        .split('?')
        .next()
        .unwrap_or(without_fragment);
    let without_scheme = strip_http_scheme(without_query);
    let Some((host, _)) = without_scheme.split_once('/') else {
        return canonicalize_path(without_scheme);
    };
    let host = canonicalize_domain(host);
    if host.is_empty() {
        return canonicalize_path(without_scheme);
    }
    let path = canonicalize_path(without_scheme);
    if path == "/" {
        host
    } else {
        format!("{host}{path}")
    }
}

fn split_path_rule(input: &str) -> (Option<String>, String) {
    let trimmed = input.trim();
    let without_fragment = trimmed.split('#').next().unwrap_or(trimmed);
    let without_query = without_fragment
        .split('?')
        .next()
        .unwrap_or(without_fragment);
    let without_scheme = strip_http_scheme(without_query);
    if without_scheme.starts_with('/') {
        return (None, canonicalize_path(without_scheme));
    }
    if let Some((host, _)) = without_scheme.split_once('/') {
        let host = canonicalize_domain(host);
        let path = canonicalize_path(without_scheme);
        return ((!host.is_empty()).then_some(host), path);
    }
    (None, canonicalize_path(without_scheme))
}

fn host_matches(rule: &str, host: &str) -> bool {
    host == rule
        || host
            .strip_suffix(rule)
            .is_some_and(|prefix| prefix.ends_with('.'))
}

fn strip_http_scheme(input: &str) -> &str {
    let Some((scheme, rest)) = input.split_once("://") else {
        return input;
    };
    if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") {
        rest
    } else {
        input
    }
}

fn canonicalize_domain(input: &str) -> String {
    let trimmed = input.trim().trim_matches('/');
    let lowered = trimmed
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .split('/')
        .next()
        .unwrap_or(trimmed)
        .to_ascii_lowercase();
    lowered.trim_start_matches("www.").to_string()
}

fn decode_percent_chunks(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hex = &input[index + 1..index + 3];
            match u8::from_str_radix(hex, 16) {
                Ok(value) => {
                    let ch = value as char;
                    out.push(ch);
                    index += 3;
                    continue;
                }
                Err(_) => {}
            }
        }
        out.push(bytes[index] as char);
        index += 1;
    }
    out
}

pub fn parse_lock_duration(value: &str) -> anyhow::Result<u64> {
    let input = value.trim();
    if input.is_empty() {
        anyhow::bail!("empty duration");
    }
    if input.eq_ignore_ascii_case("forever") {
        return Ok(0);
    }

    let mut total_minutes = 0u64;
    let mut remaining = input;

    while !remaining.is_empty() {
        let digits = remaining
            .chars()
            .take_while(|ch| ch.is_ascii_digit())
            .collect::<String>();
        if digits.is_empty() {
            anyhow::bail!("invalid duration: {value}");
        }

        let amount = digits.parse::<u64>()?;
        let tail = &remaining[digits.len()..];
        let unit_start = tail
            .chars()
            .take_while(|ch| ch.is_ascii_alphabetic())
            .collect::<String>();
        if unit_start.is_empty() {
            anyhow::bail!("invalid duration: {value}");
        }

        total_minutes += duration_to_minutes(amount, &unit_start)?;
        let consumed = digits.len() + unit_start.len();
        remaining = &remaining[consumed..];
    }

    Ok(total_minutes)
}

fn duration_to_minutes(value: u64, unit: &str) -> anyhow::Result<u64> {
    let unit = unit.to_ascii_lowercase();
    match unit.as_str() {
        "m" | "min" | "mins" | "minute" | "minutes" => Ok(value),
        "h" | "hr" | "hrs" | "hour" | "hours" => Ok(value * 60),
        "d" | "day" | "days" => Ok(value * 60 * 24),
        "w" | "week" | "weeks" => Ok(value * 60 * 24 * 7),
        "mo" | "month" | "months" => Ok(value * 60 * 24 * 30),
        _ => anyhow::bail!("unsupported duration unit: {unit}"),
    }
}

/// Wire protocol utilities for length-prefixed JSON framing.
pub mod wire {
    use serde::{de::DeserializeOwned, Serialize};

    /// Encodes a message with a 4-byte big-endian length prefix.
    pub fn encode<T: Serialize>(msg: &T) -> anyhow::Result<Vec<u8>> {
        let body = serde_json::to_vec(msg)?;
        let len = (body.len() as u32).to_be_bytes();

        let mut out = Vec::with_capacity(4 + body.len());
        out.extend_from_slice(&len);
        out.extend_from_slice(&body);

        Ok(out)
    }

    /// Decodes a message from a byte slice (excluding the 4-byte length prefix).
    pub fn decode<T: DeserializeOwned>(body: &[u8]) -> anyhow::Result<T> {
        Ok(serde_json::from_slice(body)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_roundtrip() {
        let req = Request::ExtensionHeartbeat { lock_state: None };
        let bytes = wire::encode(&req).unwrap();
        let decoded: Request = wire::decode(&bytes[4..]).unwrap();

        match decoded {
            Request::ExtensionHeartbeat { lock_state: None } => {}
            _ => panic!("wrong variant"),
        }
    }

    #[test]
    fn default_socket_path_when_no_env_override() {
        let _ = std::env::remove_var("MINDGATE_SOCKET");
        assert_eq!(socket_path(), PathBuf::from("/run/mindgate/mindgate.sock"));
    }

    #[test]
    fn matcher_normalizes_text_like_v2_scope() {
        assert_eq!(normalize_text("Porn%20Hub"), "porn hub");
        assert_eq!(normalize_text("p-o-r-n"), "p o r n");
        assert_eq!(normalize_text("PORN"), "porn");
    }

    #[test]
    fn domain_rule_matches_subdomains_and_label_boundaries() {
        assert!(domain_matches("example.com", "example.com"));
        assert!(domain_matches("example.com", "www.example.com"));
        assert!(domain_matches("reddit.com", "old.reddit.com"));
        assert!(!domain_matches("sex", "essex.ac.uk"));
    }

    #[test]
    fn path_rule_matches_prefixes_ignoring_case_and_queries() {
        assert!(path_matches("/r/foo", "https://www.reddit.com/r/foo?utm=1"));
        assert!(path_matches(
            "reddit.com/r/foo",
            "https://m.reddit.com/r/foo/bar"
        ));
        assert!(path_matches(
            "reddit.com/r/foo/",
            "https://old.reddit.com/r/foo/bar"
        ));
        assert!(!path_matches(
            "reddit.com/r/foo",
            "https://example.com/r/foo"
        ));
        assert!(!path_matches(
            "reddit.com/r/foo",
            "https://reddit.com/r/foobar"
        ));
        assert!(!path_matches("/r/foo", "https://example.com/r/bar"));
    }

    #[test]
    fn parse_lock_duration_handles_v2_units() {
        assert_eq!(parse_lock_duration("25m").unwrap(), 25);
        assert_eq!(parse_lock_duration("2h").unwrap(), 120);
        assert_eq!(parse_lock_duration("1d12h").unwrap(), 2160);
        assert_eq!(parse_lock_duration("1mo2w").unwrap(), 44 * 24 * 60);
    }

    #[test]
    fn matching_json_vectors_are_valid() {
        let document = matching_cases();
        let items = document
            .get("cases")
            .and_then(|cases| cases.as_array())
            .unwrap();
        assert!(!items.is_empty());
    }

    #[test]
    fn detect_rules_by_shape() {
        assert_eq!(Rule::detect("example.com").kind, RuleKind::Domain);
        assert_eq!(Rule::detect("porn").kind, RuleKind::Keyword);
        assert_eq!(
            Rule::detect("https://reddit.com/r/foo").kind,
            RuleKind::Path
        );
        assert_eq!(
            Rule::detect("r/foo"),
            Rule {
                kind: RuleKind::Path,
                value: "reddit.com/r/foo".to_string()
            }
        );
        assert_eq!(
            Rule::detect_as("some words", RuleKind::Keyword).value,
            "some words"
        );
        assert_eq!(
            Rule::detect_as("HTTPS://www.reddit.com/r/foo/", RuleKind::Path).value,
            "reddit.com/r/foo"
        );
    }
}
