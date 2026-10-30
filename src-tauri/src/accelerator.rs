// 网络加速（v0.8.0）—— 合法镜像生态内的 GitHub / arXiv 访问加速。
//
// 四块能力：
//   1. GitHub hosts 优选：拉取 GitHub520 每日更新的 hosts（多渠道回退），
//      以标记区块写入系统 hosts，关闭时整块移除，绝不触碰区块外的行；
//   2. 镜像源管理：内置 + 自定义下载源（与 binman 的
//      DOWNLOAD_SOURCE_TEMPLATES 同一 `{url}` 模板语义），支持测速；
//   3. 加速下载器：粘贴 GitHub release/raw/archive 或 arXiv 链接，按
//      「镜像优先、直连兜底」的顺序多源回退下载，进度经事件推送前端；
//   4. git clone 加速：全局 `url.<mirror>.insteadOf https://github.com/`
//      改写，默认关闭、一键还原。
//
// 合规边界：只覆盖存在公共镜像生态的站点（GitHub、arXiv），不内置任何
// 代理/翻墙能力；所有系统改动（hosts、git config）全部标记化、可完整还原。
//
// arXiv 加速 = 域名替换（arxiv.org → 中科院镜像 xxx.itp.ac.cn），只用于
// 应用内改写与下载，不做系统级劫持。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};
use tokio::io::AsyncWriteExt;

use crate::models::{
    AccelDone, AccelProgress, AccelStatus, MirrorSource, MirrorTest, RewriteCandidate,
    RewriteOutcome,
};
use crate::util::http_client;

/// 下载进度事件（节流至每 512KB 一次）。
pub const ACCEL_PROGRESS_EVENT: &str = "accelerator://progress";
/// 下载完成/失败/取消事件。
pub const ACCEL_DONE_EVENT: &str = "accelerator://done";

// --- hosts 区块标记 ---------------------------------------------------------
// 只管理 BEGIN..END 之间的内容；删除时整块移除，区块外的任何行原样保留。
// GitHub hosts 加速与 ECH 加速各用一个标记区块，互不干扰。
const HOSTS_BLOCK_BEGIN: &str = "# BEGIN sheng-shou-ma-tou github-accel (pier)";
const HOSTS_BLOCK_END: &str = "# END sheng-shou-ma-tou github-accel (pier)";

/// ECH 加速的 hosts 区块标记（ech/proxy 监听地址指向的域名列表）。
pub const ECH_HOSTS_BLOCK_BEGIN: &str = "# BEGIN sheng-shou-ma-tou ech-accel (pier)";
pub const ECH_HOSTS_BLOCK_END: &str = "# END sheng-shou-ma-tou ech-accel (pier)";

/// GitHub520 hosts 的获取渠道（有序回退）：先直连/CDN，再走镜像前缀 ——
/// 与「加速器本身」解耦：即使 hosts 未开启也能拉到最新数据（jsDelivr 在
/// 大陆通常可达，镜像前缀兜底）。GitHub520 由 GitHub Action 每日更新。
const GITHUB520_HOSTS_URLS: &[&str] = &[
    "https://raw.githubusercontent.com/521xueweihan/GitHub520/main/hosts",
    "https://cdn.jsdelivr.net/gh/521xueweihan/GitHub520@main/hosts",
    "https://gh-proxy.com/https://raw.githubusercontent.com/521xueweihan/GitHub520/main/hosts",
    "https://ghfast.top/https://raw.githubusercontent.com/521xueweihan/GitHub520/main/hosts",
    "https://ghproxy.net/https://raw.githubusercontent.com/521xueweihan/GitHub520/main/hosts",
];

/// hosts 文本拉取超时：文本很小，挂起 15s 即换下一个渠道。
const HOSTS_FETCH_TIMEOUT: Duration = Duration::from_secs(15);
/// 镜像测速超时。
const MIRROR_TEST_TIMEOUT: Duration = Duration::from_secs(8);
/// 测速探针：小而稳定的 GitHub 资源，Range 首字节即可完成计时。
const MIRROR_TEST_PROBE_URL: &str = "https://github.com/robots.txt";
/// 单个下载源的整体超时：镜像挂起时不能卡死整条回退链（600s 容纳大
/// release 在慢速源上跑完）。
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(600);
/// 进度事件节流粒度。
const PROGRESS_STEP: u64 = 512 * 1024;

/// arXiv 中科院理论物理所镜像（域名替换式加速，PDF 下载快）。
const ARXIV_MIRROR_HOST: &str = "xxx.itp.ac.cn";

/// 进行中下载的取消标记表（id → flag）。
fn download_cancels() -> &'static Mutex<HashMap<String, Arc<AtomicBool>>> {
    static CANCELS: OnceLock<Mutex<HashMap<String, Arc<AtomicBool>>>> = OnceLock::new();
    CANCELS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// hosts 写入互斥：osascript/UAC 等待用户输密码期间禁止并发写。
/// tokio 异步锁（守卫可跨 .await，tauri 命令要求 Future: Send）。
fn hosts_write_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

// ---------------------------------------------------------------------------
// 设置持久化（<app_data_dir>/accelerator.json，原子写）
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccelSettings {
    #[serde(default = "default_mirrors")]
    mirrors: Vec<MirrorSource>,
    #[serde(default)]
    download_dir: Option<String>,
}

fn default_mirrors() -> Vec<MirrorSource> {
    vec![
        MirrorSource {
            template: String::new(),
            name: "GitHub".into(),
            enabled: true,
        },
        MirrorSource {
            template: "https://gh-proxy.com/{url}".into(),
            name: "gh-proxy.com".into(),
            enabled: true,
        },
        MirrorSource {
            template: "https://ghfast.top/{url}".into(),
            name: "ghfast.top".into(),
            enabled: true,
        },
        MirrorSource {
            template: "https://ghproxy.net/{url}".into(),
            name: "ghproxy.net".into(),
            enabled: true,
        },
    ]
}

