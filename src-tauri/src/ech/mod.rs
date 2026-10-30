// ECH 站点加速（v0.9.0）——子模块清单：
//   doh       DoH 客户端（RFC 8484 wire 格式，hickory-proto 结构化解析）
//   certs     rcgen 证书工厂（CA 一次生成、leaf 随域名列表重签、hash 复用）
//   proxy     核心引擎（TLS 终结反代 + ECH 出站 + 真证书校验 + h2 连接池）
//   daemon    headless 守护模式（`pier --ech-accel-daemon`，root/管理员运行）
//   platform  三平台系统操作（提权 spawn/kill、证书信任安装、lo0 alias）
//
// 合规边界：站点专属本地接管与调试能力（域名白名单、仅监听 loopback、
// 无第三方服务器转发），不是系统全局代理。

pub mod certs;
pub mod daemon;
pub mod doh;
pub mod platform;
pub mod proxy;

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// 本地接管地址：选 127/8 内非常规地址（非 127.0.0.1），避免与用户已装的
/// 本地代理/抓包工具（通常占 127.0.0.1）冲突。Windows/Linux 对 127/8 整段
/// 可绑定；macOS 需先 `ifconfig lo0 alias` 添加该地址（platform.rs 处理）。
pub const ECH_LISTEN_IP: &str = "127.211.73.84";
pub const ECH_HTTPS_PORT: u16 = 443;
pub const ECH_HTTP_PORT: u16 = 80;

/// app_data_dir 下的 ECH 工作目录：证书、域名列表、PID/日志都放这里。
pub fn ech_dir(app_data_dir: &std::path::Path) -> PathBuf {
    app_data_dir.join("ech")
}

/// 域名列表文件（UI 写、daemon 读，daemon 热重载）。
pub fn domains_path(dir: &std::path::Path) -> PathBuf {
    dir.join("domains.json")
}

/// ECH 设置文件（enabled / domains / 自定义 DoH）。
pub fn settings_path(app_data_dir: &std::path::Path) -> PathBuf {
    ech_dir(app_data_dir).join("settings.json")
}

/// 读 ECH 设置：缺失/损坏回退默认（域名族预置）。
pub fn load_settings(app_data_dir: &std::path::Path) -> EchSettings {
    let path = settings_path(app_data_dir);
    match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
            eprintln!("[pier] {} is corrupted ({e}); using ech defaults", path.display());
            EchSettings::default()
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => EchSettings::default(),
        Err(e) => {
            eprintln!("[pier] failed to read {}: {e}", path.display());
            EchSettings::default()
        }
    }
}

/// 原子写 ECH 设置。
pub fn save_settings(app_data_dir: &std::path::Path, settings: &EchSettings) -> Result<(), String> {
    let text = serde_json::to_string_pretty(settings)
        .map_err(|e| format!("序列化 ECH 设置失败：{e}"))?;
    crate::util::write_json_atomic(&settings_path(app_data_dir), &text)
}

/// 写 daemon 读取的域名列表文件（domains.json，与 settings.domains 同构但
/// 独立成文件 —— daemon 不需要知道 enabled/custom DoH 等 UI 侧状态）。
pub fn write_domains_file(app_data_dir: &std::path::Path, domains: &[String]) -> Result<(), String> {
    let text = serde_json::to_string_pretty(domains)
        .map_err(|e| format!("序列化域名列表失败：{e}"))?;
    crate::util::write_json_atomic(&domains_path(&ech_dir(app_data_dir)), &text)
}

/// daemon 使用的 DoH 端点（内置 + 用户自定义，有序）。
pub fn load_doh_endpoints(app_data_dir: &std::path::Path) -> Vec<String> {
    use doh::DEFAULT_DOH_ENDPOINTS;
    let settings = load_settings(app_data_dir);
    let mut endpoints: Vec<String> = DEFAULT_DOH_ENDPOINTS
        .iter()
        .map(|s| s.to_string())
        .collect();
    for ep in settings.custom_doh_endpoints {
        let ep = ep.trim().trim_end_matches('/').to_string();
        if !ep.is_empty() && ep.starts_with("https://") && !endpoints.contains(&ep) {
            endpoints.push(ep);
        }
    }
    endpoints
}

/// 内置默认域名族（linux.do 社区站点；用户可在 UI 增删）。
pub fn default_domains() -> Vec<String> {
    vec![
        "linux.do".into(),
        "www.linux.do".into(),
        "cdn3.linux.do".into(),
        "s3.linux.do".into(),
        "idcflare.com".into(),
        "www.idcflare.com".into(),
    ]
}

/// 域名列表校验/归一：小写、去 scheme/path、去首尾点；拒绝空串与 IP。
pub fn normalize_domain(input: &str) -> Result<String, String> {
    let mut d = input.trim().to_ascii_lowercase();
    for prefix in ["https://", "http://"] {
        if let Some(rest) = d.strip_prefix(prefix) {
            d = rest.to_string();
        }
    }
    let d = d.split(['/', '?', '#']).next().unwrap_or("").trim();
    let d = d.rsplit('@').next().unwrap_or(d); // 去 userinfo
    let d = d.split(':').next().unwrap_or(d); // 去端口
    let d = d.trim_end_matches('.');
    if d.is_empty() {
        return Err("域名为空".into());
    }
    // IP 直连不需要 ECH，明确拒绝。
    if d.parse::<std::net::IpAddr>().is_ok() {
        return Err("请输入域名而不是 IP 地址".into());
    }
    // 仅放行合法域名字符（字母数字、连字符、点；IDN 先让用户自行转 punycode）。
    if !d
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
        || !d.contains('.')
    {
        return Err(format!("域名格式不合法：{d}（国际化域名请使用 punycode）"));
    }
    Ok(d.to_string())
}

/// settings（accelerator.json）里 ECH 部分的持久化结构。
/// UI 与 daemon 共享：daemon 热重载域名列表直接读 domains.json（本结构序列化）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EchSettings {
    pub enabled: bool,
    pub domains: Vec<String>,
    /// 用户自定义 DoH 端点（RFC 8484 wire 格式 URL），追加在内置列表之后。
    pub custom_doh_endpoints: Vec<String>,
}

impl Default for EchSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            domains: default_domains(),
            custom_doh_endpoints: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_domain_strips_scheme_port_and_case() {
        assert_eq!(
            normalize_domain("https://Linux.do/some/path?q=1").unwrap(),
            "linux.do"
        );
        assert_eq!(normalize_domain("http://www.linux.do:8080").unwrap(), "www.linux.do");
        assert_eq!(normalize_domain("  LINUX.DO.  ").unwrap(), "linux.do");
        assert_eq!(normalize_domain("user@linux.do").unwrap(), "linux.do");
    }

    #[test]
    fn normalize_domain_rejects_garbage() {
        assert!(normalize_domain("").is_err());
        assert!(normalize_domain("1.2.3.4").is_err());
        assert!(normalize_domain("::1").is_err());
        assert!(normalize_domain("no-dot").is_err());
        assert!(normalize_domain("中文.com").is_err());
        assert!(normalize_domain("bad_underscore.com").is_err());
    }

    #[test]
    fn default_domains_are_all_valid() {
        for d in default_domains() {
            normalize_domain(&d).unwrap_or_else(|e| panic!("{d}: {e}"));
        }
    }
}
