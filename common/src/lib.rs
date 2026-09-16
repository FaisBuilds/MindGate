//! mindgate-common
//!
//! Shared types used by the CLI and daemon.
//! This crate defines the IPC protocol and socket framing.
//! It deliberately knows nothing about blocking rules.

use serde::{Deserialize, Serialize};
use std::env;
use std::path::PathBuf;

/// The shortest lock MindGate will accept. Anything shorter isn't reliably
/// enforceable (restarts, clock edges, midnight back-of-envelope math).
pub const MIN_LOCK_DURATION_MS: u64 = 15 * 60 * 1000;

pub const MIN_LOCK_DURATION_MESSAGE: &str =
    "MindGate can't reliably enforce locks under 15 minutes; use a longer duration.";

/// Returns whether a newly-created finite lock meets the minimum duration.
pub fn lock_duration_is_valid(unlock_at: Option<u64>, now_ms: u64) -> bool {
    unlock_at.is_none()
        || unlock_at.is_some_and(|at| at >= now_ms.saturating_add(MIN_LOCK_DURATION_MS))
}

/// Represents the current lock state.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LockState {
    pub locked: bool,
    /// Milliseconds since epoch. None means locked forever.
    pub unlock_at: Option<u64>,
}

/// Requests sent to the daemon via the Unix domain socket.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd")]
pub enum Request {
    /// Simple connectivity check from CLI.
    Ping,
    /// Request daemon version info.
    Version,
    /// Request current daemon status (for `mindgate status`/`doctor`).
    Status,
    /// Create a daemon-owned lock lease. `None` means forever.
    Lock { unlock_at: Option<u64> },
    /// Request an unlock. The daemon refuses this while a lease is active.
    Unlock,
    /// Fetch the current block list.
    RulesGet,
    /// Replace the block list. The daemon refuses this while a lock is active.
    RulesSet { rules: BlockRules },
    /// Instruct the daemon to shut down gracefully (for `mindgate stop`).
    Shutdown,
}

/// Status information returned by the daemon.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatusInfo {
    pub daemon_running: bool,
    #[serde(default)]
    pub proxy_running: bool,
    #[serde(default)]
    pub proxy_address: Option<String>,
    #[serde(default)]
    pub lock_state: Option<LockState>,
}

/// The block-list rule set, exchanged over the wire (CLI <-> daemon).
/// Mirror of the daemon's persisted config; kept here so the CLI never needs
/// to import daemon internals.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BlockRules {
    pub domains: Vec<String>,
    pub paths: Vec<String>,
    pub keywords: Vec<String>,
    pub subreddits: Vec<String>,
}

/// Responses sent from the daemon to the CLI or extension.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "result", content = "data")]
pub enum Response {
    Ok,
    Pong,
    Version { daemon: String, protocol: u16 },
    Status(StatusInfo),
    Rules(BlockRules),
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
        let req = Request::Status;
        let bytes = wire::encode(&req).unwrap();
        let decoded: Request = wire::decode(&bytes[4..]).unwrap();

        match decoded {
            Request::Status => {}
            _ => panic!("wrong variant"),
        }
    }

    #[test]
    fn default_socket_path_when_no_env_override() {
        // Note: std::env::remove_var can affect other tests if run in parallel,
        // but for a simple MVP check, this is acceptable.
        let _ = std::env::remove_var("MINDGATE_SOCKET");
        assert_eq!(socket_path(), PathBuf::from("/run/mindgate/mindgate.sock"));
    }
}
