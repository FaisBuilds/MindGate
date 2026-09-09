//! Small local forward proxy for the v2 MVP.
//!
//! It deliberately keeps no browsing history. It only reads the request line
//! and Host header long enough to apply the current block list. HTTPS CONNECT
//! traffic is passed through as a tunnel; full TLS interception and CA setup
//! are a later slice.

use crate::{ca, AppState};
use anyhow::{Context, Result};
use rustls::{ClientConfig, RootCertStore, ServerConfig};
use std::io::Cursor;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::{TlsAcceptor, TlsConnector};
use tracing::{info, warn};

pub const DEFAULT_ADDRESS: &str = "127.0.0.1:8080";

fn env_list(name: &str) -> Vec<String> {
    std::env::var(name)
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| value.trim_start_matches("*.").to_ascii_lowercase())
        .collect()
}

fn normalize_host(host: &str) -> String {
    host
        .split_once(':')
        .map(|(host, _)| host)
        .unwrap_or(host)
        .trim_matches(['[', ']'])
        .to_ascii_lowercase()
}

fn normalize_path(path: &str) -> String {
    let path = path.trim();
    let path = path.strip_prefix("http://").unwrap_or(path);
    let path = path.strip_prefix("https://").unwrap_or(path);
    let path = path.split(['?', '#']).next().unwrap_or(path);
    let path = path
        .split_once('/')
        .map(|(_, remainder)| format!("/{remainder}"))
        .unwrap_or_else(|| "/".to_string());
    path.to_ascii_lowercase()
}

fn blocked_hosts() -> Vec<String> {
    env_list("MINDGATE_BLOCK_DOMAINS")
}

fn host_is_blocked(host: &str, blocked: &[String]) -> bool {
    let host = normalize_host(host);
    blocked
        .iter()
        .any(|rule| {
            let rule = rule.trim_matches('/').to_ascii_lowercase();
            host == rule || host.ends_with(&format!(".{rule}"))
        })
}

fn path_is_blocked(path: &str, blocked: &[String]) -> bool {
    let path = normalize_path(path);
    blocked.iter().any(|rule| {
        let rule = rule.trim_matches('/').to_ascii_lowercase();
        if rule.is_empty() {
            return false;
        }
        let prefixed = format!("/{rule}");
        path == prefixed || path.starts_with(&format!("{prefixed}/"))
    })
}

fn keyword_is_blocked(url: &str, blocked: &[String]) -> bool {
    let url = url.to_ascii_lowercase();
    blocked.iter().any(|rule| {
        let rule = rule.to_ascii_lowercase();
        !rule.is_empty() && url.contains(&rule)
    })
}

fn subreddit_is_blocked(url: &str, blocked: &[String]) -> bool {
    let url = url.to_ascii_lowercase();
    blocked.iter().any(|rule| {
        let rule = rule.trim_matches('/').trim_start_matches("r/").to_ascii_lowercase();
        !rule.is_empty() && (url.contains(&format!("/r/{rule}")) || url.contains(&format!("r/{rule}")))
    })
}

fn request_host(request: &str) -> Option<String> {
    let first_line = request.lines().next()?;
    let mut parts = first_line.split_whitespace();
    let method = parts.next()?;
    let target = parts.next()?;
    if method.eq_ignore_ascii_case("CONNECT") {
        return Some(target.to_string());
    }
    request
        .lines()
        .find_map(|line| line.strip_prefix("Host:").or_else(|| line.strip_prefix("host:")))
        .map(|host| host.trim().to_string())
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
    request_host(request)
}

fn request_url(request: &str, host_hint: &str) -> String {
    let first_line = request.lines().next().unwrap_or_default();
    let mut parts = first_line.split_whitespace();
    let method = parts.next().unwrap_or_default();
    let target = parts.next().unwrap_or_default();

    if method.eq_ignore_ascii_case("CONNECT") {
        return host_hint.to_string();
    }

    if target.starts_with("http://") || target.starts_with("https://") {
        return target.to_string();
    }

    let host = request_host(request).unwrap_or_else(|| host_hint.to_string());
    if target.starts_with('/') || target.is_empty() {
        format!("http://{host}{target}")
    } else {
        format!("http://{host}/{target}")
    }
}

fn request_is_blocked(request: &str, host: &str) -> bool {
    let url = request_url(request, host);
    let host_rules = blocked_hosts();
    let path_rules = env_list("MINDGATE_BLOCK_PATHS");
    let keyword_rules = env_list("MINDGATE_BLOCK_KEYWORDS");
    let subreddit_rules = env_list("MINDGATE_BLOCK_SUBREDDITS");

    host_is_blocked(host, &host_rules)
        || path_is_blocked(&url, &path_rules)
        || keyword_is_blocked(&url, &keyword_rules)
        || subreddit_is_blocked(&url, &subreddit_rules)
}

async fn reject(stream: &mut TcpStream) -> Result<()> {
    stream
        .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
        .await?;
    Ok(())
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
    let is_locked = state
        .lock_state
        .lock()
        .await
        .as_ref()
        .is_some_and(|lock| lock.locked);

    if is_locked && request_is_blocked(&request, &host) {
        info!(host = %host, "proxy blocked request");
        return reject(&mut client).await;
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

        let mut client_tls = acceptor.accept(client).await?;
        let mut upstream_tls = connector.connect(host_name.clone().try_into()?, upstream).await?;
        let _ = tokio::io::copy_bidirectional(&mut client_tls, &mut upstream_tls).await;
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
    use super::{host_is_blocked, keyword_is_blocked, path_is_blocked, request_host, request_is_blocked, subreddit_is_blocked};

    #[test]
    fn matches_domains_and_subdomains() {
        let rules = vec!["example.com".to_string()];
        assert!(host_is_blocked("example.com:443", &rules));
        assert!(host_is_blocked("www.example.com", &rules));
        assert!(!host_is_blocked("notexample.com", &rules));
    }

    #[test]
    fn reads_connect_host() {
        assert_eq!(request_host("CONNECT example.com:443 HTTP/1.1\r\n\r\n"), Some("example.com:443".into()));
    }

    #[test]
    fn matches_path_keyword_and_subreddit_rules() {
        std::env::set_var("MINDGATE_BLOCK_DOMAINS", "reddit.com");
        std::env::set_var("MINDGATE_BLOCK_PATHS", "/search");
        std::env::set_var("MINDGATE_BLOCK_KEYWORDS", "facebook");
        std::env::set_var("MINDGATE_BLOCK_SUBREDDITS", "askscience");

        let path_rules = vec!["/search".to_string()];
        let keyword_rules = vec!["facebook".to_string()];
        let subreddit_rules = vec!["askscience".to_string()];

        let request = "GET http://reddit.com/r/askscience/new HTTP/1.1\r\nHost: reddit.com\r\n\r\n";
        assert!(path_is_blocked("http://example.com/search?q=test", &path_rules));
        assert!(keyword_is_blocked("https://example.com/search?query=facebook", &keyword_rules));
        assert!(subreddit_is_blocked(request, &subreddit_rules));
        assert!(request_is_blocked(request, "reddit.com"));

        let _ = std::env::remove_var("MINDGATE_BLOCK_DOMAINS");
        let _ = std::env::remove_var("MINDGATE_BLOCK_PATHS");
        let _ = std::env::remove_var("MINDGATE_BLOCK_KEYWORDS");
        let _ = std::env::remove_var("MINDGATE_BLOCK_SUBREDDITS");
    }
}