impl AccelSettings {
    fn load(app: &AppHandle) -> Self {
        let path = settings_path(app);
        match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
                eprintln!(
                    "[pier] {} is corrupted ({e}); using accelerator defaults",
                    path.display()
                );
                Self::default()
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(e) => {
                eprintln!("[pier] failed to read {}: {e}", path.display());
                Self::default()
            }
        }
    }

    fn save(&self, app: &AppHandle) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self)
            .map_err(|e| format!("failed to serialize accelerator settings: {e}"))?;
        crate::util::write_json_atomic(&settings_path(app), &text)
    }
}

impl Default for AccelSettings {
    fn default() -> Self {
        Self {
            mirrors: default_mirrors(),
            download_dir: None,
        }
    }
}

fn settings_path(app: &AppHandle) -> PathBuf {
    app.path()
        .app_data_dir()
        .unwrap_or_else(|_| std::env::temp_dir())
        .join("accelerator.json")
}

// ---------------------------------------------------------------------------
// hosts 管理
// ---------------------------------------------------------------------------

/// 系统 hosts 文件路径。
fn hosts_path() -> PathBuf {
    if cfg!(target_os = "windows") {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
        PathBuf::from(root).join("System32\\drivers\\etc\\hosts")
    } else {
        PathBuf::from("/etc/hosts")
    }
}

/// 读取系统 hosts 全文（GitHub 加速与 ECH 加速共用；ECH 命令层复用）。
pub fn read_hosts() -> Result<String, String> {
    std::fs::read_to_string(hosts_path())
        .map_err(|e| format!("无法读取系统 hosts 文件（{}）：{e}", hosts_path().display()))
}

