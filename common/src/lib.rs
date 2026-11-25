//! mindgate-common
//!
//! Shared types and matching logic for the `mg` CLI and the `mindgated`
//! daemon: the IPC protocol, rule detection and normalisation, the matchers
//! (domain, path, keyword), duration parsing and the root-owned state files.

use serde::{Deserialize, Serialize};
use std::env;
use std::path::PathBuf;
use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};

/// Longest lock v2.0 allows.
pub const MAX_LOCK_MS: u64 = 7 * 24 * 60 * 60 * 1000;
/// The first lock a fresh install may start is a short trial.
pub const TRIAL_LOCK_MS: u64 = 5 * 60 * 1000;
/// Locks of this length or longer need a typed confirmation in the CLI.
pub const CONFIRM_LOCK_MS: u64 = 24 * 60 * 60 * 1000;
/// Chromium's URLBlocklist holds at most this many entries.
pub const CHROMIUM_URL_LIMIT: usize = 1000;
/// `mg blocklist` warns when the browser URL list passes this many entries.
pub const CHROMIUM_URL_WARN: usize = 800;
/// Hard cap on a single IPC frame.
pub const MAX_FRAME: usize = 1024 * 1024;

/// Requests sent to the daemon over the root-owned Unix socket.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd")]
pub enum Request {
    Ping,
    Version,
    Status,
    /// Start a lock lasting `duration_ms` from now. The daemon uses its own
    /// monotonic clock, never the caller's wall clock.
    StartLock { duration_ms: u64 },
    AddRule { rule: Rule },
    RemoveRule { rule: Rule },
    Blocklist,
    /// Replace nothing, add many (blocklist import). Allowed during a lock.
    ImportRules { rules: Vec<Rule> },
    /// Recent log lines, newest last.
    Logs { max: usize },
}

/// Lock state as reported to clients.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct V2LockState {
    pub locked: bool,
    /// Informational wall-clock end time; `remaining_ms` is authoritative.
    pub unlock_at_ms: Option<u64>,
    #[serde(default)]
    pub remaining_ms: u64,
    /// Whether the one-time 5 minute trial has been used.
    #[serde(default)]
    pub trial_used: bool,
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
    #[serde(default)]
    pub browser_policy_active: Option<bool>,
    #[serde(default)]
    pub block_page_running: bool,
    /// Directories that currently hold a MindGate Chromium policy file.
    #[serde(default)]
    pub covered_browsers: Vec<String>,
    #[serde(default)]
    pub url_entries: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatusInfo {
    pub daemon_running: bool,
    pub version: String,
    pub lock: V2LockState,
    pub enforcement: V2EnforcementStatus,
    pub rule_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "result", content = "data")]
pub enum Response {
    Ok,
    Pong,
    Version { daemon: String, protocol: u16 },
    Status(StatusInfo),
    Blocklist { rules: Vec<Rule> },
    Logs { lines: Vec<String> },
    Error { message: String },
}

/// Control socket path (root-owned, mode 0600).
pub fn socket_path() -> PathBuf {
    if let Ok(path) = env::var("MINDGATE_SOCKET") {
        return PathBuf::from(path);
    }
    PathBuf::from("/run/mindgate/mindgate.sock")
}

/// Shared test vectors for the matcher.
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

pub fn state_dir() -> PathBuf {
    if let Ok(path) = env::var("MINDGATE_STATE_DIR") {
        return PathBuf::from(path);
    }
    PathBuf::from("/var/lib/mindgate")
}

pub fn default_blocklist_path() -> PathBuf {
    if let Ok(path) = env::var("MINDGATE_BLOCKLIST") {
        return PathBuf::from(path);
    }
    state_dir().join("blocklist.json")
}

pub fn v2_lock_path() -> PathBuf {
    if let Ok(path) = env::var("MINDGATE_V2_LOCK") {
        return PathBuf::from(path);
    }
    state_dir().join("v2-lock.json")
}

pub fn log_path() -> PathBuf {
    if let Ok(path) = env::var("MINDGATE_LOG") {
        return PathBuf::from(path);
    }
    PathBuf::from("/var/log/mindgate/events.log")
}

/// Read the blocklist file. A missing or empty file is an empty list; a
/// corrupt file is an error (callers must not treat it as "nothing blocked").
pub fn load_blocklist() -> anyhow::Result<Vec<Rule>> {
    let path = default_blocklist_path();
    if !path.exists() {
        return Ok(Vec::new());
    }
    let bytes = std::fs::read(&path)?;
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    Ok(serde_json::from_slice(&bytes)?)
}

