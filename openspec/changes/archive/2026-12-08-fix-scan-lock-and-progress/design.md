# Design

## Context

动机见 `proposal.md`。与本设计相关的现状：

- 扫描入口集中在 `ui/workspace/WorkspaceApp.vue`（`:84` `scan_folder`、`:114` `switchPage` 内部、`:140` `previewRelated`、`:168-170` 清理后重扫、`:194`/`:201` 进入与返回目录）。
- `WorkspaceApp.vue:16-17` 用单个 `operation: 'scan' | 'trash' | null` 表示忙碌，`busy` 同时驱动导航禁用（`:295`、`:296`）与面板控件禁用。
- `WorkspaceApp.vue:110` 的 `switchPage` 对 `dashboard`/`transfer` 直接返回、不检查 `busy`；`:111` 对 `disk`/`caches` 有 `if (busy.value) return`，于是扫描中磁盘页不可进入，而取消按钮 `#cancel` 位于 `<main v-show="diskVisible">`（`:316`、`:345`）内部，离开磁盘页后一起消失。
- 后端 `src-tauri/src/main.rs:20-32` 的 `Session { active, caches, rows, related_rows }` 是唯一扫描会话状态；`:56-58` 用 `active` 做互斥，`:73-77` 在 `spawn_blocking` 闭包内复位。
- `src-tauri/src/scan/mod.rs:46-87` 的 `walk` 用显式栈顺序遍历，`:62`/`:68` 每处理一个条目检查一次 `cancelled`，没有任何进度回调。
- 现有跨窗口通知不用 Tauri 事件，而是 `src-tauri/src/status/mod.rs:369-376` 用 `window.eval("window.dispatchEvent(...)")` 让主窗口切页；`ui/shared/tauri.ts` 只封装了 `invoke`，没有事件订阅。
- `src-tauri/capabilities/default.json` 仅授权 `dialog:allow-open`、`core:resources:allow-close`、`process:allow-restart` 与 updater 三项。

## Goals / Non-Goals

**Goals:**

- 让「扫描任务」成为独立于页面路由的后台实体，页面只观察它。
- 建立后端到前端的单向进度通道，并在前端重载后仍能恢复当前进度。
- 保证任何扫描路径（成功、取消、错误、panic）都走同一处终态处理。

**Non-Goals:**

- 不改变遍历算法、目录边界、单目录超时或并行度（对应提案里被排除的杠杆 ④）。
- 不把取消入口提升为全局常驻控件（杠杆 ②）。
- 不引入前端状态管理库，也不新增 npm/cargo 依赖。
- 不调整 Windows 平台能力矩阵。

## Decisions

### 1. 扫描任务由后端持有，页面只做观察者

扫描的生命周期状态放在已有的 `Session` 里，扩展为包含 `progress: Option<ScanProgress>` 与 `started_at`。前端的 `scanTask` 状态完全由事件与快照命令驱动，不再由 `scan_folder` 的 Promise 是否 settle 决定。

*备选*：继续用 `scan_folder` 的 Promise 作为唯一真相，只把 `switchPage` 的早退删掉。放弃原因：Promise 在 webview 重载、窗口关闭或 IPC 异常时不会 settle，正是当前「永久 busy」的成因；而且 Promise 无法在切回页面时重建。

### 2. 进度通过 Tauri 事件推送，配合快照命令兜底

后端在遍历节流点 `emit("scan-progress", payload)`，终态时 `emit("scan-finished", payload)`；另新增 `scan_progress` 命令返回当前快照，供页面切入、前端重载、事件漏收时立即对齐。

*备选*：定时轮询 `scan_progress`。放弃原因：需要前端自建定时器并在后台持续唤醒，扫描卡在 `open()` 时轮询拿到的仍是旧值，收益与事件方案相同但多一份轮询开销。
*备选*：`tauri::ipc::Channel`。放弃原因：Channel 与单次调用绑定，页面重载即失效，无法支撑「切回页面重建观察」这一核心需求。

事件名采用 `scan-progress` 与 `scan-finished`，载荷字段统一为 `directories`、`files`、`bytes`、`current`、`elapsed_ms`，终态额外带 `outcome: "completed" | "cancelled" | "failed"` 与可选 `message`。字段命名与 `ui/workspace/storage.ts` 现有 `ScanReport` 保持风格一致，避免前端做二次映射。

### 3. 节流用时间戳而非条目计数

`walk` 内部维护 `last_emit: Instant`，仅当距上次上报超过 `PROGRESS_INTERVAL`（初值 200ms）才发送。计数节流在「少量超大文件」和「大量空目录」两种极端下频率差异过大，时间节流对 UI 更可预测。

进度统计累加在已有的 `Usage` 计数路径上（`scan/mod.rs` 的 `count_entry`），不额外遍历，不改变只读语义。

### 4. 终态处理用 RAII guard 保证唯一且必达

在 `scan_folder` 的 `spawn_blocking` 闭包外构造 `ScanGuard`，其 `Drop` 负责：复位 `session.active`、清空 `session.progress`、发送一次终态事件。闭包正常返回、提前 return、以及 panic 展开都会触发 `Drop`，因此「终态必上报」不依赖每条退出路径手写。

*备选*：在闭包末尾手动 emit + 复位。放弃原因：`scan/mod.rs` 现有逻辑里存在多处 `return`（取消、IO 错误），漏一处就重现「界面空闲但后端 active」的旧 bug。

终态事件发送失败（窗口已关闭）只记日志，不影响会话复位。

### 5. 前端把「扫描」从 `operation` 中拆出

