use anyhow::Result;
use hickory_resolver::TokioAsyncResolver;
use hickory_server::authority::MessageResponseBuilder;
use hickory_server::proto::op::{Header, Message, MessageType, OpCode, Query, ResponseCode};
use hickory_server::proto::rr::{Name, Record, RecordType};
use hickory_server::server::{
    Request, RequestHandler, ResponseHandler, ResponseInfo, ServerFuture,
};
use crate::{logbook, rules};
use hickory_resolver::config::{NameServerConfigGroup, ResolverConfig, ResolverOpts};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use tokio::sync::RwLock;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use std::time::Duration;
use tokio::net::UdpSocket;

pub const PRIMARY_PORT: u16 = 15353;
pub const FALLBACK_PORT: u16 = 5354;
const DNS_TIMEOUT: Duration = Duration::from_secs(2);
const TCP_IDLE_TIMEOUT: Duration = Duration::from_secs(5);

pub fn nft_rules(resolver_port: u16) -> String {
    format!(
        "destroy table inet mindgate\ntable inet mindgate {{\n\
         chain output_nat {{ type nat hook output priority dstnat; policy accept;\n\
             meta skuid 0 return\n\
             udp dport 53 redirect to :{resolver_port}\n\
             tcp dport 53 redirect to :{resolver_port}\n\
         }}\n\
         chain output_filter {{ type filter hook output priority filter; policy accept;\n\
             meta skuid 0 return\n\
             tcp dport 853 reject\n\
         }}\n\
         }}\n"
    )
}

/// Does `nft list table inet mindgate` output contain every rule we install
/// for `port`? (nft normalises spacing, so match the parts.)
pub fn ruleset_is_current(listing: &str, port: u16) -> bool {
    let compact: String = listing.split_whitespace().collect::<Vec<_>>().join(" ");
    compact.contains(&format!("udp dport 53 redirect to :{port}"))
        && compact.contains(&format!("tcp dport 53 redirect to :{port}"))
        && compact.contains("tcp dport 853 reject")
}

#[derive(Clone)]
pub struct ResolverHealth {
    primary_tasks: Arc<AtomicUsize>,
    fallback_tasks: Arc<AtomicUsize>,
}

impl ResolverHealth {
    /// Health handle for a resolver running in another process (the
    /// one-shot repair): only the live probe decides.
    pub fn external() -> Self {
        Self {
            primary_tasks: Arc::new(AtomicUsize::new(1)),
            fallback_tasks: Arc::new(AtomicUsize::new(1)),
        }
    }

    pub fn primary_running(&self) -> bool {
        self.primary_tasks.load(Ordering::Acquire) == 1
    }

    pub fn fallback_running(&self) -> bool {
        self.fallback_tasks.load(Ordering::Acquire) == 1
    }

    pub async fn primary_healthy(&self) -> bool {
        self.primary_running() && probe(PRIMARY_PORT).await
    }

    pub async fn fallback_healthy(&self) -> bool {
        self.fallback_running() && probe(FALLBACK_PORT).await
    }
}

/// Name servers listed in a resolv.conf-style text, loopback ones removed
/// (a loopback upstream is the systemd-resolved stub or ourselves, and
/// asking either would loop back through the firewall redirect).
pub fn parse_nameservers(text: &str) -> Vec<IpAddr> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            let rest = line.strip_prefix("nameserver")?;
            rest.trim().split('%').next()?.parse::<IpAddr>().ok()
        })
        .filter(|ip| !ip.is_loopback() && !ip.is_unspecified())
        .collect()
}

/// The real upstream resolvers: /etc/resolv.conf unless it only points at
/// the local stub, in which case systemd-resolved's own upstream list.
fn upstream_ips() -> Vec<IpAddr> {
    for path in [
        "/etc/resolv.conf",
        "/run/systemd/resolve/resolv.conf",
        "/run/NetworkManager/no-stub-resolv.conf",
    ] {
        if let Ok(text) = std::fs::read_to_string(path) {
            let ips = parse_nameservers(&text);
            if !ips.is_empty() {
                return ips;
            }
        }
    }
    tracing::warn!("no upstream DNS server found; falling back to Quad9");
    vec![IpAddr::from([9, 9, 9, 9]), IpAddr::from([149, 112, 112, 112])]
}

