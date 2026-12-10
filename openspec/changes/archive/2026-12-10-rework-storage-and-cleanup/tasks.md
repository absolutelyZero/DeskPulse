# Tasks

## 1. 目录索引骨架（后端）

- [x] 1.1 在 `src-tauri/src/scan/mod.rs` 新增 `IndexNode { path, size, direct_children, skipped, completeness, children: Option<Vec<IndexNode>> }` 与 `Completeness` 枚举（`Complete` / `PermissionDenied` / `ReadError` / `DepthTruncated`），常量 `INDEX_DEPTH_BUDGET: usize = 2`；验证方式：`cargo check --manifest-path src-tauri/Cargo.toml` 通过，且为 `IndexNode` 写一个构造与嵌套的单元测试。
- [x] 1.2 改造 `walk`（`src-tauri/src/scan/mod.rs:136`）为在遍历中同时产出 `IndexNode`：深度小于预算时保留 `children`，达到预算时把 `children` 置 `None` 并标记 `DepthTruncated`，读取失败时累加 `skipped` 并置 `PermissionDenied` 或 `ReadError`；验证方式：以含无权限子目录的临时目录跑单元测试，断言父节点 `skipped > 0` 且 `completeness != Complete`。
- [x] 1.3 重写 `disk_reported`（`src-tauri/src/scan/mod.rs:273`）为构建整棵索引并返回根节点，保留 `Scan{path, rows, skipped, cache_apps}` 的 `rows` 一级列表以兼容现有前端；验证方式：对临时目录树（3 层、每层 2 个子目录）扫描后，断言根 `size` 等于所有文件字节之和，`rows` 仍是一级子项。
- [x] 1.4 新增 `scan_children(token: u64, path: String)` 命令：从索引取该路径节点的子项返回，节点未展开时先做子扫描补全再返回；验证方式：对预算内目录调用返回子项且不触发遍历（对比调用前后 `Tracker` 的 `files` 计数不变），对预算外目录调用后该节点 `children` 不再为 `None`。
- [x] 1.5 为 `scan_children` 的补全路径加取消支持：补全被取消时节点保持未展开、已获得的子项仍可展示；验证方式：在补全过程中触发 `cancel_scan`，断言命令返回取消错误且随后再次调用仍可重新补全。
- [x] 1.6 新增索引失效逻辑：`scan_folder` 成功、`cancel_scan`、清理执行完成后都把当前索引标记失效；验证方式：清理后调用 `scan_children` 返回「需要重新扫描」错误而不是旧数据。
- [x] 1.7 为目录读取加超时守卫：新增 `open_dir` 与 `DirPool` 工作线程池，`READ_DIR_TIMEOUT = 5s`，`walk` / `build_index` / `expand` / `profiles` / `children_of` 全部改走 `open_dir`，超时目录计入 `skipped` 并标 `PermissionDenied` 且仍留在索引里；验证方式：单元测试 `opening_a_directory_returns_entries_and_reports_missing_ones` 通过，且真实 `$HOME` 扫描不再卡在被系统保护的容器目录上。

## 2. 大文件与类型构成（后端 + 派生视图）

- [x] 2.1 在 `walk` 的文件分支维护容量 200 的最小堆 `LARGE_FILE_LIMIT`，收集 `{ path, size, parent }`，并在遍历结束时按大小降序输出；验证方式：构造 250 个不同大小的文件，断言只返回 200 项且最小项不小于被丢弃的最大项。
- [x] 2.2 新增 `LARGE_FILE_THRESHOLD` 与四档阈值常量（50 MB / 100 MB / 500 MB / 1 GB），`scan_large_files(token, threshold)` 命令按阈值过滤并返回 `{ items, total, omitted }`；验证方式：切换阈值后 `total` 随之变化且不触发新扫描。
- [x] 2.3 在遍历时按扩展名映射到七个分类（应用与安装包、文档、图片、音视频、开发产物、缓存、其他），累加每类字节数；验证方式：构造含 `.dmg/.pdf/.jpg/.mp4/.o/.tmp` 与无扩展名文件的目录，断言七类合计等于总字节且未命中归入「其他」。
- [x] 2.4 新增 `scan_type_breakdown(token)` 命令返回各分类大小与占比，空分类不出现在结果中，占比之和为 100%（四舍五入误差吸收到最大类）；验证方式：单元测试断言占比之和恰为 100.0 且空分类缺席。

