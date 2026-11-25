//! Control socket. Root-owned, mode 0600, and every connection's peer UID is
//! checked with SO_PEERCRED: only root may talk to the daemon. There is no
//! network API and no way to unlock.

use crate::{lock, logbook, rules, AppState};
use anyhow::{Context, Result};
use mindgate_common::{
    socket_path, wire, Request, Response, StatusInfo, MAX_FRAME,
};
use std::os::unix::io::AsRawFd;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};

fn peer_uid(stream: &UnixStream) -> Option<u32> {
    let fd = stream.as_raw_fd();
    unsafe {
        let mut cred: libc::ucred = std::mem::zeroed();
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        let ret = libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            &mut cred as *mut libc::ucred as *mut libc::c_void,
            &mut len,
        );
        (ret == 0).then_some(cred.uid)
    }
}

/// Root only (or the daemon's own uid, which is root in production and the
/// developer in tests). Unknown peers are refused.
fn authorized(uid: Option<u32>, my_uid: u32) -> bool {
    matches!(uid, Some(uid) if uid == 0 || uid == my_uid)
}

async fn read_frame(stream: &mut UnixStream) -> Result<Option<Vec<u8>>> {
    let mut len_buf = [0u8; 4];
    match stream.read_exact(&mut len_buf).await {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e).context("failed to read frame length"),
    }
    let len = u32::from_be_bytes(len_buf) as usize;
    if len > MAX_FRAME {
        anyhow::bail!("frame too large");
    }
    let mut body = vec![0u8; len];
    stream.read_exact(&mut body).await.context("failed to read frame body")?;
    Ok(Some(body))
}

async fn write_response(stream: &mut UnixStream, resp: &Response) -> Result<()> {
    stream.write_all(&wire::encode(resp)?).await.context("failed to write response")
}

pub async fn run(state: Arc<AppState>) -> Result<()> {
    let path = socket_path();
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    if path.exists() {
        tokio::fs::remove_file(&path)
            .await
            .with_context(|| format!("failed to remove stale socket {}", path.display()))?;
    }
    let listener =
        UnixListener::bind(&path).with_context(|| format!("failed to bind {}", path.display()))?;
    use std::os::unix::fs::PermissionsExt;
    tokio::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).await?;
    tracing::info!("listening on {}", path.display());

    loop {
        let (stream, _addr) = listener.accept().await.context("accept failed")?;
        let state = Arc::clone(&state);
        tokio::spawn(async move {
            if let Err(e) = handle_connection(stream, state).await {
                tracing::warn!("connection error: {e:#}");
            }
        });
    }
}

async fn handle_connection(mut stream: UnixStream, state: Arc<AppState>) -> Result<()> {
    let my_uid = unsafe { libc::getuid() };
    if !authorized(peer_uid(&stream), my_uid) {
        tracing::warn!("rejected connection: peer is not root");
        let _ = write_response(
            &mut stream,
            &Response::Error {
                message: "MindGate only accepts commands from root. Re-run with sudo.".into(),
            },
        )
        .await;
        return Ok(());
    }
    while let Some(body) = read_frame(&mut stream).await? {
        let resp = match wire::decode::<Request>(&body) {
            Ok(req) => dispatch(req, &state).await,
            Err(e) => Response::Error {
                message: format!("bad request: {e:#}"),
            },
        };
        write_response(&mut stream, &resp).await?;
    }
    Ok(())
}

pub async fn dispatch(req: Request, state: &AppState) -> Response {
    match req {
        Request::Ping => Response::Pong,
        Request::Version => Response::Version {
            daemon: env!("CARGO_PKG_VERSION").to_string(),
            protocol: 2,
        },
        Request::Status => {
            let enforcement = state.enforcement_status.read().await.clone();
            Response::Status(StatusInfo {
                daemon_running: true,
                version: env!("CARGO_PKG_VERSION").to_string(),
                lock: lock::global().state(),
                enforcement,
                rule_count: rules::snapshot().len(),
            })
        }
        Request::StartLock { duration_ms } => match lock::global().start(duration_ms) {
            Ok(()) => Response::Ok,
            Err(message) => Response::Error { message },
        },
        Request::AddRule { rule } => match rules::add_many(vec![rule]) {
            Ok(_) => Response::Ok,
            Err(message) => Response::Error { message },
        },
        Request::ImportRules { rules: new_rules } => match rules::add_many(new_rules) {
            Ok(_) => Response::Ok,
            Err(message) => Response::Error { message },
        },
        Request::RemoveRule { rule } => match rules::remove(&rule) {
            Ok(_) => Response::Ok,
            Err(message) => Response::Error { message },
        },
        Request::Blocklist => Response::Blocklist {
            rules: rules::snapshot(),
        },
        Request::Logs { max } => Response::Logs {
            lines: logbook::tail(max),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mindgate_common::{Rule, RuleKind};

    #[test]
    fn only_root_or_self_is_authorized() {
        assert!(authorized(Some(0), 1000));
        assert!(authorized(Some(1000), 1000));
        assert!(!authorized(Some(1001), 1000));
        assert!(!authorized(None, 0));
    }

    #[tokio::test]
    async fn remove_is_refused_during_a_lock_but_add_is_not() {
        let _guard = crate::TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("MINDGATE_NO_CHATTR", "1");
        let dir = std::env::temp_dir().join(format!("mg-server-test-{}", std::process::id()));
        std::env::set_var("MINDGATE_STATE_DIR", &dir);
        std::env::set_var("MINDGATE_BLOCKLIST", dir.join("blocklist.json"));
        std::env::set_var("MINDGATE_V2_LOCK", dir.join("lock.json"));
        std::env::set_var("MINDGATE_LOG", dir.join("events.log"));
        let state = AppState::new();
        let rule = Rule {
            kind: RuleKind::Domain,
            value: "example.com".into(),
        };
        assert!(matches!(dispatch(Request::AddRule { rule: rule.clone() }, &state).await, Response::Ok));
        assert!(matches!(
            dispatch(Request::StartLock { duration_ms: 60_000 }, &state).await,
            Response::Ok
        ));
        let other = Rule {
            kind: RuleKind::Keyword,
            value: "casino".into(),
        };
        assert!(matches!(dispatch(Request::AddRule { rule: other }, &state).await, Response::Ok));
        match dispatch(Request::RemoveRule { rule }, &state).await {
            Response::Error { message } => assert!(message.contains("not removed")),
            _ => panic!("removal must be refused during a lock"),
        }
        match dispatch(Request::StartLock { duration_ms: 1000 }, &state).await {
            Response::Error { message } => assert!(message.contains("already running")),
            _ => panic!("a second lock must be refused"),
        }
        match dispatch(Request::Blocklist, &state).await {
            Response::Blocklist { rules } => assert_eq!(rules.len(), 2),
            _ => panic!(),
        }
    }
}