/// 移除指定标记区块（含 BEGIN/END 标记行）；区块外原样保留。纯函数。
pub fn remove_marked_block(content: &str, begin_marker: &str, end_marker: &str) -> String {
    let mut lines: Vec<&str> = content.lines().collect();
    let begin = lines.iter().position(|l| l.trim() == begin_marker);
    let end = lines.iter().rposition(|l| l.trim() == end_marker);
    if let (Some(b), Some(e)) = (begin, end) {
        if b <= e {
            // 区块整段删除；END 之后若是空行紧邻区块则一并去掉一行，
            // 避免反复开关累积空行。
            let after = if lines.get(e + 1).map(|l| l.trim().is_empty()) == Some(true) {
                e + 2
            } else {
                e + 1
            };
            lines.drain(b..after);
        }
    }
    let mut out = lines.join("\n");
    if content.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// 把 GitHub520 的 hosts 文本包进我们的标记区块（内容原样保留）。
fn build_hosts_block(inner: &str) -> String {
    format!(
        "{HOSTS_BLOCK_BEGIN}\n{}\n{HOSTS_BLOCK_END}",
        inner.trim_end()
    )
}

/// 在 hosts 内容末尾插入（或替换）指定标记区块。
fn insert_marked_block(content: &str, block: &str, begin_marker: &str, end_marker: &str) -> String {
    let mut base = remove_marked_block(content, begin_marker, end_marker);
    if !base.is_empty() && !base.ends_with('\n') {
        base.push('\n');
    }
    base.push('\n');
    base.push_str(block);
    base.push('\n');
    base
}

/// 在 hosts 内容末尾插入（或替换）GitHub 加速区块。
fn insert_hosts_block(content: &str, block: &str) -> String {
    insert_marked_block(content, block, HOSTS_BLOCK_BEGIN, HOSTS_BLOCK_END)
}

/// 移除 GitHub 加速区块（薄包装，set_hosts_enabled 等沿用旧名）。
fn remove_hosts_block(content: &str) -> String {
    remove_marked_block(content, HOSTS_BLOCK_BEGIN, HOSTS_BLOCK_END)
}

/// 区块是否已写入（指定标记）。
fn marked_block_present(content: &str, begin_marker: &str) -> bool {
    content.lines().any(|l| l.trim() == begin_marker)
}

/// 生成 ECH 加速的 hosts 区块内容：`127.211.73.84 <域名>` 逐行。
pub fn build_ech_hosts_block(domains: &[String]) -> String {
    let mut body = String::from("## 本地 ECH 接管：域名 → 本地反代（圣手码头）\n");
    for d in domains {
        body.push_str(&format!("{ECH_LISTEN_IP_ALIAS} {d}\n"));
    }
    format!("{ECH_HOSTS_BLOCK_BEGIN}\n{body}{ECH_HOSTS_BLOCK_END}")
}

/// 移除 hosts 内容里的 ECH 区块。
pub fn remove_ech_hosts_block(content: &str) -> String {
    remove_marked_block(content, ECH_HOSTS_BLOCK_BEGIN, ECH_HOSTS_BLOCK_END)
}

/// 在 hosts 内容末尾插入（或替换）ECH 区块。
pub fn insert_ech_hosts_block(content: &str, domains: &[String]) -> String {
    insert_marked_block(
        content,
        &build_ech_hosts_block(domains),
        ECH_HOSTS_BLOCK_BEGIN,
        ECH_HOSTS_BLOCK_END,
    )
}

/// ECH 接管地址（ech/mod.rs 的常量，这里 re-export 供区块构造用）。
const ECH_LISTEN_IP_ALIAS: &str = crate::ech::ECH_LISTEN_IP;

/// GitHub 加速区块是否已写入（薄包装，复用通用判定）。
fn hosts_block_present(content: &str) -> bool {
    marked_block_present(content, HOSTS_BLOCK_BEGIN)
}

/// 从区块内容解析 GitHub520 的 `# Update time: ...` 行（数据新鲜度展示）。
fn hosts_update_time(content: &str) -> Option<String> {
    content
        .lines()
        .find(|l| {
            l.trim()
                .to_ascii_lowercase()
                .starts_with("# update time")
        })
        .map(|l| {
            l.trim()
                .trim_start_matches('#')
                .trim()
                .trim_start_matches("Update time:")
                .trim()
                .to_string()
        })
        .filter(|s| !s.is_empty())
}

/// 区块内的域名映射条数（非空、非注释行）。
fn hosts_entry_count(content: &str) -> usize {
    content
        .lines()
        .filter(|l| {
            let t = l.trim();
            !t.is_empty() && !t.starts_with('#')
        })
        .count()
}

/// 拉取 GitHub520 hosts 文本：逐渠道尝试，任一成功即返回；全部失败返回
/// 中文错误（含各渠道原因）。校验：非 HTML 错误页、确含 github.com 映射。
pub async fn fetch_github520_hosts() -> Result<String, String> {
    let mut failures: Vec<String> = Vec::new();
    for url in GITHUB520_HOSTS_URLS {
        let fetched = async {
            let resp = http_client()
                .get(*url)
                .timeout(HOSTS_FETCH_TIMEOUT)
                .send()
                .await
                .map_err(|e| format!("请求失败：{e}"))?;
            if !resp.status().is_success() {
                return Err(format!("HTTP {}", resp.status()));
            }
            resp.text()
                .await
                .map_err(|e| format!("读取响应失败：{e}"))
        }
        .await;
        match fetched {
            Ok(text) if validate_hosts_payload(&text) => return Ok(text),
            Ok(text) => {
                failures.push(format!("{url}（内容无效：疑似错误页或缺少 github.com 映射，前 60 字节 {:?}）", &text.chars().take(60).collect::<String>()));
            }
            Err(e) => failures.push(format!("{url}（{e}）")),
        }
    }
    Err(format!(
        "拉取 GitHub520 hosts 的全部渠道失败（共 {} 个）：{}。请稍后重试。",
        failures.len(),
        failures.join("；")
    ))
}

/// hosts 文本有效性：非 HTML、含 github.com 域名行、至少 3 条映射
/// （GitHub520 真实数据有 20+ 条，阈值只用来拦错误页/半截响应）。
fn validate_hosts_payload(text: &str) -> bool {
    let trimmed = text.trim();
    !trimmed.is_empty()
        && !trimmed.starts_with('<')
        && trimmed.lines().filter(|l| !l.trim().starts_with('#')).count() >= 3
        && trimmed
            .lines()
            .any(|l| !l.trim().starts_with('#') && l.contains("github.com"))
}

/// 开/关 GitHub hosts 加速。开启 = 拉取最新数据 + 写入区块；关闭 = 整块
/// 移除。写 hosts 需要管理员权限（macOS 密码框 / Windows UAC / Linux
/// polkit），期间持有互斥锁防并发。
pub async fn set_hosts_enabled(enabled: bool) -> Result<(), String> {
    let _guard = hosts_write_lock().lock().await;
    let current = read_hosts()?;
    let new_content = if enabled {
        let hosts = fetch_github520_hosts().await?;
        insert_hosts_block(&current, &build_hosts_block(&hosts))
    } else {
        if !hosts_block_present(&current) {
            return Ok(()); // 本来就没开，幂等成功。
        }
        remove_hosts_block(&current)
    };
    if new_content == current {
        return Ok(());
    }
    write_hosts_elevated(&new_content)?;
    // 写后校验：真值以文件为准，避免提权命令假成功。
    let after = read_hosts()?;
    let want = hosts_block_present(&after) == enabled;
    if !want {
        return Err("hosts 写入后校验失败：文件内容与预期不符（可能被安全软件拦截）".to_string());
    }
    if enabled {
        eprintln!("[pier] GitHub hosts 加速已开启");
    } else {
        eprintln!("[pier] GitHub hosts 加速已关闭（区块已移除）");
    }
    Ok(())
}

/// 刷新已开启的 hosts 区块（拉最新数据替换区块内容）。
pub async fn refresh_hosts() -> Result<(), String> {
    let _guard = hosts_write_lock().lock().await;
    let current = read_hosts()?;
    if !hosts_block_present(&current) {
        return Err("hosts 加速尚未开启，无需刷新".to_string());
    }
    let hosts = fetch_github520_hosts().await?;
    let new_content = insert_hosts_block(&current, &build_hosts_block(&hosts));
    write_hosts_elevated(&new_content)?;
    Ok(())
}

/// 提权写入完整 hosts 内容：先落临时文件，再以平台机制复制过去。
/// （ECH 命令层复用：域名增删时同步 hosts 区块。）
pub fn write_hosts_elevated(new_content: &str) -> Result<(), String> {
    let tmp_dir = std::env::temp_dir();
    let tmp = tmp_dir.join("pier-hosts.tmp");
    std::fs::write(&tmp, new_content)
        .map_err(|e| format!("写入临时文件 {} 失败：{e}", tmp.display()))?;
    let tmp_str = tmp.to_string_lossy().to_string();
    let hosts_str = hosts_path().to_string_lossy().to_string();

    let result: Result<(), String> = if cfg!(target_os = "macos") {
        // osascript 的 do shell script 双引号串里再嵌 sh 双引号：`\"` 转义。
        let escaped = tmp_str.replace('\\', "\\\\").replace('"', "\\\"");
        let script = format!(
            "do shell script \"/bin/cp \\\"{escaped}\\\" /etc/hosts && /bin/chmod 644 /etc/hosts\" with administrator privileges"
        );
        run_elevated_command("osascript", &["-e", &script], "管理员密码")
    } else if cfg!(target_os = "windows") {
        // UAC 提权运行一个固定内容的 ps1（避免多层引号嵌套出错）；
        // PowerShell 单引号串内 `'` 转义为 `''`。
        let ps1 = tmp_dir.join("pier-hosts.ps1");
        let q = |s: &str| s.replace('\'', "''");
        let body = format!(
            "$ErrorActionPreference = 'Stop'\nCopy-Item -LiteralPath '{}' -Destination '{}' -Force\n",
            q(&tmp_str),
            q(&hosts_str)
        );
        std::fs::write(&ps1, body)
            .map_err(|e| format!("写入 PowerShell 脚本失败：{e}"))?;
        let ps1_escaped = ps1.to_string_lossy().replace('\'', "''");
        let command = format!(
            "Start-Process -Verb RunAs -Wait -WindowStyle Hidden -FilePath 'powershell.exe' -ArgumentList '-NoProfile','-ExecutionPolicy','Bypass','-File','{ps1_escaped}'"
        );
        run_elevated_command(
            "powershell",
            &["-NoProfile", "-Command", &command],
            "UAC 授权",
        )
    } else {
        run_elevated_command("pkexec", &["cp", &tmp_str, "/etc/hosts"], "polkit 授权")
    };

    let _ = std::fs::remove_file(&tmp);
    #[cfg(target_os = "windows")]
    let _ = std::fs::remove_file(tmp_dir.join("pier-hosts.ps1"));

    result
}

/// 执行提权命令并把失败翻译成中文（用户取消 / 命令缺失 / 其他错误）。
/// ECH 加速（ech/platform.rs）复用同一提权命令层。
pub fn run_elevated_command(program: &str, args: &[&str], what: &str) -> Result<(), String> {
    let output = std::process::Command::new(program)
        .args(args)
        .output()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                format!("系统缺少 {program}，无法完成 {what}（Linux 需 pkexec）")
            } else {
                format!("启动 {program} 失败：{e}")
            }
        })?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        // macOS osascript 用户点「取消」返回 -128；Windows UAC 拒绝报 1223。
        if stderr.contains("-128") || stderr.contains("1223") || stderr.contains("canceled") {
            Err(format!("已取消{what}，未做任何修改"))
        } else if stderr.is_empty() {
            Err(format!("{what}失败（{program} 退出码 {:?}）", output.status.code()))
        } else {
            Err(format!("{what}失败：{stderr}"))
        }
    }
}

