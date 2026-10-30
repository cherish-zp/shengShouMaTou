// daemon 生命周期管理（UI 进程侧）：状态探测 + PID 文件读取。
// 提权 spawn/kill 的平台细节在 platform.rs。

use std::path::Path;
use std::time::Duration;

use crate::ech::{ECH_HTTPS_PORT, ECH_LISTEN_IP};

/// 探测 443 是否可连（250ms 预算，参考实现的探活语义）。
pub async fn probe_listening() -> bool {
    probe_addr(&format!("{ECH_LISTEN_IP}:{ECH_HTTPS_PORT}")).await
}

/// 实际的探活实现（async 原生）。
pub async fn probe_addr(addr: &str) -> bool {
    tokio::time::timeout(Duration::from_millis(250), tokio::net::TcpStream::connect(addr))
        .await
        .map(|r| r.is_ok())
        .unwrap_or(false)
}

pub fn read_pid(dir: &Path) -> Option<u32> {
    std::fs::read_to_string(dir.join("daemon.pid"))
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn probe_refuses_closed_port_quickly() {
        // 用一个大概率没人监听的本地端口验证探测能快速失败。
        let start = std::time::Instant::now();
        let ok = probe_addr("127.0.0.1:59999").await;
        assert!(!ok);
        assert!(start.elapsed() < std::time::Duration::from_secs(2));
    }

    #[test]
    fn read_pid_missing_file_is_none() {
        let dir = std::env::temp_dir().join(format!("pier-ech-pid-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(read_pid(&dir), None);
        std::fs::write(dir.join("daemon.pid"), "12345\n").unwrap();
        assert_eq!(read_pid(&dir), Some(12345));
        std::fs::write(dir.join("daemon.pid"), "not-a-pid").unwrap();
        assert_eq!(read_pid(&dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
