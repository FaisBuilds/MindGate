use crate::ui::UserError;

/// Strict SEC-2 domain validation.
///
/// - Normalizes to ASCII lowercase.
/// - Accepts only ASCII labels `[a-z0-9-]` (IDNs as punycode, `xn--`),
///   1–63 characters each, no leading or trailing hyphen, total <= 253,
///   at least one dot, and a non-numeric TLD (rejects raw IPv4).
/// - Rejects flags (leading `-`), schemes, paths, ports, whitespace,
///   newlines, wildcards, control characters, and anything else with a
///   three-part plain-English error.
pub fn validate_domain(raw: &str) -> Result<String, UserError> {
    if raw.is_empty() {
        return Err(UserError::new(
            "Invalid domain: input is empty.",
            "A domain name such as `reddit.com` is required.",
            "Pass a plain domain like `sudo gauntlet add reddit.com`.",
        ));
    }

    let safe_display = sanitize_for_error(raw);

    if raw.starts_with('-') {
        return Err(UserError::new(
            format!("Rejected `{safe_display}`: flags and leading hyphens are not allowed."),
            "`gauntlet add` accepts only plain domain names and rejects every flag.",
            "Pass a plain domain such as `sudo gauntlet add reddit.com`.",
        ));
    }

    if raw.bytes().any(|b| b.is_ascii_whitespace() || b.is_ascii_control()) {
        return Err(UserError::new(
            format!("Invalid domain `{safe_display}`: whitespace or control characters are not allowed."),
            "Domains must be single ASCII hostnames with no spaces, tabs, or newlines.",
            "Pass each domain as a separate plain hostname, e.g. `sudo gauntlet add reddit.com`.",
        ));
    }

    if raw.contains("://") {
        return Err(UserError::new(
            format!("Invalid domain `{safe_display}`: URL schemes are not allowed."),
            "Gauntlet blocks whole domains, not URLs with `http://` or `https://`.",
            "Strip the scheme and path and pass only the domain, e.g. `reddit.com`.",
        ));
    }

    if raw.contains('/') || raw.contains('\\') || raw.contains('?') || raw.contains('#') {
        return Err(UserError::new(
            format!("Invalid domain `{safe_display}`: paths and query strings are not allowed."),
            "Gauntlet blocks domains at the DNS layer and only accepts plain hostnames.",
            "Pass only the domain name without any path, e.g. `reddit.com`.",
        ));
    }

    if raw.contains(':') {
        return Err(UserError::new(
            format!("Invalid domain `{safe_display}`: ports and colons are not allowed."),
            "Domain rules match DNS hostnames only, without port numbers.",
            "Remove the port and pass only the domain name, e.g. `example.com`.",
        ));
    }

    if raw.len() > 253 {
        return Err(UserError::new(
            format!("Invalid domain `{safe_display}`: exceeds maximum length of 253 characters."),
            "DNS domain names cannot be longer than 253 ASCII characters.",
            "Check for accidental extra text and pass a valid domain name.",
        ));
    }

    if !raw.is_ascii() {
        return Err(UserError::new(
            format!("Invalid domain `{safe_display}`: non-ASCII characters are not allowed."),
            "Internationalized domain names must be supplied in ASCII punycode (`xn--...`).",
            "Convert the domain to punycode and try again, e.g. `xn--bcher-kva.example`.",
        ));
    }

    let lowered = raw.to_ascii_lowercase();

    if !lowered
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.')
    {
        return Err(UserError::new(
            format!("Invalid domain `{safe_display}`: contains disallowed characters."),
            "Domain labels may contain only ASCII letters, digits, hyphens, and dots.",
            "Pass a plain domain such as `reddit.com` or `old.reddit.com`.",
        ));
    }

    let labels: Vec<&str> = lowered.split('.').collect();
    if labels.len() < 2 {
        return Err(UserError::new(
            format!("Invalid domain `{safe_display}`: must contain at least one dot."),
            "Single-label names are not valid public domains.",
            "Include the top-level domain, e.g. `reddit.com`.",
        ));
    }

    for label in &labels {
        if label.is_empty() || label.len() > 63 {
            return Err(UserError::new(
                format!("Invalid domain `{safe_display}`: invalid label length."),
                "Each dot-separated label must be 1 to 63 characters (no leading, trailing, or double dots).",
                "Pass a valid domain such as `reddit.com`.",
            ));
        }
        if label.starts_with('-') || label.ends_with('-') {
            return Err(UserError::new(
                format!("Invalid domain `{safe_display}`: label `{label}` starts or ends with a hyphen."),
                "DNS labels cannot begin or end with `-`.",
                "Pass a valid domain such as `my-site.example.com`.",
            ));
        }
    }

    if let Some(tld) = labels.last() {
        if tld.bytes().all(|b| b.is_ascii_digit()) {
            return Err(UserError::new(
                format!("Invalid domain `{safe_display}`: numeric top-level labels / IP addresses are not supported."),
                "Gauntlet blocks DNS domain names, not raw IP addresses.",
                "Pass a DNS domain name such as `example.com`.",
            ));
        }
    }

    Ok(lowered)
}

fn sanitize_for_error(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.chars().take(64) {
        if ch.is_control() {
            out.push_str(&format!("\\x{:02x}", ch as u32));
        } else {
            out.push(ch);
        }
    }
    if raw.chars().count() > 64 {
        out.push_str("...");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_valid_domains_uppercase_and_punycode() {
        assert_eq!(validate_domain("reddit.com").unwrap(), "reddit.com");
        assert_eq!(validate_domain("REDDIT.COM").unwrap(), "reddit.com");
        assert_eq!(validate_domain("Old.Reddit.Com").unwrap(), "old.reddit.com");
        assert_eq!(
            validate_domain("xn--bcher-kva.example").unwrap(),
            "xn--bcher-kva.example"
        );
        assert_eq!(validate_domain("my-site.co.uk").unwrap(), "my-site.co.uk");
        assert_eq!(validate_domain("a1.b2.example").unwrap(), "a1.b2.example");
    }

    #[test]
    fn rejects_all_whitelist_abuse_vectors() {
        let bad_inputs = [
            "",
            "-h",
            "--help",
            "--version",
            "--",
            "-reddit.com",
            "reddit.com-",
            "sub.-bad.com",
            "reddit.com\nfoo.com",
            "reddit.com\rfoo",
            "reddit.com foo.com",
            " reddit.com",
            "reddit.com ",
            "../etc/passwd",
            "reddit.com/r/all",
            "*",
            "*.reddit.com",
            "https://reddit.com",
            "http://reddit.com/path",
            "reddit.com:443",
            "localhost",
            ".reddit.com",
            "reddit.com.",
            "reddit..com",
            "127.0.0.1",
            "bücher.example",
            "a;rm -rf /",
            "$(whoami).com",
            "`id`.com",
        ];

        for input in bad_inputs {
            let err = validate_domain(input)
                .expect_err(&format!("input `{input:?}` must be rejected"));
            assert!(
                err.render().lines().count() >= 3,
                "three-part error expected for `{input:?}`"
            );
        }

        // Over-length label (> 63 chars)
        let long_label = format!("{}.com", "a".repeat(64));
        assert!(validate_domain(&long_label).is_err());

        // Over-length total (> 253 chars)
        let long_total = format!(
            "{}.{}.{}.{}.com",
            "a".repeat(63),
            "b".repeat(63),
            "c".repeat(63),
            "d".repeat(63)
        );
        assert!(long_total.len() > 253);
        assert!(validate_domain(&long_total).is_err());
    }
}
