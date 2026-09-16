//! Guardian: v2-era daemon health loop.
//!
//! The daemon protects the local proxy boundary. This task reconciles the
//! nftables enforcement layer against the durable lock state every few
//! seconds, so the kernel rules always match reality:
//!
//! - **While locked:** ensure the REDIRECT + FALLBACK rules exist (idempotent
//!   installs), and if the proxy is down mid-lock, re-assert the FALLBACK
//!   layer — SCOPE-V2's belt-and-suspenders: blocked targets stay
//!   unreachable even with a dead proxy.
//! - **While unlocked:** clear the table (idempotent).
//!
//! Because the rules live in the kernel (not in this process), enforcement
//! survives a daemon crash; after a watchdog restart, this loop re-asserts
//! them. The proxy itself is restarted by `Restart=...`/the watchdog, and
//! `doctor` reports proxy health.

use crate::AppState;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const CHECK_INTERVAL: Duration = Duration::from_secs(10);

/// Spawns the background task. Call once from `main.rs`.
pub fn spawn(state: Arc<AppState>) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(CHECK_INTERVAL);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

        // First reconciliation promptly, not after a full interval.
        interval.tick().await;

        loop {
            interval.tick().await;

            if state.shutting_down.load(std::sync::atomic::Ordering::Acquire) {
                break;
            }

            let proxy_address = std::env::var("MINDGATE_PROXY_ADDRESS")
                .unwrap_or_else(|_| crate::proxy::DEFAULT_ADDRESS.to_string());

            // Snapshot lock + rules briefly, then release the guards.
            let (lock, rules) = {
                let lock = state.lock_state.lock().await.clone();
                let rules = state
                    .rules
                    .read()
                    .map(|rules| rules.clone())
                    .unwrap_or_default();
                (lock, rules)
            };

            let locked = lock
                .as_ref()
                .is_some_and(|lock| lock.locked && lock.unlock_at.map_or(true, |at| at > now_ms()));

            if locked {
                if !crate::netfilter::install_redirect(&proxy_address) {
                    tracing::warn!("guardian: nftables REDIRECT not installed (is nft available?)");
                }
                let unresolved = crate::netfilter::install_fallback(&rules.domains);
                if !unresolved.is_empty() {
                    tracing::warn!(
                        domains = ?unresolved,
                        "guardian: some blocked domains could not be resolved for the network fallback"
                    );
                }

                if !state.proxy_running.load(std::sync::atomic::Ordering::Acquire) {
                    tracing::warn!(
                        "guardian: proxy is DOWN while locked — network fallback rules are holding (belt-and-suspenders)"
                    );
                    // Re-assert the fallback layer; it's the current enforcer.
                    let _ = crate::netfilter::install_fallback(&rules.domains);
                }
            } else if crate::netfilter::table_active() {
                if crate::netfilter::clear() {
                    tracing::info!("guardian: cleared nftables enforcement after lock ended");
                } else {
                    tracing::warn!("guardian: failed to clear nftables enforcement");
                }
            }
        }
    });
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock is before Unix epoch")
        .as_millis() as u64
}
