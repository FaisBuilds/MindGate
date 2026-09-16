//! Small local MITM proxy for the v2 MVP.
//!
//! It deliberately keeps no browsing history: it reads the request line and
//! Host header, applies the current block list, then bridges the client to the
//! real upstream. Nothing observed is logged or persisted beyond the `tracing`
//! lines in `handle` (blocked-request host at `info`, connection diagnostics
//! at `debug`/`warn`).
//!
//! Decision flow:
//! - Block-list checks run against the request line **before** anything is
//!   forwarded, and only while the daemon holds an active lock lease.
//! - Plain HTTP requests are forwarded as-is (upstream port 80).
//! - HTTPS `CONNECT` is terminated with a leaf certificate signed by the local
//!   MindGate root CA (see [`crate::ca`]), bridged to a fresh upstream TLS
//!   connection rooted at `webpki-roots`, then relayed bidirectionally.
//!
//! Note on protocol versions: the proxy offers no ALPN, so clients negotiate
//! plain HTTP/1.1 over the MITM tunnel — exactly what the decrypted-request
//! inspector reads. HTTP/2 (h2) is deliberately not advertised.
//!
//! The first block check (plaintext request line) still runs before any TLS;
//! the second, decrypted check adds path/keyword/subreddit matching for HTTPS.

use crate::{ca, policy, AppState};
use anyhow::{Context, Result};
use rustls::{ClientConfig, RootCertStore, ServerConfig};
use std::io::Cursor;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::{TlsAcceptor, TlsConnector};
use tracing::{info, warn};

pub const DEFAULT_ADDRESS: &str = "127.0.0.1:8080";

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock is before Unix epoch")
        .as_millis() as u64
}

fn connect_target(request: &str) -> Option<String> {
    let target = request.lines().next()?.split_whitespace().nth(1)?;
    if target.starts_with("http://") || target.starts_with("https://") {
        let without_scheme = target
            .trim_start_matches("http://")
            .trim_start_matches("https://");
        return Some(
            without_scheme
                .split('/')
                .next()
                .unwrap_or(without_scheme)
                .to_string(),
        );
    }
    policy::request_host(request)
}

async fn reject(stream: &mut TcpStream) -> Result<()> {
    stream.write_all(HTTP_403).await?;
    Ok(())
}

/// The raw 403 served for a blocked request. Reused for plain HTTP and the
/// decrypted HTTPS path. A styled block page is follow-up work.
const HTTP_403: &[u8] = b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

/// Reads decrypted HTTP request headers (request line + header block) from a
/// buffered byte stream, consuming exactly through the blank line that ends
/// the header block. Returns `None` if the stream ends first or the headers
/// exceed the defensive cap.
async fn read_request_headers<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
) -> Option<String> {
    use tokio::io::AsyncBufReadExt;

    const HEADER_CAP: usize = 64 * 1024;

    let mut acc: Vec<u8> = Vec::new();
    loop {
        let chunk = reader.fill_buf().await.ok()?;
        if chunk.is_empty() {
            return None;
        }
        let prior = acc.len();
        acc.extend_from_slice(chunk);
        if let Some(end) = find_header_end(&acc) {
            // `end` is an offset into `acc`; only consume the part that lies
            // within the current buffered chunk, leaving the rest for the
            // relay below.
            reader.consume(end.saturating_sub(prior));
            acc.truncate(end);
            return Some(String::from_utf8_lossy(&acc).into_owned());
        }
        reader.consume(chunk.len());
        if acc.len() > HEADER_CAP {
            return None;
        }
    }
}

/// Returns the byte index just past the first header terminator (`\r\n\r\n`
/// or, defensively, `\n\n`).
fn find_header_end(bytes: &[u8]) -> Option<usize> {
    bytes
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|index| index + 4)
        .or_else(|| bytes.windows(2).position(|window| window == b"\n\n").map(|index| index + 2))
}

fn rustls_server_config_for_host(host: &str) -> Result<ServerConfig> {
    let (cert_pem, key_pem) = ca::sign_leaf_certificate(host)?;

    let certs = rustls_pemfile::certs(&mut Cursor::new(cert_pem))
        .collect::<Result<Vec<_>, _>>()
        .with_context(|| format!("failed to parse leaf certificate for {host}"))?;

    let mut key_cursor = Cursor::new(key_pem);
    let private_key = rustls_pemfile::private_key(&mut key_cursor)
        .with_context(|| format!("failed to parse leaf private key for {host}"))?
        .context("no private key in generated leaf certificate palette")?;

    let config = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(certs, private_key)
        .with_context(|| format!("failed to configure TLS server for {host}"))?;

    Ok(config)
}