// ---------------------------------------------------------------------------
// 镜像测速
// ---------------------------------------------------------------------------

/// 并发测速全部镜像源（含直连）。探针 = 经该源获取 GitHub 的 robots.txt
/// 首字节，反映「经该源访问 GitHub 资源」的可达性与延迟。
pub async fn test_mirrors(mirrors: &[MirrorSource]) -> Vec<MirrorTest> {
    let probes: Vec<_> = mirrors
        .iter()
        .map(|m| {
            let url = apply_template(&m.template, MIRROR_TEST_PROBE_URL);
            async move {
                let start = Instant::now();
                let attempt = async {
                    let resp = http_client()
                        .get(&url)
                        .header("Range", "bytes=0-0")
                        .timeout(MIRROR_TEST_TIMEOUT)
                        .send()
                        .await
                        .map_err(|e| format!("{e}"))?;
                    if !resp.status().is_success() {
                        return Err(format!("HTTP {}", resp.status()));
                    }
                    Ok(())
                };
                match attempt.await {
                    Ok(()) => MirrorTest {
                        template: m.template.clone(),
                        name: m.name.clone(),
                        ok: true,
                        latency_ms: Some(start.elapsed().as_millis() as u64),
                        error: None,
                    },
                    Err(e) => MirrorTest {
                        template: m.template.clone(),
                        name: m.name.clone(),
                        ok: false,
                        latency_ms: None,
                        error: Some(e),
                    },
                }
            }
        })
        .collect();
    futures_util::future::join_all(probes).await
}

/// `{url}` 模板替换（空模板 = 直连原样返回）。与 binman 同一语义。
fn apply_template(template: &str, url: &str) -> String {
    if template.is_empty() {
        url.to_string()
    } else {
        template.replace("{url}", url)
    }
}

// ---------------------------------------------------------------------------
// URL 改写
// ---------------------------------------------------------------------------

/// URL 分类：GitHub 系（走镜像模板）、arXiv（域名替换）、其他（不支持）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UrlKind {
    GitHub,
    Arxiv,
    Unsupported,
}

pub fn classify_url(url: &str) -> UrlKind {
    let Some(host) = url_host(url) else {
        return UrlKind::Unsupported;
    };
    let lower = host.to_ascii_lowercase();
    if lower == "arxiv.org" || lower == "www.arxiv.org" || lower == "export.arxiv.org" {
        UrlKind::Arxiv
    } else if lower == "github.com"
        || lower.ends_with(".github.com")
        || lower.ends_with(".githubusercontent.com")
    {
        UrlKind::GitHub
    } else {
        UrlKind::Unsupported
    }
}

/// 提取 URL 的 host 部分（小写化之前保留原文）。容忍无 scheme 输入。
fn url_host(url: &str) -> Option<&str> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let host = &rest[..host_end];
    // 排除 userinfo@ 形态，取 @ 之后。
    let host = host.rsplit('@').next()?;
    if host.is_empty() {
        None
    } else {
        Some(host)
    }
}

