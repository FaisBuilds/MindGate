//! `mindgated`: the root-owned MindGate daemon.
//!
//! Modes: no argument runs the daemon; `repair` is a one-shot used by the
//! systemd path unit and the apt hook; `static-dns` is the minimal fallback
//! resolver, run as a child process so it cannot crash with the main one.

mod blockpage;
mod dns;
mod enforcement;
mod fsutil;
mod lock;
mod logbook;
mod notify;
mod rules;
mod self_watch;
mod server;

use anyhow::Result;
use mindgate_common::V2EnforcementStatus;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use tokio::sync::RwLock;
use tracing::{info, warn};

/// Tests that set MINDGATE_* environment variables take this lock.
#[cfg(test)]
pub(crate) static TEST_ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub struct AppState {
    pub enforcement_status: Arc<RwLock<V2EnforcementStatus>>,
    pub block_page_running: Arc<AtomicBool>,
}

impl AppState {
    pub fn new() -> Self {
        Self {
            enforcement_status: Arc::new(RwLock::new(V2EnforcementStatus::default())),
            block_page_running: Arc::new(AtomicBool::new(false)),
        }
    }
}

async fn wait_for_shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
        info!("received SIGINT");
    };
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
    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();

    match std::env::args().nth(1).as_deref() {
        Some("repair") => return enforcement::repair_once().await,
        Some("static-dns") => return dns::run_static_only().await,
        _ => {}
    }

    info!("MindGate daemon starting...");
    lock::init();
    rules::init();
    logbook::record("daemon", "started", env!("CARGO_PKG_VERSION"));

    let state = Arc::new(AppState::new());
    self_watch::spawn();
    enforcement::spawn(state.enforcement_status.clone(), state.block_page_running.clone());

    let server_future = server::run(state.clone());
    notify::ready();
    tokio::select! {
        result = server_future => {
            if let Err(e) = result {
                warn!("server exited with error: {e}");
                return Err(e);
            }
        }
        _ = wait_for_shutdown_signal() => {
            info!("MindGate daemon shutting down...");
            logbook::record("daemon", "stopped", "received a stop signal");
            // Persist the remaining time so a restart picks up exactly here.
            let _ = lock::global().persist();
        }
    }
    Ok(())
}