fn build_resolver(ips: &[IpAddr]) -> TokioAsyncResolver {
    let group = NameServerConfigGroup::from_ips_clear(ips, 53, true);
    let mut opts = ResolverOpts::default();
    opts.timeout = Duration::from_secs(3);
    opts.attempts = 2;
    TokioAsyncResolver::tokio(ResolverConfig::from_parts(None, vec![], group), opts)
}

#[derive(Clone)]
struct BlockHandler {
    static_only: bool,
    resolver: Arc<RwLock<TokioAsyncResolver>>,
}

impl BlockHandler {
    fn new(static_only: bool) -> Result<Self> {
        let ips = upstream_ips();
        let resolver = Arc::new(RwLock::new(build_resolver(&ips)));
        // Follow network changes (Wi-Fi, VPN) by re-reading the upstream list.
        let shared = resolver.clone();
        tokio::spawn(async move {
            let mut current = ips;
            loop {
                tokio::time::sleep(Duration::from_secs(20)).await;
                let latest = upstream_ips();
                if latest != current {
                    *shared.write().await = build_resolver(&latest);
                    current = latest;
                }
            }
        });
        Ok(Self {
            static_only,
            resolver,
        })
    }
}

#[async_trait::async_trait]
impl RequestHandler for BlockHandler {
    async fn handle_request<R: ResponseHandler>(
        &self,
        request: &Request,
        mut response_handle: R,
    ) -> ResponseInfo {
        let query = request.query();
        let query_name = query
            .name()
            .to_string()
            .trim_end_matches('.')
            .to_ascii_lowercase();

        if request.op_code() != OpCode::Query || request.message_type() != MessageType::Query {
            return send_no_records(request, response_handle, ResponseCode::NotImp).await;
        }
        if query_name == "mindgate-health.invalid" {
            return send_no_records(request, response_handle, ResponseCode::NoError).await;
        }

        let matched = if self.static_only {
            static_list_matches(&query_name)
        } else {
            rules::match_name(&query_name, false)
        };
        if let Some(rule) = matched {
            let layer = if self.static_only { "dns-static" } else { "dns" };
            logbook::record_deduped(
                &format!("{layer}:{query_name}"),
                layer,
                "block",
                &format!("{query_name} matched {:?} rule `{}`", rule.kind, rule.value),
            );
            return send_no_records(request, response_handle, ResponseCode::NXDomain).await;
        }

        let lookup = self
            .resolver
            .read()
            .await
            .lookup(query.name().clone(), query.query_type())
            .await;
        match lookup {
            Ok(lookup) => {
                let mut header = Header::response_from_request(request.header());
                header.set_recursion_available(true);
                let response_info = ResponseInfo::from(header.clone());
                let mut builder = MessageResponseBuilder::from_message_request(request);
                if let Some(edns) = request.edns() {
                    builder.edns(edns.clone());
                }
                let response = builder.build(
                    header,
                    lookup.record_iter(),
                    std::iter::empty::<&Record>(),
                    std::iter::empty(),
                    std::iter::empty(),
                );
                match response_handle.send_response(response).await {
                    Ok(info) => info,
                    Err(error) => {
                        tracing::debug!(error = %error, "could not send DNS response");
                        response_info
                    }
                }
            }
            Err(error) => {
                use hickory_resolver::error::ResolveErrorKind;
                // A genuine "no such name / no records" answer is passed on
                // as such; only transport failures become SERVFAIL.
                let code = match error.kind() {
                    ResolveErrorKind::NoRecordsFound { response_code, .. } => *response_code,
                    _ => ResponseCode::ServFail,
                };
                send_no_records(request, response_handle, code).await
            }
        }
    }
}

