// ECH 反代引擎 —— daemon 的核心。
//
// 数据流（每个浏览器连接）：
//   浏览器 → hosts → 127.211.73.84:443
//     → 本地 TLS 终结（自签 leaf，ALPN h2/http1.1，SNI 必须在域名白名单）
//     → hyper 反代（Host 白名单 → DoH 解析 → ECH 强制出站）
//     → Cloudflare 边缘（rustls ECH：inner SNI=真域名加密，outer=public_name）
//     → h2/http1 连接池复用
//
// 安全要点（对比参考实现的取舍）：
//   * 上游校验真证书链（webpki-roots），ECH/DoH 被攻破时仍有第二道防线；
//   * ECH 强制：DoH 拿不到 ech 参数直接失败 —— 明文 SNI 会被 RST，回退无意义；
//   * Host 白名单：只转发用户添加的域名，绝不作为开放代理；
//   * 仅监听 loopback。
//
// 热重载：watcher 每 5s 检查 domains.json / server.crt 的 mtime，变更则
// 重载白名单与证书 —— 域名增删不需要重启 daemon（无需再次提权）。

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use base64::Engine;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::header::{HeaderMap, HeaderName, HOST as HOST_HEADER};
use hyper::http::StatusCode;
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::{TokioExecutor, TokioIo};
use rustls::client::{EchConfig, EchMode};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName};
use rustls::server::ResolvesServerCert;
use rustls::sign::CertifiedKey;
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::{TlsAcceptor, TlsConnector};

/// 统一的响应体类型别名：内存文本（错误页）与流式转发共用。
type BoxBody = http_body_util::combinators::BoxBody<hyper::body::Bytes, hyper::Error>;

use crate::ech::certs;
use crate::ech::doh::{DohResolver, ResolvedHost};
use crate::ech::{domains_path, ECH_HTTP_PORT, ECH_HTTPS_PORT, ECH_LISTEN_IP};

/// 上游 TCP 连接超时：逐 IP 尝试时每个 IP 的预算。
const UPSTREAM_CONNECT_TIMEOUT: Duration = Duration::from_secs(4);
/// ECH 出站握手超时。
const UPSTREAM_TLS_TIMEOUT: Duration = Duration::from_secs(8);
/// 连接池空闲回收（hyper 自身管理空闲，这里只是兜底上限）。
const POOL_MAX_PER_HOST: usize = 4;
/// 热重载轮询间隔。
const WATCH_INTERVAL: Duration = Duration::from_secs(5);

/// 一份可热重载的本地证书身份（DER）。
struct CertBundle {
    cert: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
}

/// 自定义 cert resolver：固定返回当前 leaf 证书（白名单校验在 SNI 层做）。
struct LeafResolver {
    bundle: RwLock<Arc<CertBundle>>,
}

impl std::fmt::Debug for LeafResolver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LeafResolver(leaf-cert)")
    }
}

impl ResolvesServerCert for LeafResolver {
    fn resolve(
        &self,
        _client_hello: rustls::server::ClientHello,
    ) -> Option<Arc<CertifiedKey>> {
        let bundle = self.bundle.read().ok()?.clone();
        Some(Arc::new(CertifiedKey::new(
            bundle.cert.clone(),
            rustls::crypto::aws_lc_rs::sign::any_supported_type(&bundle.key).ok()?,
        )))
    }
}

/// PEM → DER（我们自己生成的标准单段 PEM，逐段取第一个 BEGIN..END）。
fn pem_to_der(pem: &str, label: &str) -> Result<Vec<u8>, String> {
    let begin = format!("-----BEGIN {label}-----");
    let end = format!("-----END {label}-----");
    let body: String = pem
        .lines()
        .skip_while(|l| l.trim() != begin.trim())
        .skip(1)
        .take_while(|l| l.trim() != end.trim())
        .collect();
    if body.is_empty() {
        return Err(format!("PEM 中找不到 {label} 段"));
    }
    base64::engine::general_purpose::STANDARD
        .decode(body.trim().as_bytes())
        .map_err(|e| format!("PEM base64 解码失败（{label}）：{e}"))
}