fn upstream_client_config() -> Result<ClientConfig> {
    let mut roots = RootCertStore::empty();
    roots.roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());

    let config = ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();

    Ok(config)
}

async fn handle(mut client: TcpStream, state: Arc<AppState>) -> Result<()> {
    let mut buffer = vec![0u8; 16 * 1024];
    let count = client.read(&mut buffer).await?;
    if count == 0 {
        return Ok(());
    }
    let request = String::from_utf8_lossy(&buffer[..count]);
    let host = connect_target(&request).unwrap_or_default();
    // A lock only gates while its lease is active; an expired lease must stop
    // gating even if no command has cleaned it up yet (auto-clear guarantee).
    let is_locked = state
        .lock_state
        .lock()
        .await
        .as_ref()
        .is_some_and(|lock| lock.locked && lock.unlock_at.map_or(true, |at| at > now_ms()));

    if is_locked {
        let rules = state.rules.read().unwrap_or_else(|e| e.into_inner());
        if policy::request_is_blocked(&request, &host, &rules) {
            info!(host = %host, "proxy blocked request");
            return reject(&mut client).await;
        }
    }

    let is_connect = request
        .lines()
        .next()
        .is_some_and(|line| line.to_ascii_uppercase().starts_with("CONNECT "));
    let target = if host.contains(':') || is_connect {
        host.clone()
    } else {
        format!("{host}:80")
    };
    let mut upstream = TcpStream::connect(target).await?;

    if is_connect {
        client
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await?;

        let host_name = host.split(':').next().unwrap_or(&host).to_string();
        let acceptor = TlsAcceptor::from(Arc::new(rustls_server_config_for_host(&host_name)?));
        let connector = TlsConnector::from(Arc::new(upstream_client_config()?));

        // Terminate the client TLS first so the *decrypted* request can be
        // inspected — this closes the "HTTPS is host-level only" WIP gap
        // (path/keyword/subreddit rules now apply to HTTPS too).
        let mut client_tls = acceptor.accept(client).await?;
        let mut reader = tokio::io::BufReader::new(&mut client_tls);

        if is_locked {
            let rules = state.rules.read().unwrap_or_else(|e| e.into_inner());
            if let Some(decrypted_request) = read_request_headers(&mut reader).await {
                if policy::request_is_blocked(&decrypted_request, &host_name, &rules) {
                    info!(
                        host = %host_name,
                        "proxy blocked HTTPS request (decrypted path/keyword/subreddit inspection)"
                    );
                    let _ = reader.get_mut().write_all(HTTP_403).await;
                    return Ok(());
                }
            }
        }

        let mut upstream_tls = connector.connect(host_name.clone().try_into()?, upstream).await?;
        // `reader` forwards any bytes already buffered past the headers, then
        // relays both directions (BufReader wraps &mut client_tls).
        let _ = tokio::io::copy_bidirectional(&mut reader, &mut upstream_tls).await;
        return Ok(());
    }

    upstream.write_all(&buffer[..count]).await?;
    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
    Ok(())
}

pub fn spawn(state: Arc<AppState>) {
    tokio::spawn(async move {
        let address = std::env::var("MINDGATE_PROXY_ADDRESS")
            .unwrap_or_else(|_| DEFAULT_ADDRESS.to_string());
        let listener = match TcpListener::bind(&address).await {
            Ok(listener) => listener,
            Err(error) => {
                state.proxy_running.store(false, std::sync::atomic::Ordering::Release);
                warn!(%error, address = %address, "proxy failed to bind");
                return;
            }
        };
        state.proxy_running.store(true, std::sync::atomic::Ordering::Release);
        info!(address = %address, "MindGate proxy listening");
        loop {
            match listener.accept().await {
                Ok((stream, _)) => {
                    let state = Arc::clone(&state);
                    tokio::spawn(async move {
                        if let Err(error) = handle(stream, state).await {
                            tracing::debug!(%error, "proxy connection ended");
                        }
                    });
                }
                Err(error) => warn!(%error, "proxy accept failed"),
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::connect_target;

    #[test]
    fn reads_connect_target() {
        assert_eq!(
            connect_target("CONNECT example.com:443 HTTP/1.1\r\n\r\n"),
            Some("example.com:443".into())
        );
    }

    #[test]
    fn reads_http_proxy_target() {
        assert_eq!(
            connect_target("GET http://example.com/foo HTTP/1.1\r\nHost: example.com\r\n\r\n"),
            Some("example.com".into())
        );
    }
}