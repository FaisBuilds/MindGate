//! The blocklist. In memory it is authoritative during a lock: if the file
//! on disk is deleted or edited meanwhile, it is restored and logged.
//! While unlocked the file is the source of truth, so hand edits work.

use crate::{fsutil, lock, logbook};
use anyhow::Result;
use mindgate_common::{
    default_blocklist_path, domain_matches, keyword_matches, load_blocklist, Rule, RuleKind,
};
use std::sync::{Mutex, OnceLock};

static STORE: OnceLock<Mutex<Vec<Rule>>> = OnceLock::new();

fn store() -> &'static Mutex<Vec<Rule>> {
    STORE.get_or_init(|| Mutex::new(Vec::new()))
}

pub fn init() {
    match load_blocklist() {
        Ok(rules) => *store().lock().unwrap() = rules,
        Err(error) => {
            tracing::error!(error = %error, "blocklist unreadable");
            logbook::record("daemon", "blocklist-unreadable", &error.to_string());
        }
    }
}

pub fn snapshot() -> Vec<Rule> {
    store().lock().unwrap().clone()
}

fn persist(rules: &[Rule]) -> Result<()> {
    fsutil::write_protected(
        &default_blocklist_path(),
        &serde_json::to_vec_pretty(rules)?,
        lock::global().is_active(),
    )
}

/// Add rules. Allowed at any time. Returns how many were new.
pub fn add_many(new_rules: Vec<Rule>) -> Result<usize, String> {
    let mut rules = store().lock().unwrap();
    let before = rules.clone();
    let mut added = 0;
    for rule in new_rules {
        if rule.value.trim().is_empty() || rules.contains(&rule) {
            continue;
        }
        rules.push(rule);
        added += 1;
    }
    if added > 0 {
        let result = persist(&rules);
        drop(rules);
        sync_static_list();
        rules = store().lock().unwrap();
        if let Err(error) = result {
            *rules = before;
            tracing::error!(error = %error, "could not persist blocklist");
            return Err("MindGate could not save the blocklist; nothing was added.".into());
        }
    }
    Ok(added)
}

/// Remove a rule. Refused while a lock is running.
pub fn remove(rule: &Rule) -> Result<bool, String> {
    if lock::global().is_active() {
        return Err("Rules can be added during a lock but not removed until it ends.".into());
    }
    let mut rules = store().lock().unwrap();
    let before = rules.clone();
    rules.retain(|existing| existing != rule);
    let changed = rules.len() != before.len();
    if changed {
        if let Err(error) = persist(&rules) {
            *rules = before;
            tracing::error!(error = %error, "could not persist blocklist");
            return Err("MindGate could not save the blocklist; nothing was removed.".into());
        }
    }
    Ok(changed)
}

/// Keep the fallback resolver's domain list in step with the rules and lock.
pub fn sync_static_list() {
    let domains: Vec<String> = if lock::global().is_active() {
        snapshot()
            .into_iter()
            .filter(|r| r.kind == RuleKind::Domain)
            .map(|r| r.value)
            .collect()
    } else {
        Vec::new()
    };
    let text = crate::dns::static_list_text(&domains);
    let path = crate::dns::static_list_path();
    if std::fs::read_to_string(&path).map(|c| c != text).unwrap_or(true) {
        if let Err(error) = fsutil::write_protected(&path, text.as_bytes(), false) {
            tracing::warn!(error = %error, "could not update the fallback resolver list");
        }
    }
}

/// Every few seconds: restore the file during a lock, re-read it otherwise.
pub fn tick() {
    if lock::global().is_active() {
        let memory = snapshot();
        let on_disk = load_blocklist();
        if on_disk.as_ref().map(|d| d != &memory).unwrap_or(true) {
            logbook::record("tamper", "repaired", "blocklist file was edited or deleted; restored");
            if let Err(error) = persist(&memory) {
                tracing::error!(error = %error, "could not restore blocklist");
            }
        }
    } else {
        // Clear the immutable flag left over from a finished lock.
        fsutil::set_immutable(&default_blocklist_path(), false);
        init();
    }
    sync_static_list();
}

/// Which rule (if any) blocks this DNS name? `static_only` limits matching to
/// domain rules, which is what the minimal fallback resolver can do.
pub fn match_name(name: &str, static_only: bool) -> Option<Rule> {
    if !lock::global().is_active() {
        return None;
    }
    store()
        .lock()
        .unwrap()
        .iter()
        .find(|rule| match rule.kind {
            RuleKind::Domain => domain_matches(&rule.value, name),
            RuleKind::Keyword if !static_only => keyword_matches(&rule.value, name, false),
            _ => false,
        })
        .cloned()
}

/// Which keyword rule blocks this address-bar search text or typed URL?
pub fn match_search(text: &str) -> Option<Rule> {
    if !lock::global().is_active() {
        return None;
    }
    store()
        .lock()
        .unwrap()
        .iter()
        .find(|rule| match rule.kind {
            RuleKind::Keyword => keyword_matches(&rule.value, text, false),
            RuleKind::Domain => keyword_matches_domain_in_text(&rule.value, text),
            RuleKind::Path => false,
        })
        .cloned()
}

/// A search for a blocked site's host name ("reddit.com") is also blocked.
fn keyword_matches_domain_in_text(domain: &str, text: &str) -> bool {
    text.split_whitespace()
        .any(|word| domain_matches(domain, word))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domain_in_search_text() {
        assert!(keyword_matches_domain_in_text("reddit.com", "go to old.reddit.com now"));
        assert!(!keyword_matches_domain_in_text("reddit.com", "reddit users"));
    }
}