/// What the on-disk lock file holds. The daemon owns it; the CLI only reads
/// it as a fallback when the daemon is down.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct LockRecord {
    pub locked: bool,
    /// Informational wall-clock end time.
    pub unlock_at_ms: Option<u64>,
    /// Time left at the moment of the last checkpoint.
    #[serde(default)]
    pub remaining_ms: u64,
    /// Kernel boot id at checkpoint time.
    #[serde(default)]
    pub boot_id: String,
    /// CLOCK_BOOTTIME (ms) at checkpoint time.
    #[serde(default)]
    pub checkpoint_boottime_ms: u64,
    /// Wall clock (ms) at checkpoint time.
    #[serde(default)]
    pub checkpoint_wall_ms: u64,
    /// The 5 minute trial lock has been used.
    #[serde(default)]
    pub trial_used: bool,
}

pub fn read_lock_record() -> anyhow::Result<Option<LockRecord>> {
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

/// Atomic root-state write: temp file, fsync, rename.
pub fn write_root_state(path: PathBuf, bytes: &[u8]) -> anyhow::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temp_path = path.with_extension("tmp");
    {
        let mut file = std::fs::File::create(&temp_path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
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
/// A domain rule like `example.com` matches `example.com` and any subdomain
/// such as `a.example.com`, on whole-label boundaries only: it does not match
/// `notexample.com`, `my-example.com` or `example.com.evil.org`.
pub fn domain_matches(rule: &str, host: &str) -> bool {
    let rule = bare_host(rule);
    let host = bare_host(host);
    if rule.is_empty() || host.is_empty() {
        return false;
    }
    host_matches(&rule, &host)
}

/// Lowercase host without scheme, port, path, credentials, trailing dot or `www.`.
fn bare_host(input: &str) -> String {
    let lowered = input.trim().to_ascii_lowercase();
    let no_scheme = lowered.split("://").last().unwrap_or(&lowered);
    let authority = no_scheme.split(['/', '?', '#']).next().unwrap_or("");
    let no_user = authority.rsplit('@').next().unwrap_or(authority);
    let no_port = match no_user.rsplit_once(':') {
        Some((h, port)) if port.chars().all(|c| c.is_ascii_digit()) => h,
        _ => no_user,
    };
    no_port
        .trim_matches('.')
        .trim_start_matches("www.")
        .to_string()
}

/// Keyword matching. By default a keyword matches only as a whole word (or a
/// whole run of words) after normalization, so `sex` does not match `essex`.
/// Separated forms are treated the same as joined forms: the keyword `porn`
/// matches `p-o-r-n` and `porn%20hub` matches `pornhub`, because a run of
/// adjacent tokens whose concatenation equals the keyword also matches.
/// `substring` mode is opt-in and matches inside tokens.
pub fn keyword_matches(keyword: &str, text: &str, substring: bool) -> bool {
    let normalized_keyword = normalize_text(keyword);
    if normalized_keyword.is_empty() {
        return false;
    }
    let keyword_tokens: Vec<&str> = normalized_keyword.split_whitespace().collect();
    let compact_keyword: String = keyword_tokens.concat();

    let normalized_text = normalize_text(text);
    let tokens: Vec<&str> = normalized_text.split_whitespace().collect();
    if tokens.is_empty() {
        return false;
    }

    if substring && tokens.iter().any(|token| token.contains(&compact_keyword)) {
        return true;
    }

    // Exact token sequence ("porn hub" in "free porn hub videos").
    if tokens
        .windows(keyword_tokens.len())
        .any(|window| window == keyword_tokens.as_slice())
    {
        return true;
    }

    // Runs of adjacent tokens that spell the keyword once joined
    // ("p o r n", "porn hub" vs "pornhub").
    for start in 0..tokens.len() {
        let mut joined = String::new();
        for token in &tokens[start..] {
            joined.push_str(token);
            if joined.len() >= compact_keyword.len() {
                break;
            }
            if !compact_keyword.starts_with(&joined) {
                break;
            }
        }
        if joined == compact_keyword {
            return true;
        }
    }
    false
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
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hi = (bytes[index + 1] as char).to_digit(16);
            let lo = (bytes[index + 2] as char).to_digit(16);
            if let (Some(hi), Some(lo)) = (hi, lo) {
                out.push((hi * 16 + lo) as u8);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn parse_lock_duration(value: &str) -> anyhow::Result<u64> {
    let input = value.trim();
    if input.is_empty() {
        anyhow::bail!("empty duration");
    }
    if input.eq_ignore_ascii_case("forever") {
        anyhow::bail!("There is no `forever` lock. Every MindGate lock ends; pick a time such as 2h or 3d.");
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

        total_minutes = total_minutes
            .checked_add(duration_to_minutes(amount, &unit_start)?)
            .ok_or_else(|| anyhow::anyhow!("duration is too long: {value}"))?;
        let consumed = digits.len() + unit_start.len();
        remaining = &remaining[consumed..];
    }

    Ok(total_minutes)
}

fn duration_to_minutes(value: u64, unit: &str) -> anyhow::Result<u64> {
    let unit = unit.to_ascii_lowercase();
    let per_unit: u64 = match unit.as_str() {
        "m" | "min" | "mins" | "minute" | "minutes" => 1,
        "h" | "hr" | "hrs" | "hour" | "hours" => 60,
        "d" | "day" | "days" => 60 * 24,
        "w" | "week" | "weeks" => 60 * 24 * 7,
        "mo" | "month" | "months" => 60 * 24 * 30,
        _ => anyhow::bail!("unsupported duration unit `{unit}`; use m, h, d or w (for example 25m, 2h, 1d12h)"),
    };
    value
        .checked_mul(per_unit)
        .ok_or_else(|| anyhow::anyhow!("duration is too long"))
}

/// `YYYY-MM-DD HH:MM:SS` in UTC for a Unix time in milliseconds.
pub fn format_utc(ms: u64) -> String {
    let secs = ms / 1000;
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Howard Hinnant's civil-from-days algorithm.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// Human duration such as `1d 2h 5m` or `45s`.
pub fn format_duration_ms(ms: u64) -> String {
    let total = ms / 1000;
    let (d, h, m, s) = (total / 86_400, (total % 86_400) / 3600, (total % 3600) / 60, total % 60);
    if d > 0 {
        format!("{d}d {h}h {m}m")
    } else if h > 0 {
        format!("{h}h {m}m {s}s")
    } else if m > 0 {
        format!("{m}m {s}s")
    } else {
        format!("{s}s")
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
        let req = Request::StartLock { duration_ms: 5000 };
        let bytes = wire::encode(&req).unwrap();
        let decoded: Request = wire::decode(&bytes[4..]).unwrap();

        match decoded {
            Request::StartLock { duration_ms: 5000 } => {}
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
    fn matching_json_vectors_pass() {
        let document = matching_cases();
        let items = document["cases"].as_array().unwrap();
        assert!(!items.is_empty());
        for case in items {
            let name = case["name"].as_str().unwrap();
            if let Some(expected) = case.get("normalized") {
                assert_eq!(
                    normalize_text(case["value"].as_str().unwrap()),
                    expected.as_str().unwrap(),
                    "{name}"
                );
            } else if let Some(minutes) = case.get("minutes") {
                assert_eq!(
                    parse_lock_duration(case["value"].as_str().unwrap()).unwrap(),
                    minutes.as_u64().unwrap(),
                    "{name}"
                );
            } else if let Some(url) = case.get("url") {
                assert_eq!(
                    path_matches(case["rule"].as_str().unwrap(), url.as_str().unwrap()),
                    case["matches"].as_bool().unwrap(),
                    "{name}"
                );
            } else if let Some(host) = case.get("host") {
                let rule = case["rule"].as_str().unwrap();
                let host = host.as_str().unwrap();
                let got = if rule.contains('.') {
                    domain_matches(rule, host)
                } else {
                    keyword_matches(rule, host, false)
                };
                assert_eq!(got, case["matches"].as_bool().unwrap(), "{name}");
            } else {
                panic!("unrecognised vector {name}");
            }
        }
    }

    #[test]
    fn domain_match_respects_label_boundaries() {
        assert!(!domain_matches("example.com", "notexample.com"));
        assert!(!domain_matches("example.com", "my-example.com"));
        assert!(!domain_matches("example.com", "example.com.evil.org"));
        assert!(domain_matches("example.com", "a.b.example.com."));
        assert!(domain_matches("https://www.example.com/x", "EXAMPLE.com"));
    }

    #[test]
    fn keyword_matches_separated_and_joined_forms() {
        assert!(keyword_matches("porn", "p-o-r-n", false));
        assert!(keyword_matches("porn", "search?q=porn%20hub", false));
        assert!(keyword_matches("pornhub", "porn%20hub", false));
        assert!(keyword_matches("porn hub", "pornhub.com", false));
        assert!(keyword_matches("porn", "PORN", false));
        assert!(keyword_matches("sex", "sex-videos.example", false));
        assert!(!keyword_matches("sex", "essex.ac.uk", false));
        assert!(!keyword_matches("sex", "sussex.ac.uk", false));
        assert!(keyword_matches("sex", "sussex.ac.uk", true));
    }

    #[test]
    fn percent_decoding_is_utf8_safe() {
        assert_eq!(normalize_text("caf%C3%A9"), "cafe");
        assert_eq!(normalize_text("100%"), "100");
        assert_eq!(normalize_text("%"), "");
        assert_eq!(normalize_text("a%2"), "a 2");
    }

    #[test]
    fn utc_formatting() {
        assert_eq!(format_utc(0), "1970-01-01 00:00:00");
        assert_eq!(format_utc(1_700_000_000_000), "2023-11-14 22:13:20");
        assert_eq!(format_duration_ms(90_061_000), "1d 1h 1m");
        assert_eq!(format_duration_ms(45_000), "45s");
    }

    #[test]
    fn forever_and_overflow_are_rejected() {
        assert!(parse_lock_duration("forever").is_err());
        assert!(parse_lock_duration("99999999999999999999d").is_err());
        assert!(parse_lock_duration("18446744073709551615w").is_err());
        assert!(parse_lock_duration("5x").is_err());
        assert!(parse_lock_duration("").is_err());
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
