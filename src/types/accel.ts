// 网络加速（v0.8.0）—— 与 src-tauri/src/models.rs 的 Accelerator 模型
// 保持同步（camelCase 由 serde rename_all 保证）。

export interface MirrorSource {
  /** URL 模板，`{url}` 为占位符；空串 = 直连 GitHub。 */
  template: string;
  /** 显示名（通常是镜像域名）。 */
  name: string;
  enabled: boolean;
}

export interface MirrorTest {
  template: string;
  name: string;
  ok: boolean;
  latencyMs?: number;
  error?: string;
}

export interface AccelStatus {
  hostsEnabled: boolean;
  hostsUpdateTime?: string;
  hostsEntryCount: number;
  gitCloneEnabled: boolean;
  gitCloneMirror?: string;
  mirrors: MirrorSource[];
  downloadDir?: string;
}

export interface RewriteCandidate {
  name: string;
  template: string;
  url: string;
}

export interface RewriteOutcome {
  kind: "github" | "arxiv" | "unsupported";
  original: string;
  candidates: RewriteCandidate[];
}

export interface AccelProgress {
  id: string;
  received: number;
  total?: number;
}

export interface AccelDone {
  id: string;
  path?: string;
  error?: string;
  cancelled?: boolean;
}

/** 前端本地的下载任务视图(进度由事件驱动更新)。 */
export interface DownloadTask {
  id: string;
  url: string;
  name: string;
  received: number;
  total?: number;
  status: "downloading" | "done" | "error" | "cancelled";
  path?: string;
  error?: string;
}

// ---------------------------------------------------------------------------
// ECH 站点加速 (v0.9.0)
// ---------------------------------------------------------------------------

export interface EchStatus {
  /** settings 里的开关（意图）；实际是否在服务看 listening。 */
  enabled: boolean;
  /** daemon 是否在监听 127.211.73.84:443（TCP 探测真值）。 */
  listening: boolean;
  pid?: number;
  /** 本地证书（CA + leaf）是否就绪。 */
  certsReady: boolean;
  /** hosts 里是否已写入 ECH 区块。 */
  hostsPresent: boolean;
  domains: string[];
  customDoh: string[];
  listen: string;
}

export interface EchDomainProbe {
  domain: string;
  /** DoH 能否拿到 ech 参数（无 = 该域名无法 ECH 加速）。 */
  echAvailable: boolean;
  usedEndpoint?: string;
  error?: string;
}
