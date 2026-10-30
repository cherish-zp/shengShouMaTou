# 圣手码头 v0.9.0「ECH 站点加速」——linux.do 等 SNI 阻断站点的免代理访问

## Context

linux.do 被运营商 SNI 阻断（TLS 握手时 SNI 明文暴露即被 RST），纯 hosts 优选无效、Watt Toolkit 类 SNI 伪造对 Cloudflare 站点无效。唯一免代理正解是 **ECH（Encrypted Client Hello，RFC 9849）**：加密 SNI 绕过阻断。

用户要求把此能力集成进圣手码头，**macOS + Windows 通用**。经两轮深度调研（参考实现 fjh1997/Linux.do-Accelerator 架构剖析 + Rust 生态核查）与用户三决策确认：
- **路线 A 完整集成**：hosts 劫持 + 自签证书本地 TLS 终结 + DoH 取 ECH key + rustls ECH 出站（知情推翻 v0.8.0「不装 CA 证书」边界）
- **出站校验真证书链**（比参考实现的不校验更安全）
- **域名通用化**：任意 ECH 站点可添加，linux.do 域名族为内置默认

技术栈全部现成：rustls 0.23.46+ 原生 ECH（`features=["ech","aws_lc_rs"]`，RFC 9849 定稿）、hickory-proto 原生解析 HTTPS RR(type 65)、rcgen 0.14 证书工厂、hyper 反代。仓库已有的 hosts 三平台提权写入（`accelerator.rs` 的 osascript/UAC/pkexec 模式）直接复用。

## 架构（数据流）

```
浏览器 → hosts(标记区块) → 127.211.73.84:443
  → [daemon(root/管理员, 纯 tokio, 不初始化 Tauri UI)]
    TLS 终结(自签 leaf, ALPN h2/http1.1) → Host 白名单(域名列表)
    → DoH 查 A/AAAA + HTTPS RR 取 ECHConfig(hickory-proto 解析)
    → rustls ECH 出站(inner SNI=真域名, outer=public_name, 校验真证书链)
    → hyper h2 连接池 → Cloudflare 边缘
```

**提权模型**（参考实现验证过的路径）：macOS 绑 443 必须 root → UI 进程用 osascript 提权 spawn `pier --ech-accel-daemon`（同二进制子命令，顺带 `ifconfig lo0 alias 127.211.73.84 up`——仅 macOS 需要）；Windows 用 UAC runas spawn（无需 alias，可直接绑 443）；Linux pkexec。管理靠 PID 文件 + TCP 探测（对齐参考实现 service.rs 模式），关闭 = 提权 kill + 清 hosts + 卸证书（证书卸载单独按钮）。

## 实施（M0 风险前置 → Rust 引擎 → 前端 → 验证）

### M0：两项实测（先于开发，失败则调整 DoH 策略）
1. 关代理后实测公共 DoH（阿里 223.5.5.5/resolve、doh.pub、Cloudflare）对 linux.do 的 HTTPS RR 是否返回 `ech` 参数——参考实现用私人 DoH 暗示公共递归可能剥 ECH。内置端点列表 = 实测可用者 + 参考实现同款私人 DoH（`https://aaa.ddd.oaifree.com/query-dns`）+ 用户自定义，运行时自动探测择优。
2. rustls 官方 `ech-client` example 跑通 linux.do ECH 出站（验证 GFW 对 ECH 外层 SNI 的干扰现状）。

### Rust 侧：新模块 `src-tauri/src/ech/`（约 1500 行）
- **`ech/doh.rs`**：DoH JSON 客户端（复用 `util.rs` 的 `http_client()`）+ hickory-proto 解析 HTTPS RR（ech/ipv4hint/public_name）+ 多端点 failover + TTL 缓存
- **`ech/certs.rs`**：rcgen CA（CN=圣手码头 ECH Root，ECDSA P-256，私钥 600 存 `app_data_dir/ech/`）+ 按域名列表签 leaf（域名列表 SHA256 hash 复用机制，列表变更自动重签）
- **`ech/proxy.rs`**：核心引擎——80 端口 301 重定向；443 TLS 终结 + hyper 反代（h2 连接池 + http1 回退、hop-by-hop 头过滤、Host 白名单）+ ECH 强制出站（`EchMode::Enable`，**真证书校验**：inner SNI 走 rustls 标准 verifier + webpki-roots）
- **`ech/daemon.rs`**：`--ech-accel-daemon` headless 模式（main.rs 分支，root 下不初始化 Tauri）、PID 文件、健康探测
- **`ech/platform.rs`**：三平台差异——提权 spawn/kill daemon、证书安装/卸载（macOS `security add-trusted-cert`；Windows PowerShell `Import-Certificate`→`Cert:\LocalMachine\Root`；Linux update-ca-trust + NSS 可选）、macOS lo0 alias、DNS 缓存刷新（复用 accelerator.rs 提权模式）
- **hosts**：在 `accelerator.rs` 区块机制上扩展第二个标记区块（`# BEGIN sheng-shou-ma-tou ech-accel`）写 `127.211.73.84 <域名>`
- **`models.rs`/`commands.rs`**：`EchStatus`（daemon/证书/DoH/域名列表）+ 命令 `ech_status / ech_set_enabled / ech_add_domain(带预检) / ech_remove_domain / ech_uninstall`
- **域名预检**：添加时 DoH 实查 HTTPS RR 有无 `ech` 参数，无则拒绝并提示原因
- 依赖新增：`rustls(ech,aws_lc_rs)`、`tokio-rustls`、`hyper`、`http-body-util`、`rcgen`、`hickory-proto`

### 前端：加速页新增「ECH 站点加速」卡片
- 总开关（开启 = 一次提权完成 alias+证书+hosts+daemon）、状态徽标（daemon 运行中 / 证书已信任 / DoH 正常 / 域名 N 个）
- 域名列表管理：添加（带预检结果反馈）/ 删除，linux.do 族预置
- 「彻底卸载」按钮（停 daemon + 清 hosts + 卸证书）、诊断区显示最近错误
- `tauri.ts`/`types/accel.ts`/`accel-page.tsx` + i18n 双语 key 同步

### 验证
- 四件套：`cargo test`（DoH 解析/证书工厂/hosts 区块/白名单等纯函数单测）+ `cargo clippy --all-targets` 零警告 + `npm run build` + i18n 499+ 双语一致
- **实测闭环（macOS 本机）**：开启加速 → `curl -v https://linux.do`（应经 127.211.73.84 握手成功、证书为圣手码头 ECH leaf）→ 浏览器实际访问 → 关闭加速 → hosts/证书/daemon 全部还原
- Windows：CI 构建 + 交由用户实测（提权 UAC + PowerShell 证书路径已由参考实现验证）
- 与 Clash TUN 共存验证：127/8 不进 TUN 路由，实测确认

## 风险与边界（如实）
- GFW 对 ECH 外层特征（cloudflare-ech.com）的干扰现状未知——M0 实测定基调
- 公共 DoH 可能剥 ECH key——多端点自动探测 + 私人 DoH 兜底
- daemon 是 root/管理员进程（绑 443 的平台约束），提权 spawn/kill、无键盘交互、Host 白名单防开放代理、只监听 loopback
- Firefox 用户第一期依赖系统证书库（覆盖 Chrome/Edge/Safari），Firefox NSS 导入列入后续
- 合规措辞对标参考实现：站点专属本地接管与调试工具，非全局代理、无中转节点；README 路线图记为 M5