## 3. 扫描会话带上类型（磁盘 / 缓存）

- [x] 3.1 在 `src-tauri/src/main.rs` 的 `Session`（`main.rs:31`）增加 `kind: ScanKind`（`Disk` / `Caches`），在 `scan_folder` 中按 `caches` 参数赋值；验证方式：`cargo check` 通过，且磁盘扫描与缓存扫描各跑一次后 `scan_progress` 返回的 `kind` 不同。
- [x] 3.2 在 `ScanProgress`（`src-tauri/src/scan/mod.rs:24`）增加 `phase: ScanPhase`（`Walking` / `Aggregating`），遍历结束到索引整理之间切换阶段；验证方式：对包含十万级文件的目录扫描，观察到事件中 `phase` 先为 `Walking` 后为 `Aggregating`。
- [x] 3.3 让 `scan_progress`（`main.rs:191`）在快照中返回 `kind` 与 `phase`，并在无扫描时返回 `null`；验证方式：扫描中调用返回带 `kind` 与 `phase` 的快照，扫描结束后返回 `null`。
- [x] 3.4 保持互斥语义不变：磁盘扫描进行中调用缓存扫描、以及反向调用，都返回 `scan-in-progress` 而非并发；验证方式：两个方向各调用一次，断言错误信息含 `scan-in-progress` 且后端只有一个活动会话。

## 4. 清理规则目录化（后端）

- [x] 4.1 把 `src-tauri/src/scan/cache_rules.rs:3` 的 `AppRule` 扩展为携带 `id`、`group: RuleGroup`、`risk: RiskLevel`、`recovery: &'static str`，并新增 `RuleGroup`（9 个分组）与 `RiskLevel`（`Safe` / `NeedsRebuild` / `MayLoseData`）枚举；验证方式：`cargo check` 通过，且为 `default_checked()` 写单元测试断言仅 `Safe` 为真。
- [x] 4.2 把现有 34 条 `APPS`（`cache_rules.rs:37`）原样迁移到新结构，全部标为 `RuleGroup::AppCache` 且 `RiskLevel::Safe`，保证行为不变；验证方式：迁移前后对同一台机器跑 `caches()`，`rows` 的路径集合与 `cleanup` 判定完全一致。
- [x] 4.3 新增分组规则：系统垃圾（`~/Library/Logs`、`~/Library/Caches` 下的通用日志与临时文件）、更新残留（`~/Library/Caches/com.apple.SoftwareUpdate`、各 updater 的下载缓存）、开发工具（Xcode `DerivedData`/`Archives`、npm/pnpm/yarn 缓存、Cargo `target` 之外的 registry 缓存）、AI 工具与本地模型（Ollama、LM Studio、HuggingFace 缓存）、容器与虚拟机（Docker/OrbStack 磁盘镜像所在目录）、需要确认（`~/Library/Application Support` 下的用户数据目录）；验证方式：为每个分组写一条候选展开的单元测试，断言分组与风险等级正确。
- [x] 4.4 把 `CleanupEligibility`（`src-tauri/src/scan/mod.rs:232`）从三值枚举改为携带 `risk`、`recovery`、`blocked_reason` 的结构，并同步 `row()`（`mod.rs:253`）的填充逻辑；验证方式：`cargo check` 通过，且 `cargo test --manifest-path src-tauri/Cargo.toml` 中 `bulk_cleanup_rechecks_scope_identity_and_app_state` 更新后仍通过。
- [x] 4.5 新增「已回涨」判定：清理历史中记录的路径在当前扫描中同时满足 `> 50 MB` 与 `> 上次记录大小` 时，在对应行上标记回涨并附当前大小；验证方式：单元测试构造历史记录与当前大小，断言只有满足双阈值的行为被标记。

## 5. 清理路径守卫（后端）