async fn send_no_records<R: ResponseHandler>(
    request: &Request,
    mut response_handle: R,
    response_code: ResponseCode,
) -> ResponseInfo {
    let mut header = Header::response_from_request(request.header());
    header.set_response_code(response_code);
    header.set_recursion_available(true);
    let response_info = ResponseInfo::from(header.clone());
    let mut builder = MessageResponseBuilder::from_message_request(request);
    if let Some(edns) = request.edns() {
        builder.edns(edns.clone());
    }
    match response_handle
        .send_response(builder.build_no_records(header))
        .await
    {
        Ok(info) => info,
        Err(error) => {
            tracing::debug!(error = %error, "could not send DNS response");
            response_info
        }
    }
}

/// File the daemon keeps up to date with the blocked domains (one per line,
/// empty when no lock runs). The fallback resolver reads only this file, so
/// the part that can crash is tiny and shares nothing with the main one.
pub fn static_list_path() -> std::path::PathBuf {
    mindgate_common::state_dir().join("static-blocklist.txt")
}

fn static_list_matches(name: &str) -> Option<mindgate_common::Rule> {
    let text = std::fs::read_to_string(static_list_path()).ok()?;
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .find(|domain| mindgate_common::domain_matches(domain, name))
        .map(|domain| mindgate_common::Rule {
            kind: mindgate_common::RuleKind::Domain,
            value: domain.to_string(),
        })
}

/// Domains the fallback resolver should block right now.
pub fn static_list_text(domains: &[String]) -> String {
    domains.join("\n") + if domains.is_empty() { "" } else { "\n" }
}

/// Entry point of `mindgated static-dns`: the fallback resolver as its own
/// process. Dies with its parent.
pub async fn run_static_only() -> Result<()> {
    unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) };
    let running = Arc::new(AtomicUsize::new(0));
    start_mode(FALLBACK_PORT, true, running.clone());
    if running.load(Ordering::Acquire) != 1 {
        anyhow::bail!("the fallback resolver could not start");
    }
    std::future::pending::<()>().await;
    Ok(())
}

pub fn spawn() -> ResolverHealth {
    let primary_tasks = Arc::new(AtomicUsize::new(0));
    let fallback_tasks = Arc::new(AtomicUsize::new(0));
    start_mode(PRIMARY_PORT, false, primary_tasks.clone());
    supervise_fallback(fallback_tasks.clone());
    ResolverHealth {
        primary_tasks,
        fallback_tasks,
    }
}

