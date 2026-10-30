// 三平台系统操作 —— ECH 加速的开启/关闭/卸载全部在「一次提权」内完成。
//
// 开启（enable_elevated）：lo0 alias(仅 macOS) + 写 hosts 区块 + 装 CA 信任
//   + 后台 spawn daemon —— 单次管理员授权，四件事原子完成；
// 关闭（disable_elevated）：kill daemon + 清 hosts 区块（+ lo0 alias 移除）；
// 卸载（uninstall_elevated）：关闭 + 从系统证书库删除本地 CA。
//
// 平台矩阵（提权命令形态参照 accelerator.rs 已验证的模式）：
//   macOS   osascript do shell script ... with administrator privileges
//   Windows UAC via PowerShell Start-Process -Verb RunAs
//   Linux   pkexec sh -c
//
// 用户取消授权 / 命令失败都返回中文错误且不做任何修改（先落地临时文件再
// 提权复制，写后由调用方读回校验真值）。

use std::path::{Path, PathBuf};

use crate::accelerator::run_elevated_command;
use crate::ech::certs::CA_COMMON_NAME;
use crate::ech::{ECH_HTTP_PORT, ECH_HTTPS_PORT, ECH_LISTEN_IP};

/// 当前应用二进制路径（spawn daemon 用）。
pub fn current_binary() -> Result<PathBuf, String> {
    std::env::current_exe().map_err(|e| format!("无法确定应用二进制路径：{e}"))
}

/// 单引号 shell 转义（osascript / sh -c 内层）。
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// PowerShell 单引号转义。
fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// 把 shell 片段序列喂给 osascript（串行执行，任一失败整体失败）。
fn run_macos_elevated(script_body: &str, what: &str) -> Result<(), String> {
    let script = format!(
        "do shell script {} with administrator privileges",
        sh_quote(script_body)
    );
    run_elevated_command("osascript", &["-e", &script], what)
}

/// 把 PowerShell 语句串喂给 UAC（Start-Process -Verb RunAs -Wait）。
fn run_windows_elevated(ps_body: &str, what: &str) -> Result<(), String> {
    let command = format!(
        "Start-Process -Verb RunAs -Wait -WindowStyle Hidden -FilePath 'powershell.exe' -ArgumentList '-NoProfile','-ExecutionPolicy','Bypass','-Command',{}",
        ps_quote(ps_body)
    );
    run_elevated_command(
        "powershell",
        &["-NoProfile", "-Command", &command],
        what,
    )
}

/// Linux pkexec 串行 shell。
fn run_linux_elevated(script_body: &str, what: &str) -> Result<(), String> {
    run_elevated_command("pkexec", &["sh", "-c", script_body], what)
}

/// 平台无关的提权入口（当前调用点各自直达平台分支；保留为未来
/// 「同一脚本跨平台执行」的统一入口）。
#[allow(dead_code)]
fn run_elevated(script_body: &str, ps_body: &str, what: &str) -> Result<(), String> {
    if cfg!(target_os = "macos") {
        run_macos_elevated(script_body, what)
    } else if cfg!(target_os = "windows") {
        run_windows_elevated(ps_body, what)
    } else {
        run_linux_elevated(script_body, what)
    }
}

/// 开启加速：alias + hosts + CA 信任 + spawn daemon，一次提权完成。
///
/// * `hosts_tmp`     — 已生成好的新 hosts 全文临时文件（含 ech 区块）；
/// * `ca_cert`       — 本地 CA 证书路径（add-trusted-cert / Import-Certificate）；
/// * `data_dir`      — app 数据目录（daemon 参数与日志位置）；
/// * `binary`        — 应用二进制（`--ech-accel-daemon` 子命令）。
pub fn enable_elevated(
    hosts_tmp: &Path,
    ca_cert: &Path,
    data_dir: &Path,
    binary: &Path,
) -> Result<(), String> {
    let log_path = crate::ech::ech_dir(data_dir).join("daemon.log");
    let hosts_str = hosts_tmp.to_string_lossy().to_string();
    let ca_str = ca_cert.to_string_lossy().to_string();
    let bin_str = binary.to_string_lossy().to_string();
    let data_str = data_dir.to_string_lossy().to_string();
    let log_str = log_path.to_string_lossy().to_string();

    if cfg!(target_os = "macos") {
        let body = format!(
            "ifconfig lo0 alias {ECH_LISTEN_IP} up; \
             /bin/cp {hosts} /etc/hosts && /bin/chmod 644 /etc/hosts && \
             security add-trusted-cert -d -r trustRoot -k /Library/Keychains/System.keychain {ca} && \
             nohup {bin} --ech-accel-daemon {data} >> {log} 2>&1 &",
            hosts = sh_quote(&hosts_str),
            ca = sh_quote(&ca_str),
            bin = sh_quote(&bin_str),
            data = sh_quote(&data_str),
            log = sh_quote(&log_str),
        );
        run_macos_elevated(&body, "管理员授权")
    } else if cfg!(target_os = "windows") {
        // Start-Process 启动的 daemon 独立于提权 PowerShell 存活；
        // -WindowStyle Hidden 防止控制台闪现。
        let ps = format!(
            "$ErrorActionPreference = 'Stop'; Import-Certificate -FilePath {ca} -CertStoreLocation Cert:\\LocalMachine\\Root; Copy-Item -LiteralPath {hosts} -Destination $env:SystemRoot\\System32\\drivers\\etc\\hosts -Force; Start-Process -FilePath {bin} -ArgumentList '--ech-accel-daemon',{data} -WindowStyle Hidden",
            ca = ps_quote(&ca_str),
            hosts = ps_quote(&hosts_str),
            bin = ps_quote(&bin_str),
            data = ps_quote(&data_str),
        );
        run_windows_elevated(&ps, "UAC 授权")
    } else {
        let body = format!(
            "/bin/cp {hosts} /etc/hosts && \
             cp {ca} /usr/local/share/ca-certificates/pier-ech.crt && update-ca-certificates 2>/dev/null; \
             nohup {bin} --ech-accel-daemon {data} >> {log} 2>&1 &",
            hosts = sh_quote(&hosts_str),
            ca = sh_quote(&ca_str),
            bin = sh_quote(&bin_str),
            data = sh_quote(&data_str),
            log = sh_quote(&log_str),
        );
        run_linux_elevated(&body, "polkit 授权")
    }
}