- [x] 5.1 新增 `src-tauri/src/scan/guard.rs`，定义允许根（用户主目录、`std::env::temp_dir()`）与受保护路径常量清单（主目录本身、`~/Library`、`~/Documents`、`~/Desktop`、`~/Downloads`、`~/Library/Keychains`、`~/Library/Mobile Documents`、`~/Library/Mail`、`~/Library/Messages`、`~/Pictures/Photos Library.photoslibrary`、`~/.ssh`），导出 `fn check(home: &Path, target: &Path) -> Result<(), GuardReject>`；验证方式：为每条受保护路径写单元测试断言被拒绝，为主目录内的普通缓存目录写断言通过。
- [x] 5.2 在 `guard::check` 中加入真实路径校验：`canonicalize` 后必须仍位于允许根内、目标本身不能是符号链接、目标与允许根的 `st_dev` 必须一致；`canonicalize` 失败按拒绝处理；验证方式：构造指向 `/tmp` 之外目标的符号链接与跨卷路径，断言均被拒绝且 `GuardReject` 携带可展示原因。
- [x] 5.3 在清理计划生成处调用 `guard::check`，把不可清理项剔除并附原因；在 `move_batch`（`src-tauri/src/scan/cleanup.rs:40`）逐项执行前再调用一次；验证方式：单元测试断言计划中不含被拒项，且执行阶段路径被替换为符号链接时该项被跳过并记录原因。

## 6. 清理计划与历史（后端）

- [x] 6.1 新增 `CleanupPlan` 结构与 `plan_cleanup(paths)` 命令：逐项返回 `{ path, size, risk, recovery }` 与合计大小，不含任何执行动作；验证方式：调用后断言返回项数与传入路径数一致（除被守卫拒绝项），且未产生文件系统改动。
- [x] 6.2 新增 `src-tauri/src/store.rs`：路径为 `app_data_dir()/cleanup-history.json`，结构 `{ version: 1, entries: Vec<CleanupRecord> }`，写入用临时文件 + `rename` 原子替换，保留最近 50 条，读取失败或版本不识别时返回空历史且不覆盖原文件；验证方式：单元测试覆盖首次写入、追加、超限裁剪与损坏文件读取四条路径。
- [x] 6.3 新增 `cleanup_history()` 命令返回历史列表；验证方式：执行一次清理后调用返回 1 条记录，重启应用后再次调用仍返回该记录。
- [x] 6.4 让清理执行在完成后写入一条 `CleanupRecord`（时间、逐项路径与大小、成功与失败数、失败原因、释放字节）；验证方式：单元测试断言部分失败时 `failed > 0` 且记录中保留失败原因。

## 7. 清理会话独立于页面（后端）

- [x] 7.1 在 `AppState`（`main.rs:57`）增加 `cleanup: Mutex<Option<CleanupSession>>`，新增 `start_cleanup(paths)` 命令在 `spawn_blocking` 中执行，进度通过 `cleanup-progress` 事件上报；验证方式：`cargo check` 通过，且执行期间 `cleanup-progress` 至少触发一次。
- [x] 7.2 清理进入终态时上报一次 `cleanup-finished`（成功 / 部分失败 / 失败），并复位 `cleanup` 会话；验证方式：三条路径各触发一次，断言每个 token 只收到一次终态事件。
- [x] 7.3 新增 `cleanup_progress()` 快照命令，供页面重新进入时对齐；验证方式：清理中切走再切回，`cleanup_progress` 返回与事件一致的进度。
- [x] 7.4 清理运行中再次调用 `start_cleanup` 返回可识别错误码 `cleanup-in-progress`；验证方式：重复调用断言错误信息含该码。

## 8. 前端类型与视图层