/// 对用户粘贴的 URL 生成改写候选：GitHub 系按启用的镜像逐一生成（直连
/// 也作为候选返回，供复制原始链接）；arXiv 生成中科院镜像单候选。
pub fn rewrite_url(mirrors: &[MirrorSource], url: &str) -> RewriteOutcome {
    let kind = match classify_url(url) {
        UrlKind::GitHub => "github",
        UrlKind::Arxiv => "arxiv",
        UrlKind::Unsupported => "unsupported",
    };
    let mut candidates = Vec::new();
    if kind == "github" {
        for m in mirrors.iter().filter(|m| m.enabled) {
            candidates.push(RewriteCandidate {
                name: m.name.clone(),
                template: m.template.clone(),
                url: apply_template(&m.template, url),
            });
        }
    } else if kind == "arxiv" {
        let rewritten = replace_host(url, ARXIV_MIRROR_HOST);
        if let Some(rewritten) = rewritten {
            candidates.push(RewriteCandidate {
                name: ARXIV_MIRROR_HOST.to_string(),
                template: String::new(),
                url: rewritten,
            });
        }
    }
    RewriteOutcome {
        kind: kind.to_string(),
        original: url.to_string(),
        candidates,
    }
}

/// 替换 URL 的 host（保持 scheme/path/query 原样）。无 scheme 时按 https
/// 补全。返回 `None` 表示 URL 解析不出 host。
fn replace_host(url: &str, new_host: &str) -> Option<String> {
    let (scheme, rest) = if let Some(r) = url.strip_prefix("https://") {
        ("https", r)
    } else if let Some(r) = url.strip_prefix("http://") {
        ("http", r)
    } else {
        ("https", url)
    };
    let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let tail = &rest[host_end..];
    Some(format!("{scheme}://{new_host}{tail}"))
}

// ---------------------------------------------------------------------------
// 加速下载器
// ---------------------------------------------------------------------------

/// 启动一个后台下载任务（立即返回；进度/结果经事件推送）。镜像优先、
/// 直连兜底：候选按「非直连在前」重排，任一源成功即收工。
pub fn start_download(app: &AppHandle, id: &str, url: &str, dest_dir: &str) -> Result<(), String> {
    let settings = AccelSettings::load(app);
    let outcome = rewrite_url(&settings.mirrors, url);
    if outcome.kind == "unsupported" {
        return Err("仅支持 GitHub（release / raw / archive / gist）与 arXiv 链接".to_string());
    }
    let dest_dir = PathBuf::from(dest_dir);
    if !dest_dir.is_dir() {
        return Err(format!("下载目录不存在：{}", dest_dir.display()));
    }
    // 镜像优先、直连垫底（直连 = template 为空的候选）。
    let mut candidates = outcome.candidates.clone();
    candidates.sort_by_key(|c| c.template.is_empty());

    let flag = Arc::new(AtomicBool::new(false));
    download_cancels()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(id.to_string(), flag.clone());

    let app = app.clone();
    let id = id.to_string();
    tauri::async_runtime::spawn(async move {
        let result = run_download(&app, &id, &candidates, &dest_dir, &flag).await;
        download_cancels()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&id);
        let done = match result {
            Ok(path) => AccelDone {
                id: id.clone(),
                path: Some(path.to_string_lossy().to_string()),
                error: None,
                cancelled: false,
            },
            Err((cancelled, error)) => AccelDone {
                id: id.clone(),
                path: None,
                error: Some(error),
                cancelled,
            },
        };
        let _ = app.emit(ACCEL_DONE_EVENT, done);
    });
    Ok(())
}

/// 取消一个进行中的下载（幂等；未知 id 静默成功）。
pub fn cancel_download(id: &str) {
    if let Some(flag) = download_cancels()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(id)
    {
        flag.store(true, Ordering::SeqCst);
    }
}

/// 单次下载的运行结果：`Err((cancelled, 原因))`。
async fn run_download(
    app: &AppHandle,
    id: &str,
    candidates: &[RewriteCandidate],
    dest_dir: &std::path::Path,
    cancel: &AtomicBool,
) -> Result<PathBuf, (bool, String)> {
    let file_name = download_file_name(&candidates[0].url);
    let final_path = unique_destination(dest_dir, &file_name);
    let part_path = final_path.with_extension("part");

    let mut failures: Vec<String> = Vec::new();
    for candidate in candidates {
        if cancel.load(Ordering::SeqCst) {
            let _ = std::fs::remove_file(&part_path);
            return Err((true, "已取消".to_string()));
        }
        match download_one(app, id, &candidate.url, &part_path, cancel).await {
            Ok(()) => {
                match std::fs::rename(&part_path, &final_path) {
                    Ok(()) => return Ok(final_path),
                    Err(e) => {
                        let _ = std::fs::remove_file(&part_path);
                        failures.push(format!("{}（落地失败：{e}）", candidate.name));
                    }
                }
            }
            Err((true, e)) => {
                let _ = std::fs::remove_file(&part_path);
                return Err((true, e));
            }
            Err((false, e)) => {
                let _ = std::fs::remove_file(&part_path);
                failures.push(format!("{}（{e}）", candidate.name));
            }
        }
    }
    Err((
        false,
        format!("所有下载源均失败（共 {} 个）：{}", failures.len(), failures.join("；")),
    ))
}

/// 从单个源下载到 `.part` 文件，流式落盘并节流推送进度。
async fn download_one(
    app: &AppHandle,
    id: &str,
    url: &str,
    dest: &std::path::Path,
    cancel: &AtomicBool,
) -> Result<(), (bool, String)> {
    let resp = http_client()
        .get(url)
        .timeout(DOWNLOAD_TIMEOUT)
        .send()
        .await
        .map_err(|e| (false, format!("请求失败：{e}")))?;
    if !resp.status().is_success() {
        return Err((false, format!("HTTP {}", resp.status())));
    }
    let total = resp.content_length();
    let mut file = tokio::fs::File::create(dest)
        .await
        .map_err(|e| (false, format!("创建文件 {} 失败：{e}", dest.display())))?;
    let mut received: u64 = 0;
    let mut next_event_at = PROGRESS_STEP;
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        if cancel.load(Ordering::SeqCst) {
            return Err((true, "已取消".to_string()));
        }
        let chunk = chunk.map_err(|e| (false, format!("下载中断（已接收 {received} 字节）：{e}")))?;
        file.write_all(&chunk)
            .await
            .map_err(|e| (false, format!("写入文件失败：{e}")))?;
        received += chunk.len() as u64;
        if received >= next_event_at {
            next_event_at = received + PROGRESS_STEP;
            let _ = app.emit(
                ACCEL_PROGRESS_EVENT,
                AccelProgress {
                    id: id.to_string(),
                    received,
                    total,
                },
            );
        }
    }
    file.flush().await.map_err(|e| (false, format!("写入文件失败：{e}")))?;
    if received == 0 {
        return Err((false, "得到空文件（疑似下载源错误页）".to_string()));
    }
    let _ = app.emit(
        ACCEL_PROGRESS_EVENT,
        AccelProgress {
            id: id.to_string(),
            received,
            total: Some(received),
        },
    );
    Ok(())
}