/// 关闭加速：kill daemon + 写入清理后的 hosts（+ macOS 移除 alias）。
pub fn disable_elevated(pid: Option<u32>, hosts_tmp: &Path) -> Result<(), String> {
    let hosts_str = hosts_tmp.to_string_lossy().to_string();
    if cfg!(target_os = "macos") {
        let kill = pid
            .map(|p| format!("kill {p} 2>/dev/null; "))
            .unwrap_or_default();
        let body = format!(
            "{kill}/bin/cp {hosts} /etc/hosts && /bin/chmod 644 /etc/hosts && ifconfig lo0 -alias {ECH_LISTEN_IP} 2>/dev/null; true",
            hosts = sh_quote(&hosts_str),
        );
        run_macos_elevated(&body, "管理员授权")
    } else if cfg!(target_os = "windows") {
        let kill = pid
            .map(|p| format!("Stop-Process -Id {p} -Force -ErrorAction SilentlyContinue; "))
            .unwrap_or_default();
        let ps = format!(
            "{kill}Copy-Item -LiteralPath {hosts} -Destination $env:SystemRoot\\System32\\drivers\\etc\\hosts -Force",
            hosts = ps_quote(&hosts_str)
        );
        run_windows_elevated(&ps, "UAC 授权")
    } else {
        let kill = pid
            .map(|p| format!("kill {p} 2>/dev/null; "))
            .unwrap_or_default();
        let body = format!(
            "{kill}/bin/cp {hosts} /etc/hosts",
            hosts = sh_quote(&hosts_str)
        );
        run_linux_elevated(&body, "polkit 授权")
    }
}

/// 彻底卸载：关闭 + 从系统证书库删除本地 CA。
pub fn uninstall_elevated(pid: Option<u32>, hosts_tmp: &Path) -> Result<(), String> {
    // 先做关闭（失败不阻断卸载 —— 用户要的是清干净）。
    let _ = disable_elevated(pid, hosts_tmp);
    if cfg!(target_os = "macos") {
        let body = format!(
            "security delete-certificate -c {cn} /Library/Keychains/System.keychain 2>/dev/null; true",
            cn = sh_quote(CA_COMMON_NAME)
        );
        run_macos_elevated(&body, "管理员授权")
    } else if cfg!(target_os = "windows") {
        let ps = format!(
            "Get-ChildItem Cert:\\LocalMachine\\Root | Where-Object {{ $_.Subject -like {pat} }} | Remove-Item",
            pat = ps_quote(&format!("*{CA_COMMON_NAME}*"))
        );
        run_windows_elevated(&ps, "UAC 授权")
    } else {
        run_linux_elevated(
            "rm -f /usr/local/share/ca-certificates/pier-ech.crt && update-ca-certificates --fresh 2>/dev/null; true",
            "polkit 授权",
        )
    }
}

/// 诊断信息展示用：监听摘要（提权提示文案由前端 i18n 承担）。
pub fn listen_summary() -> String {
    format!("{ECH_LISTEN_IP}:{ECH_HTTP_PORT} → 301, {ECH_LISTEN_IP}:{ECH_HTTPS_PORT} → ECH 反代")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sh_quote_escapes_single_quotes() {
        assert_eq!(sh_quote("/app/a b"), "'/app/a b'");
        assert_eq!(sh_quote("it's"), "'it'\\''s'");
        assert_eq!(sh_quote("/Applications/圣手码头.app"), "'/Applications/圣手码头.app'");
    }

    #[test]
    fn ps_quote_escapes_quotes() {
        assert_eq!(ps_quote("a'b"), "'a''b'");
        assert_eq!(ps_quote("plain"), "'plain'");
    }

    #[test]
    fn listen_summary_mentions_both_ports() {
        let s = listen_summary();
        assert!(s.contains("301"));
        assert!(s.contains("ECH"));
    }
}
