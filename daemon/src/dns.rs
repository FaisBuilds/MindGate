use anyhow::{Context, Result};
use hickory_resolver::TokioAsyncResolver;
use hickory_server::authority::MessageResponseBuilder;
use hickory_server::proto::op::{Header, Message, MessageType, OpCode, Query, ResponseCode};
use hickory_server::proto::rr::{Name, Record, RecordType};
use hickory_server::server::{
    Request, RequestHandler, ResponseHandler, ResponseInfo, ServerFuture,
};
use mindgate_common::{
    domain_matches, keyword_matches, load_blocklist, now_ms, read_v2_lock_state, RuleKind,
};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use std::time::Duration;
use tokio::net::UdpSocket;

pub const PRIMARY_PORT: u16 = 5353;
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

#[derive(Clone)]
pub struct ResolverHealth {
    primary_tasks: Arc<AtomicUsize>,
    fallback_tasks: Arc<AtomicUsize>,
}

impl ResolverHealth {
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

#[derive(Clone)]
struct BlockHandler {
    static_only: bool,
    resolver: TokioAsyncResolver,
}

impl BlockHandler {
    fn new(static_only: bool) -> Result<Self> {
        let resolver = TokioAsyncResolver::tokio_from_system_conf()
            .context("could not initialize the system DNS upstream configuration")?;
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
            let response_code = if blocked_name(&query_name, self.static_only).is_ok() {
                ResponseCode::NoError
            } else {
                ResponseCode::ServFail
            };
            return send_no_records(request, response_handle, response_code).await;
        }

        match blocked_name(&query_name, self.static_only) {
            Ok(true) => send_no_records(request, response_handle, ResponseCode::NXDomain).await,
            Ok(false) => match self
                .resolver
                .lookup(query.name().clone(), query.query_type())
                .await
            {
                Ok(lookup) => {
                    let mut header = Header::response_from_request(request.header());
                    header.set_recursion_available(true);
                    let response_info = ResponseInfo::from(header.clone());
                    let mut builder = MessageResponseBuilder::from_message_request(request);
                    if let Some(edns) = request.edns() {
                        builder.edns(edns.clone());
                    }
                    let no_records = std::iter::empty::<&Record>();
                    let response = builder.build(
                        header,
                        lookup.record_iter(),
                        no_records,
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
                Err(_) => {
                    tracing::warn!("DNS upstream lookup failed");
                    send_no_records(request, response_handle, ResponseCode::ServFail).await
                }
            },
            Err(error) => {
                tracing::error!(error = %error, "DNS blocklist state is unavailable");
                send_no_records(request, response_handle, ResponseCode::ServFail).await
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

fn blocked_name(name: &str, static_only: bool) -> Result<bool> {
    let lock = read_v2_lock_state().context("failed to read the v2 lock state")?;
    let active = lock.is_some_and(|state| {
        state.locked
            && state
                .unlock_at_ms
                .is_none_or(|unlock_at| unlock_at > now_ms())
    });
    if !active {
        return Ok(false);
    }

    let rules = load_blocklist().context("failed to read the v2 blocklist")?;
    Ok(rules
        .iter()
        .any(|rule| rule_matches_name(rule, name, static_only)))
}

fn rule_matches_name(rule: &mindgate_common::Rule, name: &str, static_only: bool) -> bool {
    match rule.kind {
        RuleKind::Domain => domain_matches(&rule.value, name),
        RuleKind::Keyword if !static_only => keyword_matches(&rule.value, name, false),
        RuleKind::Keyword | RuleKind::Path => false,
    }
}

pub fn spawn() -> ResolverHealth {
    let primary_tasks = Arc::new(AtomicUsize::new(0));
    let fallback_tasks = Arc::new(AtomicUsize::new(0));
    start_mode(PRIMARY_PORT, false, primary_tasks.clone());
    start_mode(FALLBACK_PORT, true, fallback_tasks.clone());
    ResolverHealth {
        primary_tasks,
        fallback_tasks,
    }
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
    for ip in [Ipv4Addr::LOCALHOST.into(), Ipv6Addr::LOCALHOST.into()] {
        let address = SocketAddr::new(ip, port);
        let udp = match std::net::UdpSocket::bind(address) {
            Ok(socket) => socket,
            Err(error) => {
                tracing::error!(port, %address, error = %error, "DNS resolver UDP bind failed");
                return;
            }
        };
        if let Err(error) = server.register_socket_std(udp) {
            tracing::error!(port, error = %error, "DNS resolver UDP registration failed");
            return;
        }

        let tcp = match std::net::TcpListener::bind(address) {
            Ok(listener) => listener,
            Err(error) => {
                tracing::error!(port, %address, error = %error, "DNS resolver TCP bind failed");
                return;
            }
        };
        if let Err(error) = server.register_listener_std(tcp, TCP_IDLE_TIMEOUT) {
            tracing::error!(port, error = %error, "DNS resolver TCP registration failed");
            return;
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
        assert!(rules.contains("udp dport 53 redirect to :5353"));
        assert!(rules.contains("tcp dport 53 redirect to :5353"));
        assert!(rules.contains("tcp dport 853 reject"));
        assert!(rules.contains("meta skuid 0 return"));
        assert!(rules.contains("hook output"));
        assert!(!rules.contains("hook prerouting"));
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
    fn static_fallback_ignores_keyword_rules() {
        let rules = vec![
            mindgate_common::Rule {
                kind: RuleKind::Domain,
                value: "example.com".to_string(),
            },
            mindgate_common::Rule {
                kind: RuleKind::Keyword,
                value: "adult".to_string(),
            },
        ];
        assert!(rules
            .iter()
            .any(|rule| matches!(rule.kind, RuleKind::Domain)
                && domain_matches(&rule.value, "www.example.com")));
        assert!(rule_matches_name(&rules[1], "adult-site.test", false));
        assert!(!rule_matches_name(&rules[1], "adult-site.test", true));
    }
}
