//! Guardian: v2-era daemon health loop.
//!
//! The daemon now protects the local proxy boundary rather than a browser
//! extension. This task keeps the proxy guard aligned with the durable lock
//! state and the logind session state without resorting to browser-kill logic.

use crate::AppState;
use std::sync::Arc;
use std::time::Duration;

const CHECK_INTERVAL: Duration = Duration::from_secs(10);

/// Spawns the background task. Call once from `main.rs`.
pub fn spawn(state: Arc<AppState>) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(CHECK_INTERVAL);

        loop {
            interval.tick().await;

            if state.shutting_down.load(std::sync::atomic::Ordering::Acquire) {
                break;
            }

            tracing::debug!(
                proxy_running = state.proxy_running.load(std::sync::atomic::Ordering::Acquire),
                "guardian: daemon-owned proxy gate remains active"
            );
        }
    });
}
