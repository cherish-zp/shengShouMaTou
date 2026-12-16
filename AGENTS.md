# 圣手码头（Pier）开发规范

> 本文件记录开发/发布过程中的强制性规则与踩坑教训。改动构建、打包、发布流程前必读。

## 1. 构建产物与 Spotlight（教训：系统出现两个应用图标）

- **`tauri build` 每次都会在 `src-tauri/target/*/release/bundle/macos/` 重新生成 `.app`**，
  macOS Spotlight 会索引它 → 系统搜索出现重复应用。
- **强制规则**：
  1. `src-tauri/target/.metadata_never_index` 空文件必须存在（目录级禁止索引）；
  2. 系统唯一安装副本只认 **`/Applications/圣手码头.app`**；
  3. 发现重复：删除 target 内的 `.app`，勿动 /Applications。

## 2. tauri build 的前端嵌入缓存坑（教训：安装包跑的是旧界面）

- `generate_context!` 宏在编译期嵌入 `dist/`，但 **cargo 增量编译不感知 dist 内容变化**
  （touch 源文件也不可靠），导致新前端代码构建出的二进制仍嵌旧页面。
- **强制规则**：给用户安装的打包必须按此顺序，且每步验证：
  1. `rm -rf dist && npm run build`
  2. `grep -c "<本次新功能的特征字符串>" dist/assets/*.js` → 必须 ≥1
  3. `cargo clean -p pier --manifest-path src-tauri/Cargo.toml`（最可靠）
  4. `npm run tauri build -- --target aarch64-apple-darwin`
  5. `strings <二进制> | grep -c "<特征串>"` → ≥1 才允许安装
     （若 grep 不到：前端内容可能被 tauri 压缩嵌入，改用二进制体积差异或实际运行验证）

## 3. 秘密存储（v0.2.0 起：本地 SQLite，禁用钥匙串）

- 所有 Token/密码统一存 `secrets.db`（app 数据目录，`secrets_store` 模块）。
- **禁止再引入 macOS 钥匙串**：未签名应用每次重建都被钥匙串 ACL 当作新应用，
  读一次弹一次密码框（v0.2.0 前的真实事故）。
- 钥匙串历史条目已迁移；如见残留弹窗，先查是否有旧实例进程在跑
  （进程名可能是 `pier`，`pkill -f ShengShouMaTou` 杀不到它）。

## 4. Named Tunnel（固定域名）

- cloudflared 统一 `--protocol http2`：QUIC（UDP 443）在多数国内网络被拦，
  auto 模式不会降级（实测卡死）。所有 cloudflared 调用点都不得改回默认。
- Cloudflare API `PUT .../configurations` 的 body 必须嵌 `{"config": {...}}`，
  裸 ingress 数组报 1030。
- 固定域名可修改：编辑面板改子域名 → `cf_update_hostname`（更新 ingress
  hostname + CNAME 换绑 + 旧记录清理），隧道对象与运行 token 不变。

## 5. 发版流程

见 `docs/RELEASE.md`。要点：版本号三处同步（tauri.conf.json / Cargo.toml /
package.json）→ annotated tag（message 即发版说明）→ push 触发四平台 CI →
GitHub Release 自动发布 → sync-gitee 同步附件（需 GITEE_TOKEN，未配置时本地跑
`scripts/sync-gitee-release.sh`）。

- CI 的 sync-gitee job 在跨境网络下**经常挂死**（>50 分钟不结束），不要干等：
  核对 6 个主 job 全绿后，本机跑 sync 脚本补传 → 按名字去重（挂死的 CI job 可能
  并发上传造成重复附件，用 `DELETE /releases/{id}/attach_files/{file_id}` 删多出的）。
  另外 CI 会把 latest.json 传成怪名「圣手码头latest.json」，补传后删掉它，
  只保留标准名 `latest.json`。
- GitHub 直连大文件（83MB AppImage）在国内可能只有几 KB/s：先用 gh-proxy.com
  等镜像把缺失文件预下载到 `dist-gitee-sync/`（Gitee 命名：`圣手码头…` 前缀），
  脚本会按「本地大小 == GitHub asset size」复用缓存，不再重新下载。
- **Windows 更新只产 NSIS**：`bundle.targets` 不得包含 `msi`（MSI 是 perMachine
  安装，更新走 msiexec 会弹 UAC/向导）；latest.json 不得生成
  `windows-x86_64-msi` 键。updater 按**下载文件内容**判定 NSIS/MSI，因此老 MSI
  用户会 fallback 到 setup.exe 并走静默安装（`/P /UPDATE /R`，无需点击、自动重启）。

## 6. 其他硬规则

- 验证脚本化：`cargo test` + `cargo clippy --all-targets`（零警告）+
  `npm run build` + i18n key 双语一致性比对，四项全绿才允许提交发布。
- 提交遵循 Conventional Commits、中文描述。
- 双实例排查：确认系统里只有一个应用进程时，
  `ps aux | grep -iE "[p]ier|[S]hengShou"`（注意 dev 二进制名叫 `pier`）。

## 7. 本次 v0.2.0 复盘：四条禁止再犯的低级错误

1. **禁止用 `strings | grep` 验证 tauri 二进制的前端内容**——tauri 默认压缩嵌入
   assets，任何前端字符串都搜不到（曾据此连续两次误判包的新旧）。
   唯一可靠验证：① 构建前后 `md5 -q <二进制>` 对比；② dist 特征 grep +
   cargo clean 后重建；③ 实际运行验证。
2. **打包必须 `cargo clean -p pier`**——cargo 增量编译不感知 dist 变化，
   `generate_context!` 宏会嵌旧前端（touch 源文件也不可靠）。
3. **脚本批量改代码后必须回读文件验证**——python replace 不匹配会静默跳过，
   曾导致"计算端哨兵"被覆盖丢失，渲染端等一个永远不会出现的标记
   （用户反复看到旧文案的真凶之一）。多脚本顺序修改同一文件时尤其致命。
4. **验证前先杀干净进程**——macOS 关窗口≠退出应用；dev 二进制名叫 `pier`
   （`pkill -f ShengShouMaTou` 匹配不到它）。用户"看到旧界面"最常见的
   真相是内存里的旧实例从未退出。验证用：`pgrep -fl "pier|ShengShouMaTou"`。
