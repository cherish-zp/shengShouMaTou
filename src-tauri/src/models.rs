// Tunnel domain models — the single source of truth for the
// Rust <-> frontend contract. Keep in sync with src/types/tunnel.ts.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TunnelType {
    Http,
    Tcp,
    /// Raw UDP port forwarding. Only the Frp backend carries UDP (bore is
    /// TCP-only and Cloudflare tunnels have no plain-UDP ingress); the local
    /// forwarder relays datagrams to the tunnel's target host.
    Udp,
}

/// Access control attached to a tunnel. Traffic reaches the local service
/// only through Pier's local forwarder, which enforces this.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TunnelAuth {
    /// Currently only `basic` (HTTP Basic Auth), applied to HTTP tunnels.
    pub kind: String,
    /// Basic-auth username. The password lives in the OS keychain under
    /// `tunnel-auth-{id}` and is never serialized into config files.
    pub username: String,
}

impl TunnelAuth {
    pub const BASIC: &str = "basic";
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    Cloudflare,
    Bore,
    Frp,
    /// Cloudflare Named Tunnel — a user-owned fixed hostname
    /// (`https://sub.domain`) provisioned via the Cloudflare API.
    /// The explicit rename keeps the camelCase wire format the frontend
    /// matches on; the alias keeps pre-fix tunnels.json data readable.
    #[serde(rename = "cloudflareNamed", alias = "cloudflarenamed")]
    CloudflareNamed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TunnelStatus {
    Stopped,
    Starting,
    Running,
    Reconnecting,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TunnelConfig {
    pub id: String,
    pub name: String,
    pub tunnel_type: TunnelType,
    pub backend: Backend,
    #[serde(default = "default_local_host")]
    pub local_host: String,
    pub local_port: u16,
    #[serde(default)]
    pub auto_start: bool,
    pub created_at: String,
    /// Frp tunnels only: which Pier-managed server this tunnel runs through.
    #[serde(default)]
    pub server_id: Option<String>,
    /// Frp HTTP tunnels only: subdomain under the server's `subdomainHost`.
    #[serde(default)]
    pub subdomain: Option<String>,
    /// Frp TCP/UDP tunnels only: public port allocated on the server.
    #[serde(default)]
    pub remote_port: Option<u16>,
    /// HTTP Basic Auth for this tunnel; password in the OS keychain.
    #[serde(default)]
    pub auth: Option<TunnelAuth>,
    /// CloudflareNamed only: the remote tunnel object id (UUID).
    #[serde(default)]
    pub cf_tunnel_id: Option<String>,
    /// CloudflareNamed only: full fixed hostname (`mac.example.com`).
    /// `public_url` is `https://{cf_hostname}` and never changes.
    #[serde(default)]
    pub cf_hostname: Option<String>,
    /// CloudflareNamed only: Cloudflare account id — needed to update the
    /// remote ingress (service port follows the local forwarder).
    #[serde(default)]
    pub cf_account_id: Option<String>,
    /// Only allow connections from these IPs/CIDRs; empty = allow all.
    #[serde(default)]
    pub ip_allowlist: Vec<String>,
}

fn default_local_host() -> String {
    "127.0.0.1".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TunnelState {
    pub id: String,
    pub status: TunnelStatus,
    pub public_url: Option<String>,
    pub error: Option<String>,
    pub started_at: Option<String>,
    #[serde(default)]
    pub bytes_in: u64,
    #[serde(default)]
    pub bytes_out: u64,
}

impl TunnelState {
    pub fn new(id: &str) -> Self {
        Self {
            id: id.to_string(),
            status: TunnelStatus::Stopped,
            public_url: None,
            error: None,
            started_at: None,
            bytes_in: 0,
            bytes_out: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BinaryInfo {
    pub backend: Backend,
    pub version: Option<String>,
    pub path: Option<String>,
    pub installed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BinaryStatus {
    pub cloudflare: BinaryInfo,
    pub bore: BinaryInfo,
}

// ---------------------------------------------------------------------------
// Servers (M2: self-hosted frps on the user's VPS)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AuthKind {
    /// Password, stored in the OS keychain — never serialized into files.
    Password,
    /// Path to a private key file on this machine.
    KeyPath,
}

/// A VPS the user manages through Pier. The secret (password) lives in the
/// OS keychain keyed by `id`; it is never stored in `servers.json` nor sent
/// to the frontend.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerConfig {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth_kind: AuthKind,
    #[serde(default = "default_frps_bind_port")]
    pub frps_bind_port: u16,
    #[serde(default = "default_vhost_http_port")]
    pub frps_vhost_http_port: u16,
    #[serde(default = "default_vhost_https_port")]
    pub frps_vhost_https_port: u16,
    #[serde(default = "default_dashboard_port")]
    pub frps_dashboard_port: u16,
    /// Domain pointed at this server with a wildcard A record, e.g.
    /// `mydomain.com` so tunnels can claim `foo.mydomain.com`.
    #[serde(default)]
    pub subdomain_host: Option<String>,
    /// Optional TCP/UDP forwarding port range for proxy tunnels: the deploy
    /// step opens it in the firewall and frps `allowPorts` restricts proxies
    /// to it. `None` = unrestricted (the default for pre-existing servers).
    #[serde(default)]
    pub frps_proxy_port_start: Option<u16>,
    #[serde(default)]
    pub frps_proxy_port_end: Option<u16>,
    #[serde(default)]
    pub deployed: bool,
    #[serde(default)]
    pub frps_version: Option<String>,
    pub created_at: String,
}

fn default_frps_bind_port() -> u16 {
    7000
}
fn default_vhost_http_port() -> u16 {
    8080
}
fn default_vhost_https_port() -> u16 {
    8443
}
fn default_dashboard_port() -> u16 {
    7500
}

/// Input for creating a server; `secret` is the password or key path and is
/// moved into the keychain on save.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerInput {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth_kind: AuthKind,
    pub secret: String,
    #[serde(default)]
    pub frps_bind_port: Option<u16>,
    #[serde(default)]
    pub frps_vhost_http_port: Option<u16>,
    #[serde(default)]
    pub frps_vhost_https_port: Option<u16>,
    #[serde(default)]
    pub frps_dashboard_port: Option<u16>,
    #[serde(default)]
    pub subdomain_host: Option<String>,
    #[serde(default)]
    pub frps_proxy_port_start: Option<u16>,
    #[serde(default)]
    pub frps_proxy_port_end: Option<u16>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerStatus {
    pub server_id: String,
    pub reachable: bool,
    pub frps_running: bool,
    pub frps_version: Option<String>,
    pub detail: Option<String>,
}

// ---------------------------------------------------------------------------
// Deployment progress (event "deploy://progress")
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StepStatus {
    Running,
    Ok,
    Fail,
    Skip,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeployProgress {
    pub server_id: String,
    pub step: String,
    pub status: StepStatus,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeployResult {
    pub server_id: String,
    pub ok: bool,
    pub error: Option<String>,
    /// Random token generated for frps; also stored in the keychain.
    pub token: Option<String>,
}

// ---------------------------------------------------------------------------
// Diagnosis (one-click human-readable failure explanation)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DiagnosisLevel {
    Info,
    Warn,
    Error,
}

/// One-click diagnosis result. `code` is a stable machine-readable slug;
/// the frontend renders title/suggestions from its i18n dictionary
/// (`diagnosis.<code>.title` / `.detail` / `.suggestions`). `detail`
/// carries the raw evidence (a relevant log line) for context.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Diagnosis {
    pub tunnel_id: String,
    pub code: String,
    pub level: DiagnosisLevel,
    pub detail: String,
}

// ---------------------------------------------------------------------------
// Traffic stats (event "tunnel://stats", emitted by the local forwarder,
// throttled to at most one per second per tunnel)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TunnelStats {
    pub tunnel_id: String,
    pub bytes_in: u64,
    pub bytes_out: u64,
    /// Currently open proxied connections.
    pub conn_active: u32,
}

// ---------------------------------------------------------------------------
// Cloudflare Named Tunnel (v0.2.0) — API-driven fixed hostnames
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CfAccount {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CfZone {
    pub id: String,
    pub name: String,
    pub account_id: String,
}

/// Everything needed to provision a fixed-hostname tunnel in one shot.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CfProvisionInput {
    /// Cloudflare API token (Account Cloudflare Tunnel:Edit + Zone DNS:Edit + Zone:Read).
    pub token: String,
    pub zone_id: String,
    /// Single label, e.g. `mac` for `mac.example.com`.
    pub subdomain: String,
    #[serde(default = "default_local_host")]
    pub local_host: String,
    pub local_port: u16,
    #[serde(default)]
    pub auto_start: bool,
}

// ---------------------------------------------------------------------------
// Network accelerator (v0.8.0) — GitHub hosts / mirror sources / downloads
// ---------------------------------------------------------------------------

/// 镜像下载源。`template` 中的 `{url}` 会被替换为完整原始 URL（与
/// binman::DOWNLOAD_SOURCE_TEMPLATES 同一语义），空模板 = 直连 GitHub。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MirrorSource {
    /// URL 模板，如 `https://gh-proxy.com/{url}`；直连为空串。
    pub template: String,
    /// 显示名（通常是镜像域名）。
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

/// 单个镜像源的测速结果。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MirrorTest {
    pub template: String,
    pub name: String,
    pub ok: bool,
    /// 探针请求的耗时（毫秒）；失败时为 `None`。
    pub latency_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// 网络加速总状态。每条加速命令完成后整块返回，前端直接替换状态。
/// hosts 与 git clone 的开关均以系统真值（hosts 文件 / git config）为准，
/// 而非本地缓存 —— 手动改动也能如实反映。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccelStatus {
    pub hosts_enabled: bool,
    /// GitHub520 hosts 数据的生成时间（内容中的 `Update time` 行）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hosts_update_time: Option<String>,
    /// hosts 区块内的域名映射条数。
    pub hosts_entry_count: usize,
    pub git_clone_enabled: bool,
    /// 当前生效的 clone 镜像 URL 前缀（`git config` 检测结果）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub git_clone_mirror: Option<String>,
    pub mirrors: Vec<MirrorSource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub download_dir: Option<String>,
}

/// URL 改写结果。`kind`：`github` | `arxiv` | `unsupported`。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RewriteOutcome {
    pub kind: String,
    pub original: String,
    pub candidates: Vec<RewriteCandidate>,
}

/// 改写出的一个候选（含来源镜像名，便于前端展示与复制）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RewriteCandidate {
    pub name: String,
    pub template: String,
    pub url: String,
}

/// 下载进度事件（`accelerator://progress`，节流至每 512KB 一次）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccelProgress {
    pub id: String,
    pub received: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
}