/// Run the fallback resolver as a child process and restart it if it dies.
fn supervise_fallback(alive: Arc<AtomicUsize>) {
    tokio::spawn(async move {
        loop {
            let exe = std::env::current_exe().unwrap_or_else(|_| "mindgated".into());
            match tokio::process::Command::new(exe)
                .arg("static-dns")
                .kill_on_drop(true)
                .spawn()
            {
                Ok(mut child) => {
                    alive.store(1, Ordering::Release);
                    let status = child.wait().await;
                    alive.store(0, Ordering::Release);
                    tracing::error!(?status, "static fallback resolver exited; restarting");
                }
                Err(error) => {
                    tracing::error!(error = %error, "could not start the static fallback resolver");
                }
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    });
}

fn start_mode(port: u16, static_only: bool, task_count: Arc<AtomicUsize>) {
    let handler = match BlockHandler::new(static_only) {
        Ok(handler) => handler,
        Err(error) => {
            tracing::error!(port, error = %error, "DNS resolver could not initialize");
            return;
        }
    };

    let mut server = ServerFuture::new(handler);
    // IPv4 loopback is required; IPv6 loopback is best effort (a machine with
    // IPv6 disabled has no ::1 to bind).
    for (ip, required) in [
        (IpAddr::from(Ipv4Addr::LOCALHOST), true),
        (IpAddr::from(Ipv6Addr::LOCALHOST), false),
    ] {
        let address = SocketAddr::new(ip, port);
        let bound = (|| -> std::io::Result<(std::net::UdpSocket, std::net::TcpListener)> {
            let udp = std::net::UdpSocket::bind(address)?;
            let tcp = std::net::TcpListener::bind(address)?;
            udp.set_nonblocking(true)?;
            tcp.set_nonblocking(true)?;
            Ok((udp, tcp))
        })();
        match bound {
            Ok((udp, tcp)) => {
                if let Err(error) = server.register_socket_std(udp) {
                    tracing::error!(port, error = %error, "DNS resolver UDP registration failed");
                    return;
                }
                if let Err(error) = server.register_listener_std(tcp, TCP_IDLE_TIMEOUT) {
                    tracing::error!(port, error = %error, "DNS resolver TCP registration failed");
                    return;
                }
            }
            Err(error) if required => {
                tracing::error!(port, %address, error = %error, "DNS resolver bind failed");
                return;
            }
            Err(error) => {
                tracing::warn!(port, %address, error = %error, "IPv6 DNS resolver not available; continuing on IPv4");
            }
        }
    }

    task_count.store(1, Ordering::Release);
    let mode = if static_only {
        "static DNS fallback"
    } else {
        "primary DNS resolver"
    };
    tracing::info!(port, mode, "DNS resolver started");

    tokio::spawn(async move {
        if let Err(error) = server.block_until_done().await {
            tracing::error!(port, mode, error = %error, "DNS resolver failed");
        }
        task_count.store(0, Ordering::Release);
        tracing::error!(port, mode, "DNS resolver stopped");
    });
}

async fn probe(port: u16) -> bool {
    let query = match health_query() {
        Some(query) => query,
        None => return false,
    };
    let Ok(socket) = UdpSocket::bind("127.0.0.1:0").await else {
        return false;
    };
    if socket
        .send_to(&query, SocketAddr::from((Ipv4Addr::LOCALHOST, port)))
        .await
        .is_err()
    {
        return false;
    }

    let mut response = [0u8; 512];
    match tokio::time::timeout(DNS_TIMEOUT, socket.recv_from(&mut response)).await {
        Ok(Ok((length, _))) => Message::from_vec(&response[..length]).is_ok_and(|message| {
            message.id() == 0x4d47 && message.response_code() == ResponseCode::NoError
        }),
        _ => false,
    }
}

fn health_query() -> Option<Vec<u8>> {
    let mut message = Message::new();
    message.set_id(0x4d47);
    message.set_message_type(MessageType::Query);
    message.set_op_code(OpCode::Query);
    message.set_recursion_desired(true);
    message.add_query(Query::query(
        Name::from_ascii("mindgate-health.invalid.").ok()?,
        RecordType::A,
    ));
    message.to_vec().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nft_rules_redirect_dns_and_block_dot_for_root_and_user_traffic() {
        let rules = nft_rules(PRIMARY_PORT);
        assert!(rules.contains("udp dport 53 redirect to :15353"));
        assert!(rules.contains("tcp dport 53 redirect to :15353"));
        assert!(rules.contains("tcp dport 853 reject"));
        assert!(rules.contains("meta skuid 0 return"));
        assert!(rules.contains("hook output"));
        assert!(!rules.contains("hook prerouting"));
    }

    #[test]
    fn ruleset_check_detects_missing_or_wrong_rules() {
        let good = "table inet mindgate {\n chain output_nat {\n udp dport 53 redirect to :15353\n tcp dport 53 redirect to :15353\n }\n chain output_filter {\n tcp dport 853 reject\n }\n}";
        assert!(ruleset_is_current(good, 15353));
        assert!(!ruleset_is_current(good, 5354));
        assert!(!ruleset_is_current(&good.replace("tcp dport 853 reject", ""), 15353));
    }

    #[test]
    fn health_query_is_a_valid_single_question_dns_packet() {
        let query = Message::from_vec(&health_query().unwrap()).unwrap();
        assert_eq!(query.id(), 0x4d47);
        assert_eq!(
            query.queries()[0].name().to_ascii(),
            "mindgate-health.invalid."
        );
    }

    #[test]
    fn upstream_parsing_skips_loopback_stub() {
        let text = "# comment\nnameserver 127.0.0.53\nnameserver 192.168.1.1\nnameserver fe80::1%eth0\nsearch lan\n";
        let ips = parse_nameservers(text);
        assert_eq!(ips.len(), 2);
        assert_eq!(ips[0], "192.168.1.1".parse::<IpAddr>().unwrap());
        assert!(parse_nameservers("nameserver 127.0.0.53\n").is_empty());
    }
}
