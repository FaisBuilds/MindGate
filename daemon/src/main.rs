mod ca;
mod config;
mod guardian;
mod lease;
mod netfilter;
mod policy;
mod proxy;
mod self_watch;
mod server;
mod session;

use anyhow::Result;
use mindgate_common::LockState;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Instant;
use tokio::sync::Mutex;
use tracing::{info, warn};

/// Shared daemon state for the v2 proxy-first model.
///
/// The daemon owns the durable lock lease and guards the local proxy
/// enforcement path; it no longer depends on a browser extension as the
/// enforcement surface.
pub struct AppState {
    /// Whether the local v2 enforcement proxy is accepting connections.
    pub proxy_running: AtomicBool,

    /// Ticks before the guardian considers startup 'settled' (leftover from
    /// the MVP1 extension-heartbeat era; retained for stability/behavioral
    /// continuity while the guardian is reworked for the proxy gate).
    pub started_at: Instant,

    /// Prevents the guardian from acting while the daemon is intentionally
    /// shutting down.
    pub shutting_down: AtomicBool,

    /// The daemon-owned durable lock lease.
    pub lock_state: Mutex<Option<LockState>>,

    /// The in-memory block list. The proxy reads this on every connection;
    /// `server.rs` refreshes it whenever the rules are loaded or edited.
    /// `std::sync::RwLock` (not async) because matching is fast and blocking.
    pub rules: std::sync::RwLock<crate::config::Blocklist>,

    /// Root-owned durable lock lease location.
    pub lease_path: std::path::PathBuf,
}

/// Waits for a termination signal (SIGINT or SIGTERM).
async fn wait_for_shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
        info!("received SIGINT");
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut sig) => {
                sig.recv().await;
                info!("received SIGTERM");
            }
            Err(e) => {
                warn!("failed to install SIGTERM handler: {e}");
                std::future::pending::<()>().await;
            }
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    // Initialize tracing with RUST_LOG support (e.g., RUST_LOG=debug mindgated)
    // Defaults to 'info' level if not specified, ideal for systemd journal.
    tracing_subscriber::fmt::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();

    info!("MindGate daemon starting...");

    // Initialize shared state
    let lease_path = lease::state_path();
    let persisted_lock = match lease::load(&lease_path) {
        Ok(lock) => lock,
        Err(error) => {
            warn!(error = %error, "failed to load durable lock lease; starting without one");
            None
        }
    };

    if persisted_lock.is_some() {
        info!(path = %lease_path.display(), "restored durable lock lease");
    }

    // Load the block list from disk. A missing/unparseable file is an empty
    // list, never a fatal error — the proxy then simply blocks nothing until
    // the user adds rules via `mindgate block ...`.
    let rules_path = config::config_path();
    let rules = match config::load(&rules_path) {
        Ok(rules) => rules,
        Err(error) => {
            warn!(error = %error, "failed to load block list; starting empty");
            config::Blocklist::default()
        }
    };

    let state = Arc::new(AppState {
        proxy_running: AtomicBool::new(false),
        started_at: Instant::now(),
        shutting_down: AtomicBool::new(false),
        lock_state: Mutex::new(persisted_lock),
        rules: std::sync::RwLock::new(rules),
        lease_path,
    });

    // Direct daemon-owned v2 flow: no separate adapter layer, no external
    // plugin boundary. The daemon owns the lock state and proxy gate itself.
    // It also installs/generates a local root CA so HTTPS traffic can be
    // terminated and re-encrypted for policy checks.
    if let Err(error) = ca::ensure_ca() {
        warn!(%error, "failed to initialize local MITM CA; HTTPS interception will be unavailable");
    }
    proxy::spawn(state.clone());
    guardian::spawn(state.clone());
    self_watch::spawn();
    session::spawn();

    // If a lock survived a restart/reboot, bring the nftables enforcement
    // layer up immediately rather than waiting for the guardian's first
    // reconciliation tick (which stays as the safety net).
    let lock_armed = state
        .lock_state
        .lock()
        .await
        .as_ref()
        .is_some_and(|lock| lock.locked);
    if lock_armed {
        let proxy_address = std::env::var("MINDGATE_PROXY_ADDRESS")
            .unwrap_or_else(|_| proxy::DEFAULT_ADDRESS.to_string());
        if !netfilter::install_redirect(&proxy_address) {
            warn!("failed to restore nftables REDIRECT for a restored lock (is nft available?)");
        }
        let rules = state.rules.read().map(|r| r.clone()).unwrap_or_default();
        let unresolved = netfilter::install_fallback(&rules.domains);
        if !unresolved.is_empty() {
            warn!(domains = ?unresolved, "could not resolve some blocked domains for the network fallback");
        }
    }

    // Run the Unix Domain Socket server and wait for shutdown
    let server_future = server::run(state.clone());
    let shutdown_future = wait_for_shutdown_signal();

    tokio::select! {
        result = server_future => {
            if let Err(e) = result {
                warn!("server exited with error: {e}");
            }
        }
        _ = shutdown_future => {
            info!("MindGate daemon shutting down...");
            state.shutting_down.store(true, Ordering::Release);

            // Give guardian a brief moment to observe the shutting_down flag
            // before the process actually exits, preventing accidental browser kills.
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;

            info!("Shutdown complete.");
        }
    }

    Ok(())
}
