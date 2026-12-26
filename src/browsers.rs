use crate::fsutil;
use crate::paths::Paths;
use anyhow::{Context, Result};
use serde_json::{json, Map, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

const CHROMIUM_POLICY_FILENAME: &str = "gauntlet-doh.json";

#[derive(Debug, Clone, Default)]
pub struct BrowserCoverage {
    pub covered: Vec<String>,
    pub uncovered: Vec<String>,
    pub restart_warnings: Vec<String>,
}

/// Install persistent DoH-off managed policies at `gauntlet init` (PRD Feature 4).
/// Policies stay installed outside windows because running browsers only read
/// managed policy files at browser startup.
pub fn install_policies(paths: &Paths) -> Result<BrowserCoverage> {
    let root = &paths.policy_root;

    // 1. Chromium-family managed policies (`DnsOverHttpsMode: "off"`).
    let chromium_policy = json!({
        "DnsOverHttpsMode": "off"
    });
    let mut chromium_bytes = serde_json::to_vec_pretty(&chromium_policy)?;
    chromium_bytes.push(b'\n');

    // Always install into standard Chromium/Chrome/Brave managed policy locations
    // when those browsers are installed (plus snap Chromium when present).
    for (label, detect_paths, policy_dirs) in chromium_specs(root) {
        let installed = detect_paths.iter().any(|p| p.exists());
        if installed {
            for dir in policy_dirs {
                let target = dir.join(CHROMIUM_POLICY_FILENAME);
                fsutil::atomic_write(&target, &chromium_bytes, 0o644, 0o755)
                    .with_context(|| format!("failed to install {label} policy at {}", target.display()))?;
            }
        }
    }

    // 2. Firefox managed policies (`DNSOverHTTPS: { Enabled: false, Locked: true }`).
    // Always write `/etc/firefox/policies/policies.json` (used by Ubuntu snap Firefox
    // and modern Firefox deb), plus `/usr/lib/firefox/distribution/policies.json`
    // when the Mozilla deb installation directory exists.
    let firefox_detected = is_firefox_installed(root);
    if firefox_detected {
        let etc_ff = rel(root, "etc/firefox/policies/policies.json");
        merge_firefox_policy(&etc_ff)?;

        let dist_dir = rel(root, "usr/lib/firefox");
        if dist_dir.is_dir() {
            let dist_ff = dist_dir.join("distribution/policies.json");
            merge_firefox_policy(&dist_ff)?;
        }
    }

    Ok(inspect_coverage(paths))
}

/// Inspect which installed browsers have Gauntlet DoH-off policies and which do not.
/// Uncovered browsers are reported explicitly in `gauntlet status`, never silently ignored.
pub fn inspect_coverage(paths: &Paths) -> BrowserCoverage {
    let root = &paths.policy_root;
    let mut cov = BrowserCoverage::default();

    for (label, detect_paths, policy_dirs) in chromium_specs(root) {
        if detect_paths.iter().any(|p| p.exists()) {
            let has_policy = policy_dirs
                .iter()
                .any(|d| d.join(CHROMIUM_POLICY_FILENAME).is_file());
            if has_policy {
                cov.covered.push(label.to_string());
            } else {
                cov.uncovered
                    .push(format!("{label} (policy missing — re-run `sudo gauntlet init`)"));
            }
        }
    }

    if is_firefox_installed(root) {
        let etc_ff = rel(root, "etc/firefox/policies/policies.json");
        let dist_ff = rel(root, "usr/lib/firefox/distribution/policies.json");
        let has_etc = firefox_policy_active(&etc_ff);
        let has_dist = firefox_policy_active(&dist_ff);

        if has_etc || has_dist {
            let label = if rel(root, "snap/firefox").exists() {
                "Firefox (snap)"
            } else {
                "Firefox"
            };
            cov.covered.push(label.to_string());

            // Check whether a Firefox instance was already running BEFORE the
            // policy file was installed (only on live system, not sandboxed tests).
            if !paths.sandboxed {
                let policy_path = if has_etc { &etc_ff } else { &dist_ff };
                if firefox_running_older_than_policy(policy_path) {
                    cov.restart_warnings.push(
                        "Firefox was started before DoH policy was installed — restart Firefox to enforce DoH off"
                            .to_string(),
                    );
                }
            }
        } else {
            cov.uncovered
                .push("Firefox (policy missing — re-run `sudo gauntlet init`)".to_string());
        }
    }

    // Explicitly report installed browsers outside managed policy paths.
    for (label, detect_paths) in uncovered_browser_specs(root) {
        if detect_paths.iter().any(|p| p.exists()) {
            cov.uncovered.push(label.to_string());
        }
    }

    cov
}

/// Remove Gauntlet browser policies cleanly (used by Feature 5 `gauntlet uninstall`).
pub fn remove_policies(paths: &Paths) -> Result<Vec<PathBuf>> {
    let root = &paths.policy_root;
    let mut removed = Vec::new();

    for (_, _, policy_dirs) in chromium_specs(root) {
        for dir in policy_dirs {
            let target = dir.join(CHROMIUM_POLICY_FILENAME);
            if target.exists() {
                fs::remove_file(&target)?;
                removed.push(target);
                cleanup_empty_policy_ancestors(&dir, root);
            }
        }
    }

    for ff_path in [
        rel(root, "etc/firefox/policies/policies.json"),
        rel(root, "usr/lib/firefox/distribution/policies.json"),
    ] {
        if remove_firefox_doh_policy(&ff_path)? {
            removed.push(ff_path.clone());
            if let Some(parent) = ff_path.parent() {
                cleanup_empty_policy_ancestors(parent, root);
            }
        }
    }

    Ok(removed)
}

fn cleanup_empty_policy_ancestors(dir: &Path, root: &Path) {
    let mut cur = Some(dir);
    for _ in 0..3 {
        let Some(p) = cur else { break };
        if p == root || p == Path::new("/etc") || p == Path::new("/etc/opt") || p == Path::new("/usr/lib") {
            break;
        }
        if fs::remove_dir(p).is_err() {
            break;
        }
        cur = p.parent();
    }
}

fn rel(root: &Path, sub: &str) -> PathBuf {
    root.join(sub.trim_start_matches('/'))
}

fn chromium_specs(root: &Path) -> Vec<(&'static str, Vec<PathBuf>, Vec<PathBuf>)> {
    vec![
        (
            "Chromium (snap)",
            vec![rel(root, "snap/chromium"), rel(root, "var/snap/chromium")],
            vec![
                rel(root, "var/snap/chromium/current/policies/managed"),
                rel(root, "etc/chromium/policies/managed"),
            ],
        ),
        (
            "Chromium (deb)",
            vec![
                rel(root, "usr/bin/chromium"),
                rel(root, "usr/bin/chromium-browser"),
            ],
            vec![rel(root, "etc/chromium/policies/managed")],
        ),
        (
            "Google Chrome",
            vec![
                rel(root, "usr/bin/google-chrome"),
                rel(root, "usr/bin/google-chrome-stable"),
                rel(root, "opt/google/chrome"),
            ],
            vec![rel(root, "etc/opt/chrome/policies/managed")],
        ),
        (
            "Brave",
            vec![
                rel(root, "usr/bin/brave-browser"),
                rel(root, "opt/brave.com/brave"),
            ],
            vec![rel(root, "etc/brave/policies/managed")],
        ),
    ]
}

fn is_firefox_installed(root: &Path) -> bool {
    [
        "snap/firefox",
        "usr/bin/firefox",
        "usr/lib/firefox/firefox",
        "usr/lib/firefox",
    ]
    .iter()
    .any(|p| rel(root, p).exists())
}

fn uncovered_browser_specs(root: &Path) -> Vec<(&'static str, Vec<PathBuf>)> {
    vec![
        (
            "Microsoft Edge (not covered in v1)",
            vec![
                rel(root, "usr/bin/microsoft-edge"),
                rel(root, "opt/microsoft/msedge"),
            ],
        ),
        (
            "Vivaldi (not covered in v1)",
            vec![rel(root, "usr/bin/vivaldi"), rel(root, "opt/vivaldi")],
        ),
        (
            "Opera (not covered in v1)",
            vec![rel(root, "usr/bin/opera")],
        ),
        (
            "LibreWolf (not covered in v1)",
            vec![rel(root, "usr/bin/librewolf")],
        ),
        (
            "Tor Browser (out of scope)",
            vec![rel(root, "usr/bin/torbrowser-launcher")],
        ),
        (
            "Firefox (Flatpak — outside policy path)",
            vec![rel(root, "var/lib/flatpak/app/org.mozilla.firefox")],
        ),
        (
            "Chromium (Flatpak — outside policy path)",
            vec![rel(root, "var/lib/flatpak/app/org.chromium.Chromium")],
        ),
        (
            "Google Chrome (Flatpak — outside policy path)",
            vec![rel(root, "var/lib/flatpak/app/com.google.Chrome")],
        ),
        (
            "Brave (Flatpak — outside policy path)",
            vec![rel(root, "var/lib/flatpak/app/com.brave.Browser")],
        ),
    ]
}

fn merge_firefox_policy(path: &Path) -> Result<()> {
    let mut doc: Map<String, Value> = if path.is_file() {
        let raw = fs::read_to_string(path)
            .with_context(|| format!("failed to read {}", path.display()))?;
        serde_json::from_str::<Value>(&raw)
            .ok()
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default()
    } else {
        Map::new()
    };

    let policies = doc
        .entry("policies".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if !policies.is_object() {
        *policies = Value::Object(Map::new());
    }
    if let Some(obj) = policies.as_object_mut() {
        obj.insert(
            "DNSOverHTTPS".to_string(),
            json!({
                "Enabled": false,
                "Locked": true
            }),
        );
    }

    let mut bytes = serde_json::to_vec_pretty(&Value::Object(doc))?;
    bytes.push(b'\n');
    fsutil::atomic_write(path, &bytes, 0o644, 0o755)
}

fn firefox_policy_active(path: &Path) -> bool {
    let Ok(raw) = fs::read_to_string(path) else {
        return false;
    };
    let Ok(val) = serde_json::from_str::<Value>(&raw) else {
        return false;
    };
    val.pointer("/policies/DNSOverHTTPS/Enabled") == Some(&Value::Bool(false))
        && val.pointer("/policies/DNSOverHTTPS/Locked") == Some(&Value::Bool(true))
}

fn remove_firefox_doh_policy(path: &Path) -> Result<bool> {
    if !path.is_file() {
        return Ok(false);
    }
    let raw = fs::read_to_string(path)?;
    let Ok(mut val) = serde_json::from_str::<Value>(&raw) else {
        return Ok(false);
    };
    let Some(policies) = val.get_mut("policies").and_then(|v| v.as_object_mut()) else {
        return Ok(false);
    };
    if policies.remove("DNSOverHTTPS").is_none() {
        return Ok(false);
    }
    if policies.is_empty() {
        fs::remove_file(path)?;
    } else {
        let mut bytes = serde_json::to_vec_pretty(&val)?;
        bytes.push(b'\n');
        fsutil::atomic_write(path, &bytes, 0o644, 0o755)?;
    }
    Ok(true)
}

/// Best-effort check whether any running `firefox` process started before
/// the policy file's modification time (meaning it hasn't picked up the policy yet).
fn firefox_running_older_than_policy(policy_path: &Path) -> bool {
    let Ok(policy_mtime) = fs::metadata(policy_path)
        .and_then(|m| m.modified())
        .and_then(|t| t.duration_since(UNIX_EPOCH).map_err(std::io::Error::other))
    else {
        return false;
    };
    let policy_secs = policy_mtime.as_secs();

    let Ok(entries) = fs::read_dir("/proc") else {
        return false;
    };
    for entry in entries.filter_map(|e| e.ok()) {
        let name = entry.file_name();
        if name.to_string_lossy().parse::<u32>().is_err() {
            continue;
        }
        let comm_path = entry.path().join("comm");
        let Ok(comm) = fs::read_to_string(&comm_path) else {
            continue;
        };
        let comm = comm.trim();
        if comm != "firefox" && comm != "firefox-bin" {
            continue;
        }
        if let Ok(proc_ctime) = fs::metadata(entry.path())
            .and_then(|m| m.modified())
            .and_then(|t| t.duration_since(UNIX_EPOCH).map_err(std::io::Error::other))
        {
            if proc_ctime.as_secs() < policy_secs {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn installs_and_merges_browser_policies_and_reports_uncovered() {
        let dir = tempdir().unwrap();
        let paths = Paths::for_test(dir.path());

        // Simulate Snap Firefox + Google Chrome + uncovered Flatpak Brave
        fs::create_dir_all(dir.path().join("snap/firefox")).unwrap();
        fs::create_dir_all(dir.path().join("opt/google/chrome")).unwrap();
        fs::create_dir_all(dir.path().join("var/lib/flatpak/app/com.brave.Browser")).unwrap();

        // Pre-existing Firefox policy that must be preserved when merging!
        let ff_policy = dir.path().join("etc/firefox/policies/policies.json");
        fs::create_dir_all(ff_policy.parent().unwrap()).unwrap();
        fs::write(&ff_policy, r#"{"policies":{"DisableTelemetry":true}}"#).unwrap();

        let cov = install_policies(&paths).unwrap();
        assert!(cov.covered.iter().any(|b| b == "Google Chrome"), "{cov:?}");
        assert!(cov.covered.iter().any(|b| b == "Firefox (snap)"), "{cov:?}");
        assert!(
            cov.uncovered
                .iter()
                .any(|b| b.contains("Brave (Flatpak")),
            "{cov:?}"
        );

        // Verify Chromium policy content
        let chrome_file = dir
            .path()
            .join("etc/opt/chrome/policies/managed/gauntlet-doh.json");
        let chrome_json: Value =
            serde_json::from_str(&fs::read_to_string(chrome_file).unwrap()).unwrap();
        assert_eq!(chrome_json["DnsOverHttpsMode"], "off");

        // Verify Firefox policy merged without losing DisableTelemetry
        let ff_json: Value =
            serde_json::from_str(&fs::read_to_string(&ff_policy).unwrap()).unwrap();
        assert_eq!(ff_json["policies"]["DisableTelemetry"], true);
        assert_eq!(ff_json["policies"]["DNSOverHTTPS"]["Enabled"], false);
        assert_eq!(ff_json["policies"]["DNSOverHTTPS"]["Locked"], true);

        // Verify clean removal keeps DisableTelemetry
        let removed = remove_policies(&paths).unwrap();
        assert_eq!(removed.len(), 2);
        let ff_after: Value =
            serde_json::from_str(&fs::read_to_string(&ff_policy).unwrap()).unwrap();
        assert_eq!(ff_after["policies"]["DisableTelemetry"], true);
        assert!(ff_after["policies"].get("DNSOverHTTPS").is_none());
    }
}
