# 更新日志

本项目所有显著变更将记录于此文件。

格式基于 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)，
版本号遵循 [语义化版本 2.0.0](https://semver.org/lang/zh-CN/)。

## [0.9.0] - 2026-12-16

### Added
- **开发者网络加速**（新「加速」页）：GitHub hosts 优选（GitHub520 多渠道拉取、
  标记区块写入、一键还原）；镜像源管理（内置 + 自定义 + 并发测速）；加速下载器
  （镜像优先直连兜底多源回退，进度事件 + 取消）；git clone 全局镜像改写
  （默认关、可还原）；arXiv 学习导航（NSTL 文献传递、Unpaywall、DOAJ 等合法渠道）。
- **ECH 站点加速**（M5）：SNI 阻断站点（如 linux.do）免代理直连——RFC 8484 wire
  DoH 取 ECHConfig（多端点 failover + TTL 缓存）、本地 TLS 终结 + hyper 反代、
  rustls 原生 ECH 强制出站、三平台一次提权完成 alias/hosts/证书信任/daemon；
  加速页新增 ECH 卡片（状态徽标/域名管理/彻底卸载/日志指引）。
- 更新失败时提供「手动下载」入口（打开 Gitee 发布页），覆盖安装器被安全软件
  拦截等极端情况。

### Changed
- **Windows 自动更新改为全自动**：Windows 更新包只提供 NSIS 安装器（移除 MSI
  产物与 `windows-x86_64-msi` 清单键），安装器以 `passive` 模式
  （`/P /UPDATE /R`）运行——只显示进度窗、无需任何点击，装完自动重启。
  此前从 MSI 安装的用户更新时会弹 UAC 并可能失败，只能手动运行安装包。
- `plugins.updater.windows.installMode` 显式配置为 `passive`（与插件默认一致，
  防止未来默认值变化）。
- 新建隧道表单「名称/主机/端口」合并为一行三列，精简表单高度。

### Fixed
- 老 MSI 安装用户：清单不再提供 msi 键后，updater 回退到 `windows-x86_64`
  （setup.exe），按下载文件内容识别为 NSIS 并走静默安装；首次更新会迁移到
  用户级安装目录（旧 MSI 版本可手动卸载一次）。

## [0.7.0] - 2026-10-11

### Added
- **引擎下载多源自动回退**：直连 GitHub → gh-proxy.com → ghfast.top → ghproxy.net
  （按 2026-10 实测可用性排序），每源以下载 + 魔数校验 + `--version` 探测全过为
  成功标准，失败自动切换下一源；每源整体超时防止挂起卡死回退链——无国际网络的
  用户也能自动装上引擎。
- **手动导入引擎**：设置页每个引擎行新增「手动导入」——用浏览器下载二进制后
  选择文件导入（平台魔数校验、拒绝 HTML 错误页落盘、`--version` 探测、
  原子换装 .bak 回滚保护），作为离线环境的最终兜底。
- bore/frp 的 GitHub API 不可达时，自动退回已人工验证的固定版本继续下载。

### Fixed
- **安装假成功**：引擎下载失败原先被吞掉并提示「安装成功」，现如实报错
  （错误信息含已尝试的下载源明细与手动导入建议）。

## [0.6.0] - 2026-10-11

### Added
- **运行日志全面升级**：打开日志面板即回放启动以来的历史（此前只显示打开后的实时行）；
  转发器新增连接级日志——TCP 每连接记录来源与结束时的真实收发字节、UDP 每会话记录
  开/关，请求从此可见（此前发请求日志恒为空）。
- **日志清理**：日志面板一键清空该隧道内存缓冲（确认弹窗，不影响运行）；
  设置页可清空全部日志。
- **存储占用卡片**（设置页）：日志缓冲（行数·大小）/ 缓存（引擎二进制与隧道配置，
  可自动恢复）/ 应用数据 / 合计一目了然；支持清理缓存（隧道运行中会拒绝并提示，
  二进制下次启动自动重下）。
- **少女粉主题**：第三套主题（淡粉白背景 + 玫粉主色，关键对比度 ≥4.5:1），
  外观可选 浅色/深色/少女粉/跟随系统，深浅色模式视觉零变化。

### Changed
- **性能与体积**：前端主 chunk 726KB → 273KB（-62%，路由分包 + 二维码按需加载）；
  10 个同步命令（装引擎/Cloudflare API 等）异步化，操作期间 UI 不再冻结；
  托盘改配置事件驱动（删除每秒 JSON 轮询）；HTTP 连接复用；删除冗余依赖与死代码。
- 隧道卡片 memo 化：任一隧道状态变化不再重渲染整个列表。

### Fixed
- 设置页「关于与更新」版本号由硬编码 0.3.0 改为动态读取应用实际版本。
- 日志面板清理按钮与关闭按钮重叠。

## [0.5.0] - 2026-10-10

### Added
- **隧道自动连接（可配置）**：新建/编辑隧道对话框新增「应用启动时自动连接」开关
  （新建默认关；Cloudflare 固定域名绑定流程同样可配）——标记后应用每次启动
  （含开机自启）都会自动拉起该隧道，隧道卡片显示「自启」徽标。
  注：后端 `auto_start` 恢复逻辑已存在，本版本补齐全部配置入口。
- **关窗常驻**：关闭主窗口改为最小化到系统托盘，隧道保持运行；
  完全退出请使用托盘菜单中的「退出」（帮助页 FAQ 同步说明）。

### Changed
- **开机自启静默化**：开机自启动的实例带 `--hidden` 静默启动——窗口隐藏、
  仅托盘常驻，隧道照常自动连接；手动打开应用体验不变。
- 仅切换隧道「自动连接」开关、其余配置未变时，不再停止运行中的隧道
  （原先编辑保存即停止，需要手动重启）。

### Fixed
- 设置页「关于与更新」的版本号由硬编码 0.3.0 改为动态读取应用实际版本。

## [0.4.0] - 2026-10-08

### Added
- **TCP/UDP 端口转发（目标主机解耦）**：隧道新增「目标主机」（默认 `127.0.0.1`，
  可填内网 IP）——把暴露出去的公网端口转发到内网其他机器的指定端口
  （场景：家里电脑 → 公网隧道 → 本地电脑 → 公司内网 a服务器:3306 的 MySQL）。
  TCP/HTTP 隧道的转发器早已按 `local_host` 拨号，本次补齐 UI 语义
  （「本地地址」→「目标主机」+ 提示文案）并完成端到端验证
  （公网固定域名 → 转发器 → 内网 IP，实测返回目标标记）。
- **UDP 端口转发**：新增 `udp` 隧道类型（仅自建 frp 通道；bore 是 TCP-only、
  Cloudflare 无明文 UDP ingress）——`UdpForwarder`（按客户端地址分会话、
  60s 空闲回收、流量统计）+ `TunnelForwarder` 传输无关句柄 +
  frpc.toml `type = "udp"` + 引擎/命令双层校验。
- **frps 转发端口段**：服务器配置新增可选「转发端口段」（默认空 = 不限制）——
  部署时 frps.toml 写 `allowPorts` 限制 + 防火墙放行端口段（TCP+UDP），
  云安全组提示同步包含端口段。

### Changed
- 创建 TCP/UDP 隧道时强警示「该端口将对公网开放且没有应用层密码；
  IP 白名单只作用于本机转发器，无法限制公网来源」。
- 新建隧道类型选择器增加 UDP 卡片（无已部署服务器时提示先部署）。

### Fixed
- CI：Gitee 已存在附件检查补 `per_page=100`（默认只回 20 条导致重复上传）。

## [0.3.0] - 2026-10-07

### Added
- **应用内自动更新**（tauri-plugin-updater + dbx 式编排）：
  - 双源检查端点：Gitee 常驻 latest release（国内快）优先，GitHub 漂移直链兜底
  - 启动静默检查 + 每 60 分钟定时 + 设置页「检查更新」手动触发
  - 发现新版本 → 底部横幅（版本/说明/立即更新/忽略此版本）→ 下载进度条 → 「重启并更新」
  - 三平台原地更新：macOS 替换 .app / Windows NSIS 静默 / Linux 替换 AppImage
  - minisign 签名验证（公钥内嵌，防更新包篡改）
- CI：更新包签名 + Gitee 常驻 latest release 维护（latest.json 的 URL 自动重写为
  Gitee 国内直链）+ 独立 sync-gitee 手动重跑工作流
- `docs/AUTO-UPDATE.md`：通用自动更新方案文档（任何 Tauri 2 项目可复用）

### Changed
- 应用图标更新至新品牌视觉
- 隧道启停开关选中态改为绿色（运行态视觉）
- 菜单宽度与文案修正（清理项去重/中文化）

### Fixed
- Named tunnel 强制 http2（QUIC 阻断网络下永久卡「等待分配公网地址」）
- 秘密存储迁移至本地 SQLite（未签名应用每次重建触发钥匙串授权弹窗的问题彻底解决）
- 钥匙串 → SQLite 迁移改为直读钥匙串；更新路由请求补 config 包裹（CF 1030）
- 侧边栏导航高亮互斥、双实例/双托盘图标

## [0.2.0] - 2026-10-07

### Added
- **Cloudflare 固定域名（Named Tunnel）**：粘贴 API Token 三步绑定，子域名永久固定；
  支持编辑时修改域名/子域（自动换绑路由与 DNS）、一键清理云端资源（隧道 + DNS）、
  API Token 小眼睛查看；每条隧道独立 Token
- 帮助中心（侧栏 ？）：固定域名图文指南、Token 权限清单、常见问题

### Changed
- 秘密存储由 macOS 钥匙串迁移至本地 SQLite（`secrets.db`）——未签名应用每次
  重建都会触发钥匙串授权弹窗，已彻底告别；启动时自动迁移旧数据
- 隧道启停开关选中态改为绿色（运行态视觉）

### Fixed
- Named tunnel 强制 `--protocol http2`（QUIC 被拦网络下永久卡"等待分配公网地址"）
- 更新远端 ingress 的 PUT body 补 `config` 包裹（Cloudflare 1030 错误）
- 钥匙串 → SQLite 迁移改为直读钥匙串（此前搬了 0 条，启动读不到 Token）
- 侧边栏导航高亮互斥（Tooltip asChild 吞掉函数 className 的经典坑）
- 双实例/双托盘图标（single-instance 插件注册）

## [0.1.1] - 2026-10-07

### Changed
- 应用更名「圣手码头」：.app/Dock/托盘/窗口标题改为中文显示名，包内可执行文件改为 `ShengShouMaTou`（规避中文可执行名工具链风险，与圣手捕影命名分层一致）
- Bundle identifier 变更为 `com.cherish.shengshoumatou`，启动时自动迁移旧 `com.masterfulhands.pier` 数据目录（隧道/服务器配置与引擎二进制；钥匙串凭据不受影响）
- 品牌集中管理：Rust `brand.rs` 与前端 `brand.ts` 单一事实来源，中英文界面显示名分离（zh: 圣手码头 / en: Pier）
- 仓库迁移至 `cherish-zp/sheng-shou-ma-tou`（GitHub）与 `princess-zp/sheng-shou-ma-tou`（Gitee）
- macOS 构建链路保留中文 productName（.app/dmg 中文名正确），CI 发布后自动
  PATCH 修复上传环节剥字的附件名；Windows/Linux 构建经 `--config` 覆盖为
  ASCII productName（rpm 规范化/NSIS 对非 ASCII 文件名不可靠）

### Fixed
- 注册 single-instance 插件：杜绝双开（双托盘图标），第二实例启动即退出并置前已有窗口
- `AtomicU32::fetch_update` → `try_update`（消除 Rust 1.95 deprecated 警告）

## [0.1.0] - 2026-10-06

首个公开版本：一座从内网架到公网的桥。

### 新增

**免服务器隧道引擎（M1）**

- **Cloudflare quick tunnel**：本地 HTTP/Web 服务一键映射到临时公网网址（`*.trycloudflare.com`），适合演示与 webhook 调试
- **bore**：任意 TCP 服务（SSH、远程桌面、数据库……）映射到 `bore.pub:端口`
- 零账号、零命令行，开箱即用

**隧道管理（M1）**

- 多隧道并行管理，状态一目了然
- 公网地址一键复制、二维码扫码分享
- 实时日志流与错误摘要
- 断线自动重连：指数退避重试，状态实时同步到界面与系统托盘

**VPS 自建能力（M2）**

- SSH 一键部署 frp 服务端：填入服务器信息即可在自有 VPS 上架桥
- frpc 配置导入：粘贴现有 frpc 配置即可接管既有隧道
- 自定义域名 + 泛解析支持
- 一键诊断：网络、引擎、服务器连通性集中体检

**访问控制与统计（M3）**

- 访问鉴权：隧道密码保护与 IP 白名单
- 流量统计图表：上下行流量可视化

**桌面体验**

- Tauri 2 构建：安装包小、内存占用低
- 暗色 / 亮色双主题，跟随系统
- 中英双语界面（i18n）
- 系统托盘：状态菜单 + 模板图标（自动适配深浅色菜单栏）
- 开机自启

**发布工程（M3）**

- 品牌应用图标全套：macOS `.icns`、Windows `.ico`（16–256 多尺寸）、Microsoft Store 占位图、菜单栏模板图标
- GitHub Actions 三平台 CI（`.github/workflows/build.yml`）：tag 触发自动构建 macOS（Apple Silicon / Intel）、Windows、Linux 产物并创建 Release 草稿；手动触发上传构建产物
- 签名 / 公证流程文档（[docs/RELEASE.md](docs/RELEASE.md)），待配置 Apple Developer 账号与 Windows 证书后启用

[0.1.0]: https://github.com/OWNER/REPO/releases/tag/v0.1.0
