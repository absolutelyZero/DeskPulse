# 桌面脉搏 · DeskPulse

桌面脉搏（DeskPulse）是一款 macOS 和 Windows 桌面应用。界面使用 Vue 3 和 TypeScript，Tauri 2 负责连接前端与 Rust 后端，Objective-C 桥接代码负责调用 macOS 原生 API。

系统设计、进程与窗口边界、平台契约和迁移计划见 [架构设计](docs/ARCHITECTURE.md)。新增设备互传的方案见 [互传架构](docs/DEVICE-HUB-ARCHITECTURE.md)。

## 常用命令

在项目根目录运行以下命令。

| 命令 | 用途 |
| --- | --- |
| `npm ci` | 按锁文件安装依赖 |
| `npm run dev` | 在 `127.0.0.1:1420` 启动 Vite 并打开开发版应用 |
| `npm run typecheck` | 检查 TypeScript 和 Vue 模板类型 |
| `npm run ui:build` | 将五个前端入口构建到 `ui-dist/` |
| `npm run build` | 构建前端、编译 Rust 并为当前平台打包 |
| `cargo fmt --manifest-path src-tauri/Cargo.toml -- --check` | 检查 Rust 代码格式 |

构建产物位于 `src-tauri/target/`。指定 `--target` 后，产物位于对应目标目录的 `release/bundle/` 下。源码位于 `ui/`、`src-tauri/src/` 和 `src-tauri/native/`，`ui-dist/`、`node_modules/`、`dist/` 和 `src-tauri/target/` 均为生成目录。

## 跨平台打包

| 平台 | Rust 目标 | 打包产物 |
| --- | --- | --- |
| macOS Intel | `x86_64-apple-darwin` | `.app` |
| macOS Apple Silicon | `aarch64-apple-darwin` | `.app` |
| macOS 双架构 | `universal-apple-darwin` | 双架构 `.app` |
| Windows x64 | `x86_64-pc-windows-msvc` | NSIS 安装程序 `.exe` |
| Windows ARM64 | `aarch64-pc-windows-msvc` | NSIS 安装程序 `.exe` |

先用 `rustup target add <目标>` 安装 Rust 目标，再运行 `npm run build -- --target <目标>`。macOS 双架构包需要同时安装两个 Darwin 目标，并使用支持 arm64 的 Xcode SDK。Windows 打包需要相应架构的 MSVC C++ 工具和 Windows SDK，运行需要 WebView2。Windows 构建覆盖使用 `src-tauri/tauri.windows.conf.json`。

Windows 构建提供磁盘分析、系统状态、天气以及主屏区域、当前窗口和主屏截图，支持标注、复制、保存和贴图。OCR、全局截图快捷键、应用缓存清理及 macOS 专用硬件指标仅在 macOS 提供。新增原生依赖时按目标平台隔离编译和命令注册。

`.github/workflows/desktop-build.yml` 可手动运行，也可由 `v*` 标签触发。它使用现有 Tauri 构建入口和 sidecar 钩子生成 macOS 通用 DMG、Windows x64 与 ARM64 NSIS 安装程序，并验证主程序及 sidecar 的架构。工作流从 `src-tauri/target/<目标>/release/bundle/` 上传安装包到 Actions Artifacts。

## 源码入口

| 功能 | 对应文件或目录 |
| --- | --- |
| 主窗口、磁盘分析和缓存清理 | `ui/workspace/WorkspaceApp.vue`、`ui/workspace/storage.ts`、`src-tauri/src/scan/` |
| 主窗口状态面板和共享状态卡片 | `ui/workspace/DashboardPage.vue`、`ui/shared/StatusCards.vue`、`ui/shared/useStatus.ts`、`src-tauri/src/status/mod.rs` |
| 应用图标、原生托盘和页面标识 | `src-tauri/icons/`、`ui/shared/brand.ts`、`ui/shared/assets/` |
| 互传 Tab、版本化状态和后台进程 | `ui/workspace/transfer/`、`ui/shared/device-hub/`、`src-tauri/src/device_hub/`、`crates/device-hub-*/` |
| 主题偏好和配色 | `ui/shared/theme.ts`、`ui/shared/style.css`、`ui/workspace/WorkspaceApp.vue`、`set_app_theme` |
| 菜单栏弹窗和天气 | `ui/monitor/MonitorApp.vue`、`ui/monitor/WeatherPanel.vue`、`src-tauri/src/status/weather.rs` |
| 截图工作台、选区覆盖层和贴图窗口 | `ui/screenshots/*App.vue`、`ui/screenshots/*-controller.ts`、`src-tauri/src/capture/mod.rs` |
| macOS 截图、快捷键、OCR 和硬件指标采集 | `src-tauri/native/capture.m`、`src-tauri/native/telemetry.m`、`src-tauri/build.rs` |
| 窗口路由、权限和命令注册 | `vite.config.ts`、`src-tauri/tauri.conf.json`、`src-tauri/capabilities/`、`src-tauri/src/main.rs` |

每个原生窗口都有独立的 HTML 入口和 Vue 应用。调整窗口入口时，同步检查 `tauri.conf.json` 中的 URL、截图模块中动态贴图窗口的 URL，以及 Vite 的入口配置。通过 `ui/shared/tauri.ts` 调用带类型的 Tauri IPC。常规界面状态和渲染由 Vue 管理。Vue 组件负责初始化和释放截图控制器，控制器负责 Canvas 绘制、指针和键盘交互。

## 互传开发

