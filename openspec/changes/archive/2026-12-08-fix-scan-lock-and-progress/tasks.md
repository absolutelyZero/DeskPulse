# Tasks

## 1. 后端扫描会话与进度

- [x] 1.1 在 `src-tauri/src/main.rs` 的 `Session` 中增加 `progress: Option<ScanProgress>`、`token: u64` 与 `started_at`，并定义带 `serde::Serialize` 的 `ScanProgress` 结构；验证方式：`cargo check --manifest-path src-tauri/Cargo.toml` 通过。
- [x] 1.2 在 `src-tauri/src/scan/mod.rs` 的 `walk` 与 `count_entry` 路径上累加目录数、文件数、累计字节与当前路径，并按 `PROGRESS_INTERVAL`（初值 200ms）的时间节流调用回调；验证方式：以 `/usr/lib` 这类小目录运行一次扫描，回调至少触发一次且最终计数与实际条目数一致。
- [x] 1.3 在 `scan_folder` 中把回调接到 `AppHandle::emit("scan-progress", payload)`，并在 `spawn_blocking` 闭包外构造 `ScanGuard`，由 `Drop` 复位 `session.active`、清空 `progress` 并发送一次 `scan-finished`；验证方式：分别触发成功、取消、错误三条路径，各自只收到一次 `scan-finished`，且随后可立即发起新扫描。
- [x] 1.4 新增 `scan_progress` 命令返回当前快照（无扫描时返回空闲状态）；验证方式：扫描中调用返回实时计数，扫描结束后调用返回空闲。
- [x] 1.5 把 `scan_folder` 的「已有扫描正在运行」错误改为可识别错误码 `scan-in-progress`；验证方式：扫描中重复调用该命令，返回的错误信息包含 `scan-in-progress`。

## 2. 前端事件通道

- [x] 2.1 在 `ui/shared/tauri.ts` 增加 `listen<T>(event, handler)` 与 `UnlistenFn` 类型封装，并在 `src-tauri/capabilities/default.json` 增加 `core:event:allow-listen`；验证方式：`npm run typecheck` 通过，且应用运行时能收到 `scan-progress` 事件（在控制台打印一次即可确认）。
- [x] 2.2 在 `ui/workspace/storage.ts` 增加 `ScanProgress` 与 `ScanFinished` 类型，字段与后端载荷一致；验证方式：`npm run typecheck` 通过。

## 3. 工作区导航与扫描状态机

- [x] 3.1 在 `ui/workspace/WorkspaceApp.vue` 中把 `operation` 收敛为仅表示本地清理操作，新增独立 `scan` 状态（`running`、计数、当前路径、已用时、`outcome`），并按 `token` 去重终态；验证方式：`npm run typecheck` 通过，且扫描期间切换页面后计数继续更新。
- [x] 3.2 移除 `switchPage` 中的 `if (busy.value) return`，并让磁盘分析、应用清理两个导航按钮不再绑定 `:disabled`；验证方式：扫描进行中四个导航按钮均可点击并完成切换。
- [x] 3.3 在页面挂载与切回磁盘页时先调用 `scan_progress` 取快照再订阅事件，确保前端重载后能恢复进度；验证方式：扫描中重载主窗口，界面恢复显示当前进度而不是空闲态。
- [x] 3.4 在导航区为后台扫描增加运行中指示，扫描进入终态后移除；验证方式：停留在状态页时能看到该指示，扫描结束后指示消失。
- [x] 3.5 让磁盘页在扫描运行时展示进度（已扫描目录数、文件数、累计字节、当前路径、已用时）替代静态的「正在扫描…」；验证方式：真实 `$HOME` 扫描中这些数值持续变化。

## 4. 文档

- [x] 4.1 在 `docs/index.md` 磁盘分析小节补充「扫描在后台进行、可随时切换页面查看进度」的说明；验证方式：`npm run ui:build` 通过且站点构建后该小节渲染正常。

## 5. 集成验证

- [x] 5.1 在本机真实 `$HOME` 上完整跑一次扫描，确认扫描期间可自由切换四个页面、进度持续更新、终态后按钮与入口全部恢复；验证方式：手动执行并记录观察结果。
- [x] 5.2 执行 `npm run typecheck`、`npm run ui:build`、`cargo fmt --manifest-path src-tauri/Cargo.toml -- --check` 与 `cargo check --manifest-path src-tauri/Cargo.toml`，全部通过。

## 6. 启动扫描与切页语义

- [x] 6.1 在 `ui/workspace/WorkspaceApp.vue` 的 `onMounted` 中，`subscribeScan()` 完成后依据 `scan_progress` 快照决定是否发起启动扫描（快照为空才扫个人目录）；验证方式：冷启动后磁盘页自动进入扫描中并持续更新计数。
- [x] 6.2 从 `switchPage` 移除 `resetDiskHistory()` 与 `void scan(null, mode === 'caches')` 自动扫描分支，改为仅在有扫描运行时调用 `reconcileScan()`；验证方式：在四个页面之间来回切换，不产生任何新扫描（后端 token 不变）。
- [x] 6.3 移除 `pendingCache` 状态及其在 `applyFinished`、`scan` 中的联动；验证方式：扫描中切到应用清理页，扫描结束后不会自动开始缓存扫描。
- [x] 6.4 调整 `emptyText`：应用清理页在无数据时给出「点重新扫描开始」的空状态提示；验证方式：首次进入应用清理页显示该提示且不发起扫描。
- [x] 6.5 在 `docs/index.md` 磁盘分析小节说明「启动后自动扫描个人目录、切换页面不会重新扫描」；验证方式：站点构建后该小节渲染正常。

## 7. 导航运行指示改为呼吸点

- [x] 7.1 删除导航区独立的 `#scan-indicator` 按钮，改为在「磁盘分析」/「应用清理」导航项内按 `scanning` 与 `scanWasCache` 显示呼吸圆点；验证方式：`npm run typecheck`、`npm run ui:build` 通过。
- [x] 7.2 圆点用绝对定位绘制，不改变导航布局；验证方式：扫描开始与结束各截一张窗口图，导航项文字位置像素级一致。
- [x] 7.3 同步 `docs/index.md` 磁盘分析小节，把「导航区的「扫描中」指示」改为「对应导航项文字前的呼吸圆点」；验证方式：站点构建后该小节渲染正常。