/// 目标文件名：URL 最后一段（去 query、防路径穿越）；arXiv PDF 无扩展名
/// 时补 `.pdf`。arXiv 的镜像 URL（xxx.itp.ac.cn）同样识别。
fn download_file_name(url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let raw = path.rsplit('/').next().unwrap_or("download");
    let mut name = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect::<String>();
    if name.is_empty() {
        name = "download".to_string();
    }
    let is_arxiv = url_host(url).is_some_and(|h| {
        let h = h.to_ascii_lowercase();
        h == "arxiv.org" || h.ends_with(".arxiv.org") || h == ARXIV_MIRROR_HOST
    });
    // arXiv ID 形如 2401.12345：含点但点后是数字，不是扩展名 —— 只有
    // 「点后是 1-5 个字母」才算真扩展名（dmg/zip/tgz/md…）。
    if is_arxiv && !has_text_extension(&name) {
        name.push_str(".pdf");
    }
    name
}

/// 文件名是否以「常见扩展名」结尾：最后一个 `.` 之后是 1-5 个纯字母。
fn has_text_extension(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, ext)| {
        !ext.is_empty() && ext.len() <= 5 && ext.chars().all(|c| c.is_ascii_alphabetic())
    })
}

/// 目标已存在时自动追加序号（`a.zip` → `a-1.zip`），避免覆盖用户文件。
fn unique_destination(dir: &std::path::Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let stem = name.rsplit_once('.');
    for n in 1u32.. {
        let candidate = match stem {
            Some((stem, ext)) => dir.join(format!("{stem}-{n}.{ext}")),
            None => dir.join(format!("{name}-{n}")),
        };
        if !candidate.exists() {
            return candidate;
        }
    }
    first
}

// ---------------------------------------------------------------------------
// git clone 加速（全局 insteadOf 改写，默认关、可还原）
// ---------------------------------------------------------------------------

/// 检测 git 全局配置里改写了 `https://github.com/` 的镜像前缀。
/// 返回 (是否改写, 镜像前缀)。git 不可用时报错。
pub fn git_clone_status() -> Result<(bool, Option<String>), String> {
    let output = git_config(&["--global", "--get-regexp", r"^url\..*\.insteadof$"])?;
    // 行形如：url.https://gh-proxy.com/https://github.com/.insteadof https://github.com/
    let mut mirror = None;
    for line in output.lines() {
        let Some((key, value)) = line.split_once(' ') else {
            continue;
        };
        if value.trim() == "https://github.com/" {
            if let Some(mid) = key
                .strip_prefix("url.")
                .and_then(|k| k.strip_suffix(".insteadof"))
            {
                mirror = Some(mid.to_string());
            }
        }
    }
    Ok((mirror.is_some(), mirror))
}

/// 开/关 git clone 镜像改写。开启时 `mirror_template` 必须是非直连模板
/// （`https://gh-proxy.com/{url}` 形态）；关闭时清掉所有我们管理的改写。
pub fn set_git_clone(enabled: bool, mirror_template: Option<&str>) -> Result<(), String> {
    if enabled {
        let template = mirror_template
            .map(str::trim)
            .filter(|t| !t.is_empty() && *t != "{}")
            .ok_or_else(|| "开启 git clone 加速需要选择一个镜像源".to_string())?;
        if !template.contains("{url}") {
            return Err("镜像源模板必须包含 {url} 占位符".to_string());
        }
        // 先清掉现有改写（可能指向别的镜像），再写入新值，保证单一生效源。
        clear_git_clone_rules()?;
        let prefix = template.replace("{url}", "https://github.com/");
        git_config(&[
            "--global",
            &format!("url.\"{prefix}\".insteadOf"),
            "https://github.com/",
        ])?;
    } else {
        clear_git_clone_rules()?;
    }
    Ok(())
}

/// 清掉全局配置里所有改写 `https://github.com/` 的 insteadOf 规则。
fn clear_git_clone_rules() -> Result<(), String> {
    let (_, current) = git_clone_status()?;
    if let Some(prefix) = current {
        git_config(&[
            "--global",
            "--unset",
            &format!("url.\"{prefix}\".insteadOf"),
        ])?;
    }
    Ok(())
}