- [x] 8.1 改 `ui/workspace/storage.ts`：新增 `IndexNode`、`LargeFile`、`TypeBreakdown`、`CleanupPlanItem`、`CleanupHistoryRecord`、`RiskLevel`、`RuleGroup` 类型，调整 `cacheBlockReason`（`storage.ts:42`）以匹配新的 `CleanupEligibility` 结构；验证方式：`npm run typecheck` 通过。
- [x] 8.2 把 `buildTreemap`（`storage.ts:81`）的输入从 `Entry[]` 改为索引节点的子项，保持现有面积图布局算法不变；验证方式：`npm run typecheck` 通过，且面积图在相同数据下与改造前渲染一致。
- [x] 8.3 在 `ui/workspace/WorkspaceApp.vue` 中把 `enter`（`:314`）与 `back`（`:324`）从「重新扫描」改为调用 `scan_children` 读取索引，移除 `resetDiskHistory`（`:229`）在层级导航中的调用；验证方式：下钻与返回时扫描进度与已用时间不变，且后端 `Tracker` 计数不增长。
- [x] 8.4 新增磁盘页视图切换（目录 / 大文件 / 类型构成）与对应组件，大文件视图提供四档阈值选择，类型构成视图展示七类占比；验证方式：`npm run typecheck` 与 `npm run ui:build` 通过，三个视图在真实扫描结果上均能渲染。
- [x] 8.5 在目录列表与类型视图中标注不完整节点（`skipped > 0` 或 `completeness != Complete`），大小显示为「约」；验证方式：对含无权限子目录的目录扫描后，界面显示不完整标记。
- [x] 8.6 把 `busy`（`WorkspaceApp.vue:19`）拆为 `cleaning`，清理状态不再占用页面级 busy；验证方式：`npm run typecheck` 通过，且清理期间页面交互不被禁用。
- [x] 8.7 让导航呼吸圆点在清理执行时显示在「应用清理」项上，并在磁盘扫描、缓存扫描、清理三者间保证同一时刻只有一个指示；验证方式：分别触发三类任务，观察圆点位置与唯一性。

## 9. 清理预览界面（前端）

- [x] 9.1 改造 `ui/workspace/CleanupDialog.vue`：按分组渲染可清理项，每行显示风险等级、恢复说明与默认勾选状态；验证方式：`npm run typecheck` 通过，且打开预览时安全项已勾选、高风险项未勾选。
- [x] 9.2 在预览中加入「目标释放空间」输入与自动勾选按钮，按「安全优先、大小降序」勾选，安全项不足时显示差额；验证方式：输入小于与大于安全项合计的两个值，分别断言勾选结果与差额提示。
- [x] 9.3 在执行前展示逐项计划（路径、大小、风险、恢复说明、合计），确认后按计划执行且不追加新路径；验证方式：确认前后对比计划项数与实际处理项数一致。
- [x] 9.4 新增清理历史面板：列出最近记录、上次清理时间与释放空间，可展开查看逐项结果与失败原因；验证方式：执行两次清理后历史显示 2 条，重启应用后仍显示。
- [x] 9.5 支持添加与移除自定义清理目录，添加时校验位于允许根内且未命中受保护路径，被拒时显示原因；验证方式：分别添加合法目录、`~/Library`、`~/Documents`，断言前者成功、后两者被拒并显示原因。

## 10. 文档

- [x] 10.1 重写 `docs/index.md` 的「磁盘分析」小节：说明索引与深度预算、下钻不重扫、大文件与类型构成两个视图、不完整标记的含义；验证方式：`npm run ui:build` 通过，站点构建后该小节渲染正常。
- [x] 10.2 重写「应用清理」小节：说明分组、风险等级、恢复说明、默认勾选策略、目标空间自动勾选、清理历史与回涨提示、受保护路径清单；验证方式：站点构建后该小节渲染正常，且 `<details>` 中的应用清单与规则表分组一致。

## 11. 集成验证

- [x] 11.1 在本机真实 `$HOME` 上完整跑一次扫描，记录索引节点数与峰值内存，确认 `INDEX_DEPTH_BUDGET = 2` 下内存未超过 100 MB；验证方式：手动执行并记录观察结果（实测 702.47s、285349 个目录、1617265 个文件、约 210 GB；索引节点 1764 个、实测 487100 字节约 476 KB，远低于 100 MB，预算保持 2）。
- [x] 11.2 真实下钻三层并返回，确认全程无新增遍历、进度与已用时间不变、父级大小恒定；验证方式：手动执行并记录观察结果（`home_scan_records_index_size_and_expands_without_rescanning` release 实测 896.83s、约 210 GB；索引节点 1765 个、实测内存 487347 字节约 476 KB；下钻第一层 112 个目录、第二层 1621 个条目，`tracker.snapshot()` 前后 directories/files/bytes 均不变、`scanned_files()` 不变；预算=2 下第三层需补全，补全 3 个节点后节点与父级大小恒定）。
- [x] 11.3 真实执行一次清理：确认计划可预览、执行后逐项结果可核对、历史写入、废纸篓中可恢复；验证方式：手动执行并记录观察结果（`real_cleanup_plans_moves_and_records_history`：计划 1 项合计 4 字节、不可清理 0 项，执行后移动 1 项、跳过 0 项并逐项打印跳过原因，历史写入后 `load_history` 读到 1 条、`succeeded == 1`、`freed_bytes == plan.total`；`real_trash_round_trips_through_the_system_trash`：探针目录经 NSFileManager 移入废纸篓后 Finder 中可见 `disklens-trash-probe-35646`，再用 Finder 拖回原目录、`inner/probe.bin` 完好）。
- [x] 11.4 跑全量检查：`npm run typecheck`、`npm run ui:build`、`cargo fmt --manifest-path src-tauri/Cargo.toml -- --check`、`cargo check --manifest-path src-tauri/Cargo.toml`、`cargo test --manifest-path src-tauri/Cargo.toml`，全部通过。
- [x] 11.5 跑 `openspec validate rework-storage-and-cleanup --strict`，确认变更仍然有效。

