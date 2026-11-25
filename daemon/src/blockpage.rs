//! Block-page server, `127.0.0.1` only, no control endpoints.
//!
//! Chromium's default search provider is pointed here by policy, so every
//! address-bar search arrives as `GET /search?q=...`. If the text matches a
//! keyword rule the amber MindGate page is shown; otherwise the browser is
//! redirected to the real search engine. Nothing else is served.

use crate::{lock, logbook, rules};
use mindgate_common::format_duration_ms;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

pub const PORT: u16 = 5380;
const MAX_REQUEST: usize = 8192;

pub fn search_engine_url() -> String {
    std::env::var("MINDGATE_SEARCH_URL")
        .unwrap_or_else(|_| "https://www.google.com/search?q=".to_string())
}

/// The search URL Chromium policy points the address bar at.
pub fn policy_search_url() -> String {
    format!("http://127.0.0.1:{PORT}/search?q={{searchTerms}}")
}

pub fn spawn(running: Arc<AtomicBool>) {
    tokio::spawn(async move {
        loop {
            let address = SocketAddr::from((Ipv4Addr::LOCALHOST, PORT));
            match TcpListener::bind(address).await {
                Ok(listener) => {
                    running.store(true, Ordering::Release);
                    tracing::info!(%address, "block page server listening");
                    loop {
                        match listener.accept().await {
                            Ok((stream, _)) => {
                                tokio::spawn(handle(stream));
                            }
                            Err(error) => {
                                tracing::warn!(error = %error, "block page accept failed");
                                break;
                            }
                        }
                    }
                }
                Err(error) => {
                    tracing::error!(error = %error, "block page server could not bind");
                }
            }
            running.store(false, Ordering::Release);
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
    });
}

async fn handle(mut stream: TcpStream) {
    let mut buffer = vec![0u8; MAX_REQUEST];
    let mut filled = 0;
    let read = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match stream.read(&mut buffer[filled..]).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    filled += n;
                    if buffer[..filled].windows(4).any(|w| w == b"\r\n\r\n") || filled == MAX_REQUEST {
                        break;
                    }
                }
            }
        }
    })
    .await;
    if read.is_err() || filled == 0 {
        return;
    }
    let text = String::from_utf8_lossy(&buffer[..filled]).into_owned();
    let response = respond(&text);
    let _ = stream.write_all(&response).await;
    let _ = stream.shutdown().await;
}

/// Build the full HTTP response for a raw request.
pub fn respond(raw_request: &str) -> Vec<u8> {
    let first_line = raw_request.lines().next().unwrap_or("");
    let mut parts = first_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("/");
    if method != "GET" && method != "HEAD" {
        return http(405, "Method Not Allowed", &[], "Method not allowed");
    }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if path != "/search" {
        return http(
            200,
            "OK",
            &[("Content-Type", "text/html; charset=utf-8")],
            &page("MindGate", "<p>MindGate block page server.</p>"),
        );
    }
    let raw_q = query_param(query, "q").unwrap_or_default();
    if let Some(rule) = rules::match_search(&raw_q) {
        logbook::record_deduped(
            &format!("bar:{raw_q}"),
            "address-bar",
            "block",
            &format!("search matched {:?} rule `{}`", rule.kind, rule.value),
        );
        let remaining = format_duration_ms(lock::global().remaining_ms());
        let body = format!(
            "<p class=\"big\">That search is blocked.</p>\
             <p>It matched your {} rule <b>{}</b>.</p>\
             <p class=\"dim\">Your lock ends in {}. Take a breath, then do something else.</p>",
            html_escape(&format!("{:?}", rule.kind).to_lowercase()),
            html_escape(&rule.value),
            html_escape(&remaining)
        );
        return http(
            200,
            "OK",
            &[
                ("Content-Type", "text/html; charset=utf-8"),
                ("Cache-Control", "no-store"),
            ],
            &page("Blocked by MindGate", &body),
        );
    }
    // Not blocked: forward the still-encoded query to the real engine.
    let location = format!("{}{}", search_engine_url(), raw_q_encoded(query));
    http(302, "Found", &[("Location", location.as_str()), ("Cache-Control", "no-store")], "")
}

/// Percent-decoded value of `name` in a query string.
pub fn query_param(query: &str, name: &str) -> Option<String> {
    query.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        (key == name).then(|| percent_decode(&value.replace('+', " ")))
    })
}

/// The still-encoded `q` value, exactly as the browser sent it.
fn raw_q_encoded(query: &str) -> String {
    query
        .split('&')
        .find_map(|pair| pair.strip_prefix("q="))
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_control() && *c != ' ' && *c != '\r' && *c != '\n')
        .collect()
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            ) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn html_escape(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn http(code: u16, reason: &str, headers: &[(&str, &str)], body: &str) -> Vec<u8> {
    let mut out = format!("HTTP/1.1 {code} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n", body.len());
    for (name, value) in headers {
        out.push_str(&format!("{name}: {value}\r\n"));
    }
    out.push_str("\r\n");
    out.push_str(body);
    out.into_bytes()
}

fn page(title: &str, body: &str) -> String {
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>{title}</title>\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <style>body{{margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;\
         background:#1a1206;color:#ffd9a0;font-family:system-ui,sans-serif;text-align:center}}\
         main{{max-width:34rem;padding:2rem}}h1{{color:#ff9a1f;letter-spacing:.08em;font-size:1rem;text-transform:uppercase}}\
         .big{{font-size:1.8rem;color:#ffb347;margin:.5rem 0}}.dim{{opacity:.7}}b{{color:#ff9a1f}}</style></head>\
         <body><main><h1>MindGate</h1>{body}</main></body></html>"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_parsing() {
        assert_eq!(query_param("q=porn%20hub&x=1", "q").unwrap(), "porn hub");
        assert_eq!(query_param("x=1&q=a+b", "q").unwrap(), "a b");
        assert!(query_param("x=1", "q").is_none());
    }

    #[test]
    fn unblocked_search_redirects_to_engine() {
        let _guard = crate::TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("MINDGATE_SEARCH_URL", "https://engine.test/s?q=");
        let response = String::from_utf8(respond("GET /search?q=rust%20lang HTTP/1.1\r\n\r\n")).unwrap();
        assert!(response.starts_with("HTTP/1.1 302"));
        assert!(response.contains("Location: https://engine.test/s?q=rust%20lang\r\n"));
    }

    #[test]
    fn redirect_cannot_inject_headers() {
        let response = String::from_utf8(respond("GET /search?q=a%0d%0aSet-Cookie:x HTTP/1.1\r\n\r\n")).unwrap();
        // The encoded CR/LF stay encoded in the Location header.
        assert!(!response.contains("\r\nSet-Cookie"));
    }

    #[test]
    fn only_get_and_no_control_paths() {
        assert!(String::from_utf8(respond("POST /search HTTP/1.1\r\n\r\n")).unwrap().starts_with("HTTP/1.1 405"));
        let page = String::from_utf8(respond("GET /lock?d=1m HTTP/1.1\r\n\r\n")).unwrap();
        assert!(page.starts_with("HTTP/1.1 200") && page.contains("block page server"));
    }

    #[test]
    fn escapes_html() {
        assert_eq!(html_escape("<b>&\""), "&lt;b&gt;&amp;&quot;");
    }
}