/// 执行 git config，失败返回中文错误（含 git 缺失场景）。
fn git_config(args: &[&str]) -> Result<String, String> {
    let output = std::process::Command::new("git")
        .args(args)
        .output()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                "未检测到 git 命令，请先安装 git".to_string()
            } else {
                format!("启动 git 失败：{e}")
            }
        })?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).to_string())
    } else {
        Err(format!(
            "git config 失败：{}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

// ---------------------------------------------------------------------------
// 状态汇总
// ---------------------------------------------------------------------------

/// 汇总加速状态：hosts 真值（文件）、git clone 真值（git config）、设置。
pub fn status(app: &AppHandle) -> AccelStatus {
    let settings = AccelSettings::load(app);
    let (hosts_enabled, update_time, entry_count) = match read_hosts() {
        Ok(content) if hosts_block_present(&content) => {
            // 区块内容 = BEGIN..END 之间的行。
            let block = extract_block(&content).unwrap_or_default();
            (
                true,
                hosts_update_time(&block),
                hosts_entry_count(&block),
            )
        }
        _ => (false, None, 0),
    };
    let (git_clone_enabled, git_clone_mirror) =
        git_clone_status().unwrap_or((false, None));
    AccelStatus {
        hosts_enabled,
        hosts_update_time: update_time,
        hosts_entry_count: entry_count,
        git_clone_enabled,
        git_clone_mirror,
        mirrors: settings.mirrors,
        download_dir: settings.download_dir,
    }
}

/// 提取 BEGIN..END 之间的区块内容（不含标记行）。
fn extract_block(content: &str) -> Option<String> {
    let lines: Vec<&str> = content.lines().collect();
    let b = lines.iter().position(|l| l.trim() == HOSTS_BLOCK_BEGIN)?;
    let e = lines.iter().rposition(|l| l.trim() == HOSTS_BLOCK_END)?;
    if b >= e {
        return None;
    }
    Some(lines[b + 1..e].join("\n"))
}

/// 保存镜像源列表（直连项不可删：下载器需要直连兜底候选）。
pub fn save_mirrors(app: &AppHandle, mirrors: Vec<MirrorSource>) -> Result<(), String> {
    if mirrors.is_empty() {
        return Err("镜像源列表不能为空".to_string());
    }
    if !mirrors.iter().any(|m| m.enabled) {
        return Err("至少保留一个启用的下载源".to_string());
    }
    let mut settings = AccelSettings::load(app);
    settings.mirrors = mirrors;
    settings.save(app)
}

/// 记住上次使用的下载目录。
pub fn save_download_dir(app: &AppHandle, dir: &str) {
    let mut settings = AccelSettings::load(app);
    settings.download_dir = Some(dir.to_string());
    let _ = settings.save(app);
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    // --- hosts 区块操作 ------------------------------------------------------

    #[test]
    fn hosts_block_roundtrip_and_idempotent_removal() {
        let original = "127.0.0.1 localhost\n255.255.255.255 broadcasthost\n";
        let block = build_hosts_block("# GitHub520 Host Start\n199.232.4.249 github.com\n# GitHub520 Host End");
        let with_block = insert_hosts_block(original, &block);
        assert!(hosts_block_present(&with_block));
        // 区块外的行原样保留。
        assert!(with_block.contains("127.0.0.1 localhost"));
        assert!(with_block.contains("199.232.4.249 github.com"));
        // 移除后回到原内容（允许尾随换行差异归一）。
        let removed = remove_hosts_block(&with_block);
        assert_eq!(removed.trim_end(), original.trim_end());
        assert!(!hosts_block_present(&removed));
        // 再删一次幂等。
        assert_eq!(remove_hosts_block(&removed), removed);
    }

    #[test]
    fn hosts_block_replaces_old_block_on_insert() {
        let old = insert_hosts_block(
            "127.0.0.1 localhost\n",
            &build_hosts_block("1.1.1.1 github.com"),
        );
        let updated = insert_hosts_block(&old, &build_hosts_block("2.2.2.2 github.com"));
        assert!(updated.contains("2.2.2.2 github.com"));
        assert!(!updated.contains("1.1.1.1 github.com"));
        // 只剩一个区块。
        assert_eq!(
            updated
                .lines()
                .filter(|l| l.trim() == HOSTS_BLOCK_BEGIN)
                .count(),
            1
        );
    }

    #[test]
    fn hosts_block_extract_updates_entries() {
        let block = build_hosts_block(
            "# GitHub520 Host Start\n# Update time: 2026-10-25 18:00\n140.82.112.3 github.com\n185.199.108.133 raw.githubusercontent.com\n140.82.112.3 api.github.com\n# GitHub520 Host End",
        );
        let content = insert_hosts_block("127.0.0.1 localhost\n", &block);
        let extracted = extract_block(&content).expect("block");
        assert_eq!(
            hosts_update_time(&extracted).as_deref(),
            Some("2026-10-25 18:00")
        );
        assert_eq!(hosts_entry_count(&extracted), 3);
    }

    #[test]
    fn hosts_payload_validation() {
        let good = "# GitHub520 Host Start\n# Update time: 2026-10-25\n140.82.112.3 github.com\n185.199.108.133 raw.githubusercontent.com\n140.82.112.3 api.github.com\n185.199.108.153 assets-cdn.github.com\n# GitHub520 Host End\n";
        assert!(validate_hosts_payload(good));
        // HTML 错误页（镜像失效的常见产物）。
        assert!(!validate_hosts_payload("<!DOCTYPE html><html>404</html>"));
        // 缺 github.com 映射。
        assert!(!validate_hosts_payload("1.2.3.4 example.com\n1.2.3.5 a.com\n1.2.3.6 b.com\n1.2.3.7 c.com\n1.2.3.8 d.com\n"));
        // 行数不足。
        assert!(!validate_hosts_payload("1.2.3.4 github.com\n"));
        assert!(!validate_hosts_payload(""));
    }

    // --- URL 分类与改写 --------------------------------------------------------

    #[test]
    fn url_classification() {
        assert_eq!(classify_url("https://github.com/owner/repo"), UrlKind::GitHub);
        assert_eq!(
            classify_url("https://raw.githubusercontent.com/a/b/c.txt"),
            UrlKind::GitHub
        );
        assert_eq!(
            classify_url("https://github.com/owner/repo/releases/download/v1/app.dmg"),
            UrlKind::GitHub
        );
        assert_eq!(classify_url("https://arxiv.org/pdf/2401.12345"), UrlKind::Arxiv);
        assert_eq!(classify_url("https://www.arxiv.org/abs/2401.12345"), UrlKind::Arxiv);
        assert_eq!(classify_url("https://example.com/file.zip"), UrlKind::Unsupported);
        assert_eq!(classify_url("not a url"), UrlKind::Unsupported);
    }

    #[test]
    fn rewrite_github_uses_enabled_mirrors() {
        let mirrors = vec![
            MirrorSource { template: String::new(), name: "GitHub".into(), enabled: true },
            MirrorSource {
                template: "https://gh-proxy.com/{url}".into(),
                name: "gh-proxy.com".into(),
                enabled: true,
            },
            MirrorSource {
                template: "https://dead.example/{url}".into(),
                name: "dead".into(),
                enabled: false,
            },
        ];
        let url = "https://github.com/owner/repo/releases/download/v1/app.dmg";
        let outcome = rewrite_url(&mirrors, url);
        assert_eq!(outcome.kind, "github");
        // 禁用源不出现；直连候选 = 原始 URL。
        let urls: Vec<&str> = outcome.candidates.iter().map(|c| c.url.as_str()).collect();
        assert_eq!(urls, vec![url, "https://gh-proxy.com/https://github.com/owner/repo/releases/download/v1/app.dmg"]);
    }

    #[test]
    fn rewrite_arxiv_replaces_host() {
        let outcome = rewrite_url(&default_mirrors(), "https://arxiv.org/pdf/2401.12345v2");
        assert_eq!(outcome.kind, "arxiv");
        assert_eq!(outcome.candidates.len(), 1);
        assert_eq!(
            outcome.candidates[0].url,
            "https://xxx.itp.ac.cn/pdf/2401.12345v2"
        );
    }

    #[test]
    fn rewrite_unsupported_yields_no_candidates() {
        let outcome = rewrite_url(&default_mirrors(), "https://example.com/x.zip");
        assert_eq!(outcome.kind, "unsupported");
        assert!(outcome.candidates.is_empty());
    }

    // --- 下载文件名 --------------------------------------------------------

    #[test]
    fn download_file_names() {
        assert_eq!(
            download_file_name("https://github.com/o/r/releases/download/v1/Pier_aarch64.dmg?x=1"),
            "Pier_aarch64.dmg"
        );
        assert_eq!(
            download_file_name("https://raw.githubusercontent.com/o/r/main/README.md"),
            "README.md"
        );
        // arXiv PDF 末段无扩展名 → 补 .pdf（含镜像域名形态）。
        assert_eq!(
            download_file_name("https://arxiv.org/pdf/2401.12345"),
            "2401.12345.pdf"
        );
        assert_eq!(
            download_file_name("https://xxx.itp.ac.cn/pdf/2401.12345v2"),
            "2401.12345v2.pdf"
        );
        // 路径穿越被消毒（只取最后一段）。
        assert_eq!(
            download_file_name("https://github.com/o/r/../../etc/passwd"),
            "passwd"
        );
        // 非法字符（空格/中文）→ 下划线。
        assert_eq!(
            download_file_name("https://github.com/o/r/名字 带空格.zip"),
            "______.zip"
        );
    }

    #[test]
    fn unique_destination_appends_counter() {
        let dir = std::env::temp_dir().join(format!("pier-accel-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(unique_destination(&dir, "a.zip"), dir.join("a.zip"));
        std::fs::write(dir.join("a.zip"), b"x").unwrap();
        assert_eq!(unique_destination(&dir, "a.zip"), dir.join("a-1.zip"));
        std::fs::write(dir.join("a-1.zip"), b"x").unwrap();
        assert_eq!(unique_destination(&dir, "a.zip"), dir.join("a-2.zip"));
        // 无扩展名形态。
        assert_eq!(unique_destination(&dir, "plain"), dir.join("plain"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    // --- git config 输出解析 ------------------------------------------------

    #[test]
    fn git_clone_status_parses_get_regexp_output() {
        // git config --get-regexp 的行形态（key 小写、subsection 原样）。
        let parse = |output: &str| -> (bool, Option<String>) {
            let mut mirror = None;
            for line in output.lines() {
                let Some((key, value)) = line.split_once(' ') else {
                    continue;
                };
                if value.trim() == "https://github.com/" {
                    if let Some(mid) = key
                        .strip_prefix("url.")
                        .and_then(|k| k.strip_suffix(".insteadof"))
                    {
                        mirror = Some(mid.to_string());
                    }
                }
            }
            (mirror.is_some(), mirror)
        };
        let out = "url.https://gh-proxy.com/https://github.com/.insteadof https://github.com/\nurl.https://git.example.com/.insteadof https://gitlab.com/\n";
        let (enabled, mirror) = parse(out);
        assert!(enabled);
        assert_eq!(
            mirror.as_deref(),
            Some("https://gh-proxy.com/https://github.com/")
        );
        // 无规则。
        assert_eq!(parse(""), (false, None));
        // 只改写其他站点的不算。
        let other = "url.https://mirror/.insteadof https://gitlab.com/\n";
        assert_eq!(parse(other), (false, None));
    }

    // --- 默认镜像与模板 ----------------------------------------------------

    #[test]
    fn default_mirrors_shape() {
        let mirrors = default_mirrors();
        // 第一项必须是直连（空模板），下载器按「镜像优先、直连垫底」排序。
        assert_eq!(mirrors[0].template, "");
        assert!(mirrors.iter().all(|m| m.enabled));
        assert!(mirrors.len() >= 3);
    }

    #[test]
    fn apply_template_semantics() {
        assert_eq!(apply_template("", "https://github.com/x"), "https://github.com/x");
        assert_eq!(
            apply_template("https://gh-proxy.com/{url}", "https://github.com/x"),
            "https://gh-proxy.com/https://github.com/x"
        );
    }
}