`operation` 收敛为纯本地操作（目前只剩 `trash`），新增独立的 `scan: { running, directories, files, bytes, current, elapsedMs, outcome } | null`。`busy` 拆成两个语义：

- `diskBusy`：磁盘页内控件（选择文件夹、重新扫描、行内操作）的禁用依据，保留。
- 导航按钮不再引用任何 busy 状态，只保留 `aria-pressed`。

`switchPage` 移除 `if (busy.value) return`；切换到 `disk`/`caches` 时若已有扫描在跑，改为读取快照并继续订阅，而不是发起新扫描。

*备选*：保留 `busy` 但只在导航上忽略它。放弃原因：同一个 `busy` 同时表达「扫描中」和「清理中」，忽略后仍会在清理时误放行重复扫描，语义混淆会在后续迭代继续制造同类缺陷。

### 6. 运行中重复请求扫描返回可识别错误码

`scan_folder` 在 `session.active` 为真时不再返回面向用户的文案错误，而是返回错误码 `scan-in-progress`。前端把该错误码解释为「进入观察态」而非失败提示，从而满足「不静默丢弃用户意图」。

*备选*：让 `scan_folder` 在运行中直接返回当前快照作为成功结果。放弃原因：调用方无法区分「刚扫完」与「还在扫」，会把半成品结果当终态渲染。

### 7. 事件订阅封装进 `ui/shared/tauri.ts`

新增 `listen<T>(event, handler): Promise<UnlistenFn>`，基于 `window.__TAURI__.event.listen`，与现有 `invoke` 封装并列，供工作区与后续窗口复用。`src-tauri/capabilities/default.json` 需要增加 `core:event:allow-listen`。

*备选*：继续用 `window.eval` + `dispatchEvent`。放弃原因：无法传结构化载荷，且 `eval` 字符串拼接在路径含引号时会出问题。

### 8. 启动即扫描，页面切换不触发扫描

`onMounted` 在 `subscribeScan()` 之后依据 `scan_progress` 快照决定是否发起启动扫描：快照为空才对个人目录调用一次 `scan(null, false)`，快照非空则只接管观察。`switchPage` 只改变展示位置，有扫描在跑时调用 `reconcileScan()`，不再调用 `scan`；原 `pendingCache` 机制整体删除。

*备选*：保留切页自动扫描。放弃原因：每次进出磁盘页都会清空浏览历史并重扫一次分钟级任务，用户来回切页既丢上下文又反复占用磁盘 IO。
*备选*：应用清理页首次进入仍自动扫缓存。放弃原因：缓存扫描同为分钟级，且进入该页未必想清理，空状态提示加显式入口更可预期。

### 9. 运行指示附着在导航项上，用呼吸圆点表达

指示不再是独立按钮，而是「磁盘分析」/「应用清理」导航项文字前的圆点，归属由 `scanWasCache` 决定：磁盘扫描点亮「磁盘分析」，缓存扫描点亮「应用清理」。圆点用按钮内绝对定位的元素绘制、复用已有的 `scan-pulse` 动画，不参与流式布局，因此出现与消失都不会让导航项宽度或相邻控件位移；圆点随所在的导航按钮一起可点击，点击即跳到该页面。无障碍语义由导航项自身的 `title` 与 `aria-busy` 承担。

*备选*：保留独立「扫描中」按钮。放弃原因：它占用导航横向空间，出现和消失时会把整排导航推动一次；且按钮只表达「有任务在跑」，不表达「该去哪个页面看」，而圆点附着在目标页上同时回答这两个问题。
*备选*：在按钮文字后追加「扫描中」字样。放弃原因：导航项文字会随扫描状态变化，宽度抖动更明显，且与「导航只表达页面」的语义冲突。

## Risks / Trade-offs

- [单目录 `open()` 阻塞导致进度停更，用户仍可能误判卡死] → 进度载荷带 `elapsed_ms` 与最后更新时间，界面显示「已用时」而非仅「正在扫描…」；根治留待杠杆 ④。
- [事件在 webview 重载期间丢失] → 页面挂载时先调 `scan_progress` 取快照再订阅，二者都为空才判定空闲。
- [终态事件与快照命令并发，前端可能重复处理终态] → 前端以 `scanToken`（后端每次扫描生成的序号）去重，同一 token 的终态只应用一次。
- [`core:event:allow-listen` 权限遗漏导致静默收不到事件] → 任务清单里单列一项，并在验证步骤中确认事件确实到达。
- [节流间隔过小造成 IPC 抖动] → `PROGRESS_INTERVAL` 为常量，先取 200ms，按实测调整；前端合并渲染。

## Migration Plan

1. 后端先落地：`Session` 扩展、`ScanGuard`、`scan-progress`/`scan-finished` 事件、`scan_progress` 命令、`scan-in-progress` 错误码。此时旧前端行为不变（不订阅事件也不受影响）。
2. 前端接入：`ui/shared/tauri.ts` 增加 `listen`，`WorkspaceApp.vue` 拆分 `operation`/`scan`，移除导航 busy 早退。
3. 文档：`docs/index.md` 磁盘分析小节补充后台扫描与进度说明。
4. 回滚：前端改动集中在 `WorkspaceApp.vue` 与 `tauri.ts`，后端新增字段与命令均为增量，回滚前端即恢复到当前行为，无数据迁移。

## Open Questions

- `PROGRESS_INTERVAL` 的最终取值需要在真实 `$HOME` 扫描下实测确定，不影响 spec 与任务拆分。
- 菜单栏窗口是否也要显示扫描进度徽标，可留到后续变更再决定。