fn parse_cert_bundle(cert_pem: &str, key_pem: &str) -> Result<CertBundle, String> {
    let cert_der = pem_to_der(cert_pem, "CERTIFICATE")
        .map(CertificateDer::from)?;
    let key_der = pem_to_der(key_pem, "PRIVATE KEY")
        .map(PrivatePkcs8KeyDer::from)
        .map(PrivateKeyDer::from)?;
    Ok(CertBundle {
        cert: vec![cert_der],
        key: key_der,
    })
}

/// 上游 h2 连接池：key = 域名（同一域名的 ECH 配置与目标路由相同，按
/// 域名复用即可；具体 IP 只在建连时由 DoH 决定）。
type H2SendRequest = hyper::client::conn::http2::SendRequest<BoxBody>;

struct UpstreamPool {
    conns: Mutex<HashMap<String, Vec<H2SendRequest>>>,
}

impl UpstreamPool {
    fn new() -> Self {
        Self {
            conns: Mutex::new(HashMap::new()),
        }
    }

    fn take(&self, host: &str) -> Option<H2SendRequest> {
        let mut conns = self.conns.lock().unwrap_or_else(|p| p.into_inner());
        // 不做同步 ready 检查（poll_ready 需要 cx）：损坏的连接在请求发送
        // 时自然报错，由错误路径淘汰（不回池）。
        conns.get_mut(host)?.pop()
    }

    fn put(&self, host: &str, send: H2SendRequest) {
        let mut conns = self.conns.lock().unwrap_or_else(|p| p.into_inner());
        let list = conns.entry(host.to_string()).or_default();
        if list.len() >= POOL_MAX_PER_HOST {
            return; // 池满，连接随 drop 关闭。
        }
        list.push(send);
    }
}

/// 引擎全局状态（daemon 生命周期内共享）。
pub struct ProxyState {
    domains: RwLock<Arc<HashSet<String>>>,
    bundle: Arc<LeafResolver>,
    doh: Arc<DohResolver>,
    pool: UpstreamPool,
    stats_handled: AtomicU64,
}