## 12. 大文件选中与删除

- [x] 12.1 后端新增大文件删除命令（接收完整文件路径列表），逐项经 `guard::check` 校验并确认位于本次索引的大文件清单内，通过后 `move_to_trash` 移入废纸篓，返回逐项成功/跳过/失败与原因；验证方式：单元测试断言受保护路径、符号链接、跨卷路径被跳过且原因可展示，合法文件被移入废纸篓。
- [x] 12.2 后端新增大文件删除计划命令，逐项返回路径、大小、风险等级（固定 `MayLoseData`）与恢复说明及合计，执行时不追加计划外文件；验证方式：调用计划命令返回项数与传入路径数一致且无文件系统改动。
- [x] 12.3 大文件删除结果写入 `store.rs` 的清理历史（时间、逐项结果、释放空间），复用 `cleanup_history()` 查询；验证方式：删除后 `load_history` 读到新记录，重启后仍可读取。
- [x] 12.4 前端大文件视图增加逐行勾选、全选与删除按钮，删除前展示计划确认，不可删除项显示原因且不可勾选，删除后列表刷新并提示索引失效；验证方式：`npm run typecheck` 与 `npm run ui:build` 通过，真实大文件上勾选删除后列表与提示符合预期。
- [x] 12.5 大文件删除执行期间导航呼吸圆点显示在「磁盘分析」导航项，任务独立于页面、同一时刻至多一个指示，终态后消失；验证方式：删除中切走再切回观察圆点位置与唯一性。
- [x] 12.6 重跑全量验证：`npm run typecheck`、`npm run ui:build`、`cargo fmt/check/test`、`openspec validate rework-storage-and-cleanup --strict`；验证方式：全部通过，并新增一条大文件删除相关的后端单测。

## 13. 两页显示状态隔离

- [x] 13.1 在 `ui/workspace/WorkspaceApp.vue` 把磁盘分析页与应用清理页的显示状态拆为两份独立状态槽（结果行、应用列表、筛选、选中项、视图、导航层级、状态文案、错误、索引失效标记、大文件与类型视图数据），渲染只读当前页的槽；验证方式：`npm run typecheck` 通过，切页只读当前页状态、不重置另一页。
- [x] 13.2 让扫描结果按任务类型写入所属页的状态槽，切页恢复离开时的结果且不发起新的扫描；验证方式：磁盘扫描后切到应用清理页扫描，切回磁盘页仍显示原磁盘结果，全程无额外 `scan_folder` 调用。
- [x] 13.3 让清理与大文件删除的结果、状态文案与索引失效标记按页隔离：清理只标记磁盘页索引失效、不污染应用清理页显示，一页的错误与选择不影响另一页；验证方式：`npm run typecheck` 通过，清理后切页两页内容互不影响且失效提示只出现在磁盘页。
- [x] 13.4 重跑全量验证：`npm run typecheck`、`npm run ui:build`、`cargo fmt/check/test`、`openspec validate rework-storage-and-cleanup --strict`；验证方式：全部通过。

## Workflow follow-up

- 实现完成并满足项目评审要求后归档该变更。
- 归档后确认 `openspec/specs/` 下新增的四个能力目录与更新后的 `disk-scan`、`workspace-navigation` 内容正确。