/// 下载完成/失败/取消事件（`accelerator://done`）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccelDone {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// 用户主动取消（与失败区分，前端提示不同）。
    #[serde(default)]
    pub cancelled: bool,
}

// ---------------------------------------------------------------------------
// ECH 站点加速（v0.9.0）
// ---------------------------------------------------------------------------

/// ECH 加速总状态（真值优先：daemon 探测 + 文件存在性）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EchStatus {
    /// settings 里的开关（意图）；实际是否在服务看 `listening`。
    pub enabled: bool,
    /// daemon 是否在监听 127.211.73.84:443（TCP 探测真值）。
    pub listening: bool,
    /// daemon 进程号（PID 文件，可能已死）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    /// 本地证书（CA + leaf）是否就绪。
    pub certs_ready: bool,
    /// hosts 里是否已写入 ECH 区块。
    pub hosts_present: bool,
    /// 加速域名列表（= 本地证书 SAN + hosts 区块 + daemon 白名单）。
    pub domains: Vec<String>,
    /// 用户自定义 DoH 端点。
    pub custom_doh: Vec<String>,
    /// 监听摘要（诊断展示）。
    pub listen: String,
}

/// 单个域名的 ECH 可用性预检结果（添加域名时返回）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EchDomainProbe {
    pub domain: String,
    /// DoH 能否拿到 ech 参数（无 = 该域名无法 ECH 加速）。
    pub ech_available: bool,
    /// 探测可用的 DoH 端点。
    pub used_endpoint: Option<String>,
    pub error: Option<String>,
}