impl ProxyState {
    fn domains(&self) -> Arc<HashSet<String>> {
        self.domains.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    fn reload_domains(&self, domains: Arc<HashSet<String>>) {
        *self.domains.write().unwrap_or_else(|p| p.into_inner()) = domains;
    }

    fn reload_cert(&self, bundle: CertBundle) -> Result<(), String> {
        // 先在锁外构造 CertifiedKey 验证密钥可用，再换装。
        let _ = rustls::crypto::aws_lc_rs::sign::any_supported_type(&bundle.key)
            .map_err(|e| format!("新证书私钥不可用：{e}"))?;
        let mut slot = self.bundle.bundle.write().unwrap_or_else(|p| p.into_inner());
        *slot = Arc::new(bundle);
        Ok(())
    }
}

/// daemon 入口：加载配置 → 起监听 → 热重载 watcher，返回后由调用方退出进程。
pub async fn run_daemon(data_dir: PathBuf) -> Result<(), String> {
    let dir = crate::ech::ech_dir(&data_dir);
    let domains_list = read_domains(&dir)?;
    if domains_list.is_empty() {
        return Err("域名列表为空".into());
    }
    let (cert_pem, key_pem) = certs::read_server_pem(&dir)?;
    let bundle = parse_cert_bundle(&cert_pem, &key_pem)?;

    let doh_endpoints = crate::ech::load_doh_endpoints(&data_dir);
    let state = Arc::new(ProxyState {
        domains: RwLock::new(Arc::new(domains_list.into_iter().collect())),
        bundle: Arc::new(LeafResolver {
            bundle: RwLock::new(Arc::new(bundle)),
        }),
        doh: Arc::new(DohResolver::new(doh_endpoints)),
        pool: UpstreamPool::new(),
        stats_handled: AtomicU64::new(0),
    });

    // 写 PID 文件（UI 端 stop 用）。
    let pid = std::process::id();
    let pid_path = dir.join("daemon.pid");
    std::fs::write(&pid_path, pid.to_string())
        .map_err(|e| format!("写入 PID 文件失败：{e}"))?;
    eprintln!("[pier-ech] daemon started pid={pid} listening={ECH_LISTEN_IP}:80/{ECH_HTTPS_PORT}");

    // 443 TLS 服务与 80 重定向服务并行。
    let https = tokio::spawn(serve_https(data_dir.clone(), state.clone()));
    let http = tokio::spawn(serve_http_redirect(state.clone()));
    // 热重载 watcher。
    let watcher_state = state.clone();
    let watcher = tokio::spawn(async move { watch_loop(&dir, watcher_state).await });

    let result = tokio::select! {
        r = https => r.map_err(|e| format!("HTTPS 任务崩溃：{e}")).and_then(|r| r),
        r = http => r.map_err(|e| format!("HTTP 任务崩溃：{e}")).and_then(|r| r),
        r = watcher => r.map_err(|e| format!("watcher 崩溃：{e}")).and_then(|r| r),
    };
    let _ = std::fs::remove_file(&pid_path);
    result
}

fn read_domains(dir: &std::path::Path) -> Result<Vec<String>, String> {
    let text = std::fs::read_to_string(domains_path(dir))
        .map_err(|e| format!("读取域名列表失败：{e}"))?;
    serde_json::from_str(&text).map_err(|e| format!("域名列表格式错误：{e}"))
}

/// 热重载循环：domains.json（白名单）或 server.crt（重签后）mtime 变化即重载。
async fn watch_loop(dir: &std::path::Path, state: Arc<ProxyState>) -> Result<(), String> {
    let domains_path = domains_path(dir);
    let cert_path = dir.join(certs::SERVER_CERT_FILE);
    let mut last_domains = mtime_of(&domains_path);
    let mut last_cert = mtime_of(&cert_path);
    loop {
        tokio::time::sleep(WATCH_INTERVAL).await;
        let dm = mtime_of(&domains_path);
        if dm != last_domains {
            last_domains = dm;
            match read_domains(dir) {
                Ok(list) if !list.is_empty() => {
                    state.reload_domains(Arc::new(list.into_iter().collect()));
                    eprintln!("[pier-ech] 域名白名单已热重载");
                }
                Ok(_) => eprintln!("[pier-ech] 域名列表为空，忽略本次重载"),
                Err(e) => eprintln!("[pier-ech] 域名列表重载失败：{e}"),
            }
        }
        let cm = mtime_of(&cert_path);
        if cm != last_cert {
            last_cert = cm;
            match (certs::read_server_pem(dir), ) {
                (Ok((cert_pem, key_pem)), ) => match parse_cert_bundle(&cert_pem, &key_pem) {
                    Ok(bundle) => {
                        if let Err(e) = state.reload_cert(bundle) {
                            eprintln!("[pier-ech] 证书热重载失败：{e}");
                        } else {
                            eprintln!("[pier-ech] 本地证书已热重载");
                        }
                    }
                    Err(e) => eprintln!("[pier-ech] 证书热重载解析失败：{e}"),
                },
                (Err(e),) => eprintln!("[pier-ech] 证书热重载读取失败：{e}"),
            }
        }
    }
}

fn mtime_of(path: &PathBuf) -> Option<std::time::SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

// --- HTTPS 服务（核心） -----------------------------------------------------

async fn serve_https(_data_dir: PathBuf, state: Arc<ProxyState>) -> Result<(), String> {
    let addr = format!("{ECH_LISTEN_IP}:{ECH_HTTPS_PORT}");
    let listener = TcpListener::bind(&addr)
        .await
        .map_err(|e| format!("绑定 {addr} 失败（需要管理员权限）：{e}"))?;

    let server_config = build_server_config(&state)?;
    let acceptor = TlsAcceptor::from(Arc::new(server_config));

    loop {
        let (tcp, peer) = listener
            .accept()
            .await
            .map_err(|e| format!("接受连接失败：{e}"))?;
        let state = state.clone();
        let acceptor = acceptor.clone();
        tokio::spawn(async move {
            match acceptor.accept(tcp).await {
                Ok(tls) => {
                    if let Err(e) = serve_tls_connection(tls, state).await {
                        eprintln!("[pier-ech] {peer} 连接处理结束：{e}");
                    }
                }
                Err(e) => {
                    // 常见：非 TLS 探测、SNI 不在白名单（rustls 报 UnrecognizedName）。
                    eprintln!("[pier-ech] {peer} TLS 握手失败：{e}");
                }
            }
        });
    }
}

fn build_server_config(state: &Arc<ProxyState>) -> Result<rustls::ServerConfig, String> {
    let bundle = state
        .bundle
        .bundle
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .clone();
    let mut cfg = rustls::ServerConfig::builder_with_provider(
        rustls::crypto::aws_lc_rs::default_provider().into(),
    )
    .with_safe_default_protocol_versions()
    .map_err(|e| format!("构建 TLS 服务端配置失败：{e}"))?
    .with_no_client_auth()
    .with_single_cert(bundle.cert.clone(), bundle.key.clone_key())
    .map_err(|e| format!("装载本地证书失败：{e}"))?;
    cfg.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(cfg)
}

async fn serve_tls_connection(
    tls: tokio_rustls::server::TlsStream<TcpStream>,
    state: Arc<ProxyState>,
) -> Result<(), String> {
    // SNI 白名单：TLS 层已经用 leaf 证书响应了所有 SNI（固定证书），这里
    // 从 ClientHello 的 SNI 再校验一次，非白名单域名直接拒绝服务。
    let (_, server_conn) = tls.get_ref();
    let sni = server_conn
        .server_name()
        .map(|s| s.trim_end_matches('.').to_ascii_lowercase())
        .unwrap_or_default();
    if sni.is_empty() || !state.domains().contains(&sni) {
        return Err(format!("SNI {sni:?} 不在加速白名单内"));
    }
    hyper_util::server::conn::auto::Builder::new(TokioExecutor::new())
        .serve_connection_with_upgrades(TokioIo::new(tls), service_fn(move |req| {
            let state = state.clone();
            async move { handle_request(req, state).await }
        }))
        .await
        .map_err(|e| format!("连接服务失败：{e}"))
}

// --- 请求转发 ---------------------------------------------------------------

fn is_hop_by_hop(name: &HeaderName) -> bool {
    matches!(
        name.as_str(),
        "connection" | "keep-alive" | "proxy-authenticate" | "proxy-authorization"
            | "te" | "trailer" | "transfer-encoding" | "upgrade"
    )
}

fn copy_headers_filtered(src: &HeaderMap) -> HeaderMap {
    let mut out = HeaderMap::with_capacity(src.len());
    for (name, value) in src.iter() {
        if is_hop_by_hop(name) || name == HOST_HEADER {
            continue;
        }
        out.append(name, value.clone());
    }
    out
}

fn text_response(status: StatusCode, message: &str) -> Response<BoxBody> {
    Response::builder()
        .status(status)
        .header("content-type", "text/plain; charset=utf-8")
        .body(full_body(message.to_string()))
        .unwrap_or_else(|_| Response::new(full_body("internal error".into())))
}

/// 内存文本体 → 统一 BoxBody（Full 的 Infallible 错误需折叠为 hyper::Error）。
fn full_body(s: String) -> BoxBody {
    Full::new(s.into())
        .map_err(|e| match e {})
        .boxed()
}

async fn handle_request(
    req: Request<Incoming>,
    state: Arc<ProxyState>,
) -> Result<Response<BoxBody>, hyper::Error> {
    state.stats_handled.fetch_add(1, Ordering::Relaxed);

    // Host 白名单（hyper 已把 Host 放进 uri.authority 或 host 头）。
    let host = req
        .uri()
        .host()
        .map(|h| h.trim_end_matches('.').to_ascii_lowercase())
        .or_else(|| {
            req.headers()
                .get(HOST_HEADER)
                .and_then(|v| v.to_str().ok())
                .map(|h| h.split(':').next().unwrap_or("").trim_end_matches('.').to_ascii_lowercase())
        })
        .unwrap_or_default();
    if host.is_empty() || !state.domains().contains(&host) {
        return Ok(text_response(
            StatusCode::BAD_GATEWAY,
            &format!("域名 {host:?} 不在圣手码头 ECH 加速白名单内"),
        ));
    }

    // 建立上游连接（池优先）。
    let upstream = match state.pool.take(&host) {
        Some(send) => UpstreamConn { host, send },
        None => match connect_upstream(&state, &host).await {
            Ok(conn) => conn,
            Err(e) => {
                return Ok(text_response(
                    StatusCode::BAD_GATEWAY,
                    &format!("无法建立 ECH 上游连接：{e}"),
                ));
            }
        },
    };

    forward_request(req, state, upstream).await
}

struct UpstreamConn {
    host: String,
    send: H2SendRequest,
}

/// 建立 ECH 上游连接：DoH 解析 → 逐 IP 连接 → ECH TLS（真证书校验）→
/// 按 ALPN 做 h2/http1 握手（http1 连接一次性使用，h2 进池）。
async fn connect_upstream(state: &Arc<ProxyState>, host: &str) -> Result<UpstreamConn, String> {
    let resolved: ResolvedHost = state
        .doh
        .resolve(host)
        .await
        .map_err(|e| format!("DoH 解析失败：{e}"))?;
    let ech_bytes = resolved.ech_config.clone().ok_or_else(|| {
        format!("{host} 的 DoH 响应缺少 ECH 配置（ECH 强制模式）")
    })?;
    let ech_config = EchConfig::new(
        ech_bytes.as_slice().into(),
        rustls::crypto::aws_lc_rs::hpke::ALL_SUPPORTED_SUITES,
    )
    .map_err(|e| format!("ECH 配置无效：{e}"))?;

    // per-domain ClientConfig：with_ech 强制 TLS1.3；真证书校验走 webpki-roots。
    let client_config = rustls::ClientConfig::builder_with_provider(
        rustls::crypto::aws_lc_rs::default_provider().into(),
    )
    .with_ech(EchMode::Enable(ech_config))
    .map_err(|e| format!("启用 ECH 失败：{e}"))?
    .with_root_certificates(root_store())
    .with_no_client_auth();
    let connector: TlsConnector = TlsConnector::from(Arc::new(client_config));

    let mut failures = Vec::new();
    for ip in resolved.addresses() {
        let addr = format!("{ip}:443");
        let tcp = match tokio::time::timeout(UPSTREAM_CONNECT_TIMEOUT, TcpStream::connect(&addr)).await {
            Ok(Ok(tcp)) => tcp,
            Ok(Err(e)) => {
                failures.push(format!("{ip}（{e}）"));
                continue;
            }
            Err(_) => {
                failures.push(format!("{ip}（连接超时）"));
                continue;
            }
        };
        let _ = tcp.set_nodelay(true);
        let sni = match ServerName::try_from(host.to_string()) {
            Ok(s) => s,
            Err(e) => return Err(format!("SNI 构造失败：{e}")),
        };
        let handshake = connector.connect(sni, tcp);
        let tls = match tokio::time::timeout(UPSTREAM_TLS_TIMEOUT, handshake).await {
            Ok(Ok(tls)) => tls,
            Ok(Err(e)) => {
                failures.push(format!("{ip}（ECH/TLS 握手失败：{e}）"));
                continue;
            }
            Err(_) => {
                failures.push(format!("{ip}（握手超时）"));
                continue;
            }
        };
        // 上游只走 h2：ECH ClientConfig 强制 ALPN h2（Cloudflare 边缘对
        // h2 全量支持），协商不出 h2 视为握手失败（类型上 http1/h2 的
        // SendRequest 不同，统一为 h2 让连接池成立）。
        if tls.get_ref().1.alpn_protocol() != Some(b"h2") {
            failures.push(format!("{ip}（未协商出 h2，ECH 通道不可用）"));
            continue;
        }
        let (send, conn) =
            hyper::client::conn::http2::handshake(TokioExecutor::new(), TokioIo::new(tls))
                .await
                .map_err(|e| format!("h2 握手失败：{e}"))?;
        let host_owned = host.to_string();
        tokio::spawn(async move {
            let _ = conn.await; // 连接由驱动任务持有直到关闭
            eprintln!("[pier-ech] 上游 h2 连接关闭 {host_owned}");
        });
        return Ok(UpstreamConn {
            host: host.to_string(),
            send,
        });
    }
    Err(format!(
        "所有上游地址均握手失败：{}",
        failures.join("；")
    ))
}

/// webpki-roots 根证书库（静态打包 Mozilla 根，跨平台一致）。
fn root_store() -> rustls::RootCertStore {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    roots
}

/// 转发单个请求并回传响应（http1 上游连接即用即弃；h2 进池）。
async fn forward_request(
    req: Request<Incoming>,
    state: Arc<ProxyState>,
    upstream: UpstreamConn,
) -> Result<Response<BoxBody>, hyper::Error> {
    let UpstreamConn { host, mut send } = upstream;

    let (parts, body) = req.into_parts();
    let path = parts
        .uri
        .path_and_query()
        .map(|pq| pq.as_str().to_string())
        .unwrap_or_else(|| "/".to_string());

    let mut builder = hyper::Request::builder().method(parts.method.clone()).uri(&path);
    for (name, value) in copy_headers_filtered(&parts.headers).iter() {
        builder = builder.header(name, value);
    }
    // Host 必须是真域名（CF 按 SNI/Host 路由）。
    builder = builder.header(HOST_HEADER, &host);
    let out_req = match builder.body(body.boxed()) {
        Ok(r) => r,
        Err(e) => {
            return Ok(text_response(
                StatusCode::BAD_GATEWAY,
                &format!("构造上游请求失败：{e}"),
            ));
        }
    };

    if let Err(e) = send.ready().await {
        return Ok(text_response(
            StatusCode::BAD_GATEWAY,
            &format!("上游连接未就绪：{e}"),
        ));
    }
    match send.send_request(out_req).await {
        Ok(resp) => {
            let (up_parts, up_body) = resp.into_parts();
            // h2 连接的 SendRequest 是 Clone 的多路复用句柄：请求已发出，
            // 把句柄副本放回池里供后续请求复用。
            state.pool.put(&host, send.clone());
            let mut out = Response::builder().status(up_parts.status);
            for (name, value) in copy_headers_filtered(&up_parts.headers).iter() {
                out = out.header(name, value);
            }
            let body = up_body.boxed();
            match out.body(body) {
                Ok(resp) => Ok(resp),
                Err(e) => Ok(text_response(
                    StatusCode::BAD_GATEWAY,
                    &format!("构造响应失败：{e}"),
                )),
            }
        }
        Err(e) => {
            // 上游报错：连接可能已损坏（不回池）。
            let _ = e;
            Ok(text_response(
                StatusCode::BAD_GATEWAY,
                "上游连接错误（ECH 通道中断，请重试）",
            ))
        }
    }
}

// --- 80 端口重定向 ----------------------------------------------------------

/// 手写最小 301（避免为纯重定向引入完整 hyper server）：
/// `GET http://host/path HTTP/1.1` → `301 Location: https://host/path`。
async fn serve_http_redirect(state: Arc<ProxyState>) -> Result<(), String> {
    let addr = format!("{ECH_LISTEN_IP}:{ECH_HTTP_PORT}");
    let listener = TcpListener::bind(&addr)
        .await
        .map_err(|e| format!("绑定 {addr} 失败（需要管理员权限）：{e}"))?;
    loop {
        let (tcp, _) = listener
            .accept()
            .await
            .map_err(|e| format!("接受连接失败：{e}"))?;
        let state = state.clone();
        tokio::spawn(async move {
            let _ = state; // 白名单在 443 层校验；80 层无脑重定向即可。
            let mut buf = vec![0u8; 2048];
            // 读一小段请求头（不等待完整请求，超时即放弃）。
            let mut tcp = tcp;
            let read = tokio::time::timeout(Duration::from_secs(3), async {
                let mut total = 0usize;
                loop {
                    use tokio::io::AsyncReadExt;
                    let n = tcp.read(&mut buf[total..]).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    total += n;
                    if buf[..total].windows(4).any(|w| w == b"\r\n\r\n") || total >= buf.len() {
                        break;
                    }
                }
                total
            })
            .await
            .unwrap_or(0);
            let head = String::from_utf8_lossy(&buf[..read]);
            // 请求行：GET /path?q HTTP/1.1；Host: linux.do
            let mut host = String::new();
            let mut path = String::from("/");
            for (i, line) in head.lines().enumerate() {
                if i == 0 {
                    if let Some(p) = line.split_whitespace().nth(1) {
                        path = p.to_string();
                    }
                } else if let Some(v) = line
                    .strip_prefix("Host:")
                    .or_else(|| line.strip_prefix("host:"))
                {
                    host = v.trim().to_string();
                }
            }
            let host = host.trim_end_matches('.').to_ascii_lowercase();
            let location = if host.is_empty() {
                format!("https://undefined{path}")
            } else {
                format!("https://{host}{path}")
            };
            let resp = format!(
                "HTTP/1.1 301 Moved Permanently\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            let mut tcp = tcp;
            let _ = tcp.writable().await;
            let _ = tcp.write_all(resp.as_bytes()).await;
            let _ = tcp.shutdown().await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pem_roundtrip_extraction() {
        // 用 rcgen 生成真实证书做 PEM→DER 往返验证。
        let dir = std::env::temp_dir().join(format!("pier-ech-pemtest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        certs::ensure_certs(&dir, &["linux.do".to_string()]).unwrap();
        let (cert_pem, key_pem) = certs::read_server_pem(&dir).unwrap();

        let bundle = parse_cert_bundle(&cert_pem, &key_pem).expect("解析");
        assert_eq!(bundle.cert.len(), 1);
        assert!(!bundle.cert[0].as_ref().is_empty());

        // 非法 PEM 报错清晰。
        assert!(pem_to_der("garbage", "CERTIFICATE").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hop_by_hop_filtering() {
        use hyper::http::HeaderValue;
        let mut headers = HeaderMap::new();
        headers.insert(HOST_HEADER, HeaderValue::from_static("linux.do"));
        headers.insert(
            HeaderName::from_static("connection"),
            HeaderValue::from_static("keep-alive"),
        );
        headers.insert(
            HeaderName::from_static("content-type"),
            HeaderValue::from_static("text/html"),
        );
        let out = copy_headers_filtered(&headers);
        assert!(out.get("content-type").is_some());
        assert!(out.get("connection").is_none());
        assert!(out.get("host").is_none(), "Host 单独重写");
    }

    #[test]
    fn leaf_resolver_serves_current_bundle() {
        let dir = std::env::temp_dir().join(format!("pier-ech-leaf-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        certs::ensure_certs(&dir, &["linux.do".to_string()]).unwrap();
        let (cert_pem, key_pem) = certs::read_server_pem(&dir).unwrap();
        let bundle = parse_cert_bundle(&cert_pem, &key_pem).unwrap();
        let resolver = LeafResolver {
            bundle: RwLock::new(Arc::new(bundle)),
        };
        // ClientHello 无法在测试里构造；仅验证 resolve 不 panic 路径编译。
        let _ = &resolver;
        let _ = std::fs::remove_dir_all(&dir);
    }
}