互传位于主窗口「状态」右侧。当前主窗口可通过受限 IPC 查询、启动和停止独立 Daemon。macOS 使用用户私有 Unix Socket，Windows 使用限当前用户的 Named Pipe。切换 Tab 或关闭桌面窗口时，已运行的服务继续可重连。局域网互传通过显式确认的 HTTP 开启。手机扫码后，需在电脑上同意，才能上传文件或下载电脑分享的文件。接收默认写入下载目录下的 DeskPulse 文件夹，也可以在开启前选择其他目录。域模型、本机 IPC 和双向文件流可以脱离 Tauri 测试。

```sh
cargo test --locked -p device-hub-domain -p device-hub-protocol -p device-hub-core -p device-hub-api -p device-hub-daemon
cargo run --locked -p device-hub-daemon -- --check
```

手机上传记录保存在 Daemon 运行目录的 `uploads.sqlite3` 中，分片写入接收目录下的 `.deskpulse-incoming`。后台先把分片写盘，再在同一个数据库事务中保存分片哈希和已确认偏移。最终交付前校验已记录的分片，通过无覆盖提交处理重名文件。Daemon 重启后，手机需要重新配对，提供续传码并重选原文件。续传要求接收目录与原任务一致。电脑分享给手机的文件授权限于当前会话。正式分发的 HTTPS 信任方案待实现。

电脑发给手机的下载由 `sharing/download.rs` 处理。每次打开时校验源文件的身份、大小和修改时间，响应使用单段 Range 及 ETag/If-Range。乱序和重复下载范围会合并，进度取从文件开头开始的连续区间。完成表示后台已发送全部字节，手机本地的保存结果由浏览器管理。

Tauri 开发与打包钩子通过 `scripts/prepare-device-hub.mjs` 自动准备同架构的 sidecar。根 `Cargo.lock` 供整个 Cargo Workspace 共用。`.cargo/config.toml` 将构建产物保留在 `src-tauri/target/`。

## 主题

主窗口右上角的主题面板独立设置配色与外观。配色有雾银紫、玄岩铜、靛夜蓝、深松绿，默认雾银紫，保存在 `disklens.palette`。外观可跟随系统或固定浅色、深色，沿用 `disklens.theme`。`ui/shared/theme.ts` 负责读取、应用和同步各窗口的设置，`set_app_theme` 负责原生窗口外观。浅色和深色各有 macOS 与 Windows 版标识，应用内双窗标识随配色与外观更新。macOS Dock 运行图标以及 Windows 窗口和托盘图标跟随浅色、深色外观，安装图标使用固定银紫色。配色与磁盘面积图的变量在 `ui/shared/palettes.css` 定义，共用界面变量在 `ui/shared/style.css` 定义。应用标识 `local.disklens.tauri` 继续用于现有设置。

网页与应用内双窗标识共用 `docs/_includes/deskpulse-mark.svg`。修改图形后，在安装 Pillow 并执行 `npm ci` 的环境中运行 `python3 scripts/generate-brand-icons.py` 更新系统与网站图标。

## 必须保留的行为

- 磁盘分析只读。清理只预览允许列表内的缓存，执行前重新校验选中路径，通过校验后将其移入 macOS 废纸篓。含符号链接的路径和扫描不完整的缓存不可清理。批量清理在 `ui/workspace/CleanupDialog.vue` 预览和勾选，后端通过 `src-tauri/src/scan/cleanup.rs` 逐项处理，并在执行前重新读取运行中的应用。
- 主窗口、菜单栏和全局快捷键截图先冻结屏幕画面，再切换焦点。工作台的即时区域截图先隐藏工作台，方便截取其他内容。图像命令传输二进制 PNG 数据，OCR 使用 macOS Vision。`ui/screenshots/selection.ts` 只保存上次成功输出的选区坐标与画面尺寸。滚动片段重叠无法确定时保留待拼接图像，由用户输入重叠像素重试。
- 主窗口状态面板和菜单栏弹窗共用 Rust 采样器。传感器读数不可用时按缺失值处理。监控视图未激活时，前端停止后台轮询。
- 天气请求向配置的服务商发送所选城市的坐标。保留本地缓存、数据来源标注及使用历史缓存的回退逻辑。

## Intel Mac 本地构建

`scripts/tauri-local.sh` 仅在使用 macOS 10.x SDK 的 Intel Mac 上启用兼容编译器和链接器。本地框架桩文件位于已忽略的 `.local-sdk/`。在这类机器上，通过 npm 脚本运行构建，让 Rust 链接和 Objective-C 编译都使用兼容工具链。应用声明的最低 macOS 版本见 `src-tauri/tauri.conf.json`。

`.cargo/config.toml` 的 `[env] MACOSX_DEPLOYMENT_TARGET = "12.3"` 不要删除。`tauri dev` 不读取 `bundle.macOS.minimumSystemVersion`，缺少该变量时 C／Objective-C 会跟随本机 SDK 的部署目标（例如 SDK 15.x 用 `-mmacosx-version-min=15.2`），使 `src-tauri/native/capture.m` 里的 `CGDisplayCreateImage` 被判为在 macOS 15 已废弃不可用，`npm run dev` 直接编译失败。该值需与 `src-tauri/tauri.conf.json` 的最低版本保持一致。

## 验证改动

- 修改前端后，运行类型检查和 Vite 构建。
- 修改主题后，检查主窗口与状态弹窗同步、重开后保留设置，以及跟随系统时响应系统外观变化。
- 调整窗口入口后，对照构建产物检查所有窗口的 URL，包括动态创建的贴图窗口。
- 测试清理和截图时，使用临时测试数据或模拟 IPC。
- 需要确认端到端行为时，在 macOS 上实际运行对应的原生流程。
