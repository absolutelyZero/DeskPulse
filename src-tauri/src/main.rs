#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(any(target_os = "macos", windows))]
mod capture;
mod device_hub;
mod scan;
mod status;
mod store;

use scan::cleanup::{CleanupPlan, PlanItem};
use scan::{Completeness, Entry, IndexNode, LargeFile, Scan, ScanPhase, ScanProgress, TypeShare};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Instant,
};
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};

/// 把路径移到废纸篓。macOS 上走 NSFileManager 而不是 Finder：Finder 方式需要用户授权
/// 「控制访达」，在无头进程里会直接失败；NSFileManager 不需要额外授权，恢复时从废纸篓拖出即可。
fn move_to_trash(path: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        let mut context = trash::TrashContext::new();
        context.set_delete_method(DeleteMethod::NsFileManager);
        context.delete(path).map_err(|error| error.to_string())
    }
    #[cfg(not(target_os = "macos"))]
    {
        trash::delete(path).map_err(|error| error.to_string())
    }
}

/// 扫描类型：磁盘分析与缓存扫描共用同一个互斥会话。
#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum ScanKind {
    Disk,
    Caches,
}

/// 扫描终态，随 scan-finished 事件一起下发。
#[derive(Clone, serde::Serialize)]
struct ScanOutcome {
    token: u64,
    kind: ScanKind,
    outcome: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
}

/// 进度事件与快照：在遍历计数之外带上扫描类型。
#[derive(Clone, serde::Serialize)]
struct ScanSnapshot {
    #[serde(flatten)]
    progress: ScanProgress,
    kind: ScanKind,
}

#[derive(Default)]
struct Session {
    active: bool,
    kind: ScanKind,
    rows: Vec<Entry>,
    related_rows: Vec<Entry>,
    progress: Option<ScanProgress>,
    token: u64,
    started_at: Option<Instant>,
    /// 只有磁盘/缓存扫描会推进度事件；相关缓存预览等短任务不复用这套状态。
    tracked: bool,
    /// 磁盘索引。缓存扫描不建索引。
    root: Option<IndexNode>,
    large_files: Vec<LargeFile>,
    types: Vec<(&'static str, u64)>,
    /// 索引失效后拒绝再读，提示用户重新扫描。
    index_invalid: bool,
}

impl Default for ScanKind {
    fn default() -> Self {
        ScanKind::Disk
    }
}

impl Session {
    /// 开一个新扫描令牌，并清空上一次的计数。
    fn begin(&mut self, kind: ScanKind) -> u64 {
        self.token = self.token.wrapping_add(1).max(1);
        self.active = true;
        self.kind = kind;
        self.progress = None;
        self.started_at = Some(Instant::now());
        self.tracked = true;
        self.token
    }

    fn drop_index(&mut self) {
        self.root = None;
        self.large_files.clear();
        self.types.clear();
        self.index_invalid = false;
    }
}

/// 清理会话的进度快照。
#[derive(Clone, serde::Serialize)]
struct CleanupProgress {
    token: u64,
    /// 任务类型：目录清理（caches）或大文件删除（large）。
    kind: &'static str,
    index: usize,
    total: usize,
    current: String,
    moved: usize,
    failed: usize,
}

#[derive(Default)]
struct CleanupSession {
    /// 当前清理令牌，快照命令据此与事件对齐。
    #[allow(dead_code)]
    token: u64,
    progress: Option<CleanupProgress>,
}

#[derive(Clone, serde::Serialize)]
struct CleanupOutcome {
    token: u64,
    /// 任务类型：目录清理（caches）或大文件删除（large）。
    kind: &'static str,
    outcome: &'static str,
    moved: usize,
    failed: usize,
    freed_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
}

#[derive(Clone, Default)]
struct AppState {
    session: Arc<Mutex<Session>>,
    cleanup: Arc<Mutex<Option<CleanupSession>>>,
    cancelled: Arc<AtomicBool>,
    /// 清理会话令牌的单调来源：会话对象本身用完即清，令牌不能跟着归零。
    cleanup_seq: Arc<AtomicU64>,
}

fn home(app: &AppHandle) -> Result<PathBuf, String> {
    app.path().home_dir().map_err(|error| error.to_string())
}

fn data_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|error| error.to_string())?;
    std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    Ok(dir)
}

/// 把一次进度同时写进会话快照并广播给所有窗口。
fn publish_progress(app: &AppHandle, state: &AppState, payload: ScanProgress) {
    let mut kind = ScanKind::Disk;
    if let Ok(mut session) = state.session.lock() {
        kind = session.kind;
        session.progress = Some(payload.clone());
    }
    let _ = app.emit(
        "scan-progress",
        ScanSnapshot {
            progress: payload,
            kind,
        },
    );
}

/// 扫描守卫。无论是正常返回、提前 return 还是 panic，Drop 都会复位会话并补发一次终态事件，
/// 避免前端停留在「扫描中」而无法再发起扫描。
struct ScanGuard {
    app: AppHandle,
    state: AppState,
    token: u64,
    finished: bool,
}

impl ScanGuard {
    fn new(app: AppHandle, state: AppState, token: u64) -> Self {
        Self {
            app,
            state,
            token,
            finished: false,
        }
    }

    fn finish(mut self, outcome: &'static str, message: Option<String>) {
        self.finished = true;
        self.settle(outcome, message);
    }

    fn settle(&self, outcome: &'static str, message: Option<String>) {
        let mut kind = ScanKind::Disk;
        if let Ok(mut session) = self.state.session.lock() {
            kind = session.kind;
            session.active = false;
            session.progress = None;
            session.started_at = None;
            session.tracked = false;
            if outcome != "completed" {
                // 中断的扫描留下的索引不完整，不允许再被当成当前结果使用。
                session.index_invalid = session.root.is_some();
            }
        }
        let payload = ScanOutcome {
            token: self.token,
            kind,
            outcome,
            message,
        };
        let _ = self.app.emit("scan-finished", payload);
    }
}

impl Drop for ScanGuard {
    fn drop(&mut self) {
        if !self.finished {
            self.settle("failed", Some("扫描意外终止".into()));
        }
    }
}

/// 清理守卫：无论正常结束还是 panic，都保证复位清理会话并补发一次终态。
struct CleanupGuard {
    app: AppHandle,
    state: AppState,
    token: u64,
    finished: bool,
}

impl CleanupGuard {
    fn new(app: AppHandle, state: AppState, token: u64) -> Self {
        Self {
            app,
            state,
            token,
            finished: false,
        }
    }

    fn finish(mut self, outcome: CleanupOutcome) {
        self.finished = true;
        self.settle(outcome);
    }

    fn settle(&self, payload: CleanupOutcome) {
        if let Ok(mut cleanup) = self.state.cleanup.lock() {
            *cleanup = None;
        }
        let _ = self.app.emit("cleanup-finished", payload);
    }
}

impl Drop for CleanupGuard {
    fn drop(&mut self) {
        if !self.finished {
            self.settle(CleanupOutcome {
                token: self.token,
                kind: "caches",
                outcome: "failed",
                moved: 0,
                failed: 0,
                freed_bytes: 0,
                message: Some("清理意外终止".into()),
            });
        }
    }
}

#[tauri::command]
async fn scan_folder(
    app: AppHandle,
    state: State<'_, AppState>,
    path: Option<String>,
    caches: bool,
) -> Result<Scan, String> {
    if caches && !cfg!(target_os = "macos") {
        return Err("应用缓存清理目前只支持 macOS".into());
    }
    let root = match (caches, path) {
        (false, Some(path)) if Path::new(&path).is_absolute() => PathBuf::from(path),
        (false, Some(_)) => return Err("请选择绝对路径".into()),
        _ => home(&app)?,
    };
    let state = state.inner().clone();
    let dir = data_dir(&app)?;
    let kind = if caches {
        ScanKind::Caches
    } else {
        ScanKind::Disk
    };
    let token = {
        if state
            .cleanup
            .lock()
            .map_err(|error| error.to_string())?
            .is_some()
        {
            return Err("cleanup-in-progress".into());
        }
        let mut session = state.session.lock().map_err(|error| error.to_string())?;
        if session.active {
            // 错误码供前端识别为「已在扫描」，直接进入观察态而不是弹错误。
            return Err("scan-in-progress".into());
        }
        state.cancelled.store(false, Ordering::Relaxed);
        session.rows.clear();
        session.related_rows.clear();
        session.drop_index();
        session.begin(kind)
    };
    let guard = ScanGuard::new(app.clone(), state.clone(), token);
    let scan_state = state.clone();
    let scan_app = app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let sink_state = scan_state.clone();
        let sink = move |payload: ScanProgress| publish_progress(&scan_app, &sink_state, payload);
        let mut tracker = scan::Tracker::new(token, Some(&sink));
        if caches {
            scan::running_bundle_ids().map(|running| {
                let last_sizes = last_cleanup_sizes(&dir);
                scan::caches_reported(
                    &root,
                    &scan_state.cancelled,
                    &running,
                    &last_sizes,
                    &mut tracker,
                )
            })
        } else {
            scan::disk_reported(&root, &scan_state.cancelled, &mut tracker)
                .map_err(|error| error.to_string())
        }
    })
    .await
    .map_err(|error| error.to_string())?;

    match result {
        Ok(report) => {
            {
                let mut session = state.session.lock().map_err(|error| error.to_string())?;
                session.rows = report.rows.clone();
                session.root = report.root.clone();
                session.large_files = report.large_files.clone();
                session.types = report.types.clone();
            }
            guard.finish("completed", None);
            Ok(report)
        }
        Err(error) => {
            if state.cancelled.load(Ordering::Relaxed) {
                guard.finish("cancelled", None);
                Err("扫描已取消".into())
            } else {
                guard.finish("failed", Some(error.clone()));
                Err(error)
            }
        }
    }
}

/// 返回当前扫描快照。无扫描进行时返回 null，供前端在重载或切回页面后补齐状态。
#[tauri::command]
fn scan_progress(state: State<'_, AppState>) -> Result<Option<ScanSnapshot>, String> {
    let session = state.session.lock().map_err(|error| error.to_string())?;
    if !session.active || !session.tracked {
        return Ok(None);
    }
    let progress = session.progress.clone().unwrap_or(ScanProgress {
        token: session.token,
        directories: 0,
        files: 0,
        bytes: 0,
        current: String::new(),
        elapsed_ms: session
            .started_at
            .map(|started| started.elapsed().as_millis() as u64)
            .unwrap_or(0),
        phase: ScanPhase::Walking,
    });
    Ok(Some(ScanSnapshot {
        progress,
        kind: session.kind,
    }))
}

/// 索引中一层目录的视图。
#[derive(Clone, serde::Serialize)]
struct ScanView {
    path: String,
    size: u64,
    rows: Vec<Entry>,
    skipped: u64,
    completeness: Completeness,
    expanded: bool,
    nodes: usize,
}

fn view_of(node: &IndexNode) -> ScanView {
    ScanView {
        path: node.path.clone(),
        size: node.size,
        rows: scan::children_rows(node),
        skipped: node.skipped,
        completeness: node.completeness,
        // 只有真正补全过的节点才算已展开；取消留下的部分子项仍需补全。
        expanded: node.children.is_some() && node.completeness != Completeness::DepthTruncated,
        nodes: node.count(),
    }
}

/// 从索引读一层子项。节点未展开时先补全，补全结果合并回同一索引。
#[tauri::command]
async fn scan_children(
    app: AppHandle,
    state: State<'_, AppState>,
    token: u64,
    path: String,
) -> Result<ScanView, String> {
    let state = state.inner().clone();
    let (node, needs_expand) = {
        let session = state.session.lock().map_err(|error| error.to_string())?;
        if session.kind != ScanKind::Disk {
            return Err("请先扫描磁盘".into());
        }
        let root = session.root.as_ref().ok_or("索引已失效，请重新扫描")?;
        if session.index_invalid {
            return Err("索引已失效，请重新扫描".into());
        }
        let node = root.find(&path).ok_or("该目录不在本次索引中")?;
        if token != session.token && !session.active {
            return Err("扫描结果已更新，请重新选择目录".into());
        }
        // 被取消的补全会留下部分子项并把节点保持为 DepthTruncated，这类节点允许重新补全。
        let needs_expand =
            node.children.is_none() || node.completeness == Completeness::DepthTruncated;
        (node.clone(), needs_expand)
    };
    if !needs_expand {
        return Ok(view_of(&node));
    }

    let mut node = node;
    state.cancelled.store(false, Ordering::Relaxed);
    let expand_state = state.clone();
    let cancelled = expand_state.cancelled.clone();
    let expanded = tauri::async_runtime::spawn_blocking(move || {
        let result = scan::expand(&mut node, &cancelled);
        (node, result)
    })
    .await
    .map_err(|error| error.to_string())?;
    let (node, result) = expanded;

    {
        let mut session = state.session.lock().map_err(|error| error.to_string())?;
        if session.index_invalid || session.root.is_none() {
            return Err("索引已失效，请重新扫描".into());
        }
        if let Some(root) = session.root.as_mut() {
            if let Some(target) = root.find_mut(&node.path) {
                *target = node.clone();
            }
        }
    }
    let _ = app;
    result?;
    Ok(view_of(&node))
}

/// 大文件视图：按阈值过滤，不重新遍历。
#[derive(Clone, serde::Serialize)]
struct LargeFileList {
    threshold: u64,
    items: Vec<LargeFile>,
    total: usize,
    omitted: usize,
}

#[tauri::command]
fn scan_large_files(
    state: State<'_, AppState>,
    token: u64,
    threshold: Option<u64>,
) -> Result<LargeFileList, String> {
    let session = state.session.lock().map_err(|error| error.to_string())?;
    if session.kind != ScanKind::Disk {
        return Err("请先扫描磁盘".into());
    }
    if session.index_invalid {
        return Err("索引已失效，请重新扫描".into());
    }
    let _ = token;
    let threshold = threshold.unwrap_or(scan::LARGE_FILE_THRESHOLD);
    let (items, omitted) =
        scan::large_files(&session.large_files, threshold, scan::LARGE_FILE_LIMIT);
    let total = items.len() + omitted;
    Ok(LargeFileList {
        threshold,
        items,
        total,
        omitted,
    })
}

#[tauri::command]
fn scan_type_breakdown(state: State<'_, AppState>, token: u64) -> Result<Vec<TypeShare>, String> {
    let session = state.session.lock().map_err(|error| error.to_string())?;
    if session.kind != ScanKind::Disk {
        return Err("请先扫描磁盘".into());
    }
    if session.index_invalid {
        return Err("索引已失效，请重新扫描".into());
    }
    let _ = token;
    Ok(scan::type_shares(&session.types))
}

#[tauri::command]
async fn scan_related_caches(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    path: String,
) -> Result<Scan, String> {
    if !cfg!(target_os = "macos") || window.label() != "main" {
        return Err("相关缓存预览仅支持 macOS 主窗口".into());
    }
    let home = home(&app)?;
    let state = state.inner().clone();
    let selected = {
        let mut session = state.session.lock().map_err(|error| error.to_string())?;
        if session.active || session.kind != ScanKind::Caches {
            return Err("请先完成目录扫描".into());
        }
        session.related_rows.clear();
        let selected = session
            .rows
            .iter()
            .find(|row| row.directory && row.path == path)
            .cloned()
            .ok_or("请选择本次扫描中的目录")?;
        state.cancelled.store(false, Ordering::Relaxed);
        session.active = true;
        session.tracked = false;
        selected
    };
    tauri::async_runtime::spawn_blocking(move || {
        let result = scan::running_bundle_ids().and_then(|running| {
            scan::related_caches(
                &home,
                &selected,
                &state.cancelled,
                &running,
                &HashMap::new(),
            )
        });
        let mut session = state.session.lock().map_err(|error| error.to_string())?;
        session.active = false;
        if state.cancelled.load(Ordering::Relaxed) {
            return Err("扫描已取消".into());
        }
        let result = result?;
        session.related_rows = result.rows.clone();
        Ok(result)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
fn cancel_scan(state: State<'_, AppState>) {
    state.cancelled.store(true, Ordering::Relaxed);
}

#[tauri::command]
fn reveal(state: State<'_, AppState>, path: String) -> Result<(), String> {
    let session = state.session.lock().map_err(|error| error.to_string())?;
    let known = session.rows.iter().any(|entry| entry.path == path)
        || session
            .root
            .as_ref()
            .and_then(|root| root.find(&path))
            .is_some();
    if !known {
        return Err("请先扫描这个项目".into());
    }
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = Command::new("/usr/bin/open");
        command.args(["-R", &path]);
        command
    };
    #[cfg(windows)]
    let mut command = {
        let root = std::env::var_os("SystemRoot").ok_or("找不到 Windows 系统目录")?;
        let mut command = Command::new(PathBuf::from(root).join("explorer.exe"));
        command.arg(format!("/select,{path}"));
        command
    };
    command
        .spawn()
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[tauri::command]
async fn trash_cache(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
) -> Result<(), String> {
    if !cfg!(target_os = "macos") {
        return Err("应用缓存清理目前只支持 macOS".into());
    }
    let home = home(&app)?;
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut session = state.session.lock().map_err(|error| error.to_string())?;
        if session.active || session.kind != ScanKind::Caches {
            return Err("请先扫描应用缓存".into());
        }
        let running = scan::running_bundle_ids()?;
        scan::cleanup::move_cache(&home, &mut session.rows, &path, &running, move_to_trash)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn trash_caches(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    paths: Vec<String>,
) -> Result<scan::cleanup::BatchResult, String> {
    if !cfg!(target_os = "macos") || window.label() != "main" {
        return Err("批量清理仅支持 macOS 主窗口".into());
    }
    let home = home(&app)?;
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut session = state.session.lock().map_err(|error| error.to_string())?;
        if session.active || session.kind != ScanKind::Caches {
            return Err("请先扫描应用缓存".into());
        }
        let running = scan::running_bundle_ids()?;
        Ok(scan::cleanup::move_batch(
            &home,
            &mut session.rows,
            paths,
            &running,
            move_to_trash,
        ))
    })
    .await
    .map_err(|error| error.to_string())?
}

/// 生成清理计划。只读，不产生任何文件系统改动。
#[tauri::command]
async fn plan_cleanup(
    app: AppHandle,
    state: State<'_, AppState>,
    paths: Vec<String>,
) -> Result<CleanupPlan, String> {
    if !cfg!(target_os = "macos") {
        return Err("应用缓存清理目前只支持 macOS".into());
    }
    let home = home(&app)?;
    let dir = data_dir(&app)?;
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let cancelled = state.cancelled.clone();
        let (rows, custom_dirs) = {
            let mut session = state.session.lock().map_err(|error| error.to_string())?;
            if session.active {
                return Err("请先等待扫描完成".into());
            }
            (
                std::mem::take(&mut session.rows),
                store::load_custom_dirs(&dir),
            )
        };
        let running = scan::running_bundle_ids().unwrap_or_default();
        let plan = scan::cleanup::plan_with_custom(
            &home,
            &rows,
            &paths,
            &running,
            &custom_dirs,
            &cancelled,
        );
        if let Ok(mut session) = state.session.lock() {
            session.rows = rows;
        }
        Ok(plan)
    })
    .await
    .map_err(|error| error.to_string())?
}

/// 扫描视图的固定选项：大文件阈值四档与类型构成分类。
#[derive(serde::Serialize)]
struct ScanOptions {
    thresholds: Vec<u64>,
    default_threshold: u64,
    categories: Vec<&'static str>,
}

#[tauri::command]
fn scan_options() -> ScanOptions {
    ScanOptions {
        thresholds: scan::LARGE_FILE_THRESHOLDS.to_vec(),
        default_threshold: scan::LARGE_FILE_THRESHOLD,
        categories: scan::TYPE_CATEGORIES.to_vec(),
    }
}

/// 清理规则目录：分组、风险等级与规则清单，供界面分组渲染。
#[derive(serde::Serialize)]
struct Catalog {
    groups: Vec<CatalogGroup>,
    rules: Vec<CatalogRule>,
    protected: Vec<&'static str>,
}

#[derive(serde::Serialize)]
struct CatalogGroup {
    key: &'static str,
    label: &'static str,
}

#[derive(serde::Serialize)]
struct CatalogRule {
    id: &'static str,
    name: &'static str,
    group: &'static str,
    risk: &'static str,
    risk_label: &'static str,
    recovery: &'static str,
    default_checked: bool,
}

#[tauri::command]
fn cleanup_catalog() -> Catalog {
    use scan::cache_rules::{RuleGroup, APPS, RULES};
    let mut rules = Vec::new();
    for rule in RULES
        .iter()
        .map(|rule| rule.meta)
        .chain(APPS.iter().map(|app| app.meta))
    {
        rules.push(CatalogRule {
            id: rule.id,
            name: rule.name,
            group: rule.group.key(),
            risk: rule.risk.key(),
            risk_label: rule.risk.label(),
            recovery: rule.recovery,
            default_checked: rule.risk.default_checked(),
        });
    }
    Catalog {
        groups: RuleGroup::ALL
            .iter()
            .filter(|group| **group != RuleGroup::Custom)
            .map(|group| CatalogGroup {
                key: group.key(),
                label: group.label(),
            })
            .collect(),
        rules,
        protected: scan::guard::PROTECTED_LABELS.to_vec(),
    }
}

/// 上一次清理中每个路径记录的大小，用于回涨判定。
fn last_cleanup_sizes(dir: &Path) -> HashMap<String, u64> {
    let mut sizes = HashMap::new();
    if let Some(record) = store::load_history(dir).into_iter().next() {
        for item in record.items {
            sizes.insert(item.path, item.size);
        }
    }
    sizes
}

#[tauri::command]
fn cleanup_history(app: AppHandle) -> Result<Vec<store::CleanupRecord>, String> {
    Ok(store::load_history(&data_dir(&app)?))
}

#[tauri::command]
fn cleanup_progress(state: State<'_, AppState>) -> Result<Option<CleanupProgress>, String> {
    let cleanup = state.cleanup.lock().map_err(|error| error.to_string())?;
    Ok(cleanup
        .as_ref()
        .and_then(|session| session.progress.clone()))
}

#[tauri::command]
async fn start_cleanup(
    app: AppHandle,
    state: State<'_, AppState>,
    paths: Vec<String>,
) -> Result<scan::cleanup::BatchResult, String> {
    if !cfg!(target_os = "macos") {
        return Err("应用缓存清理目前只支持 macOS".into());
    }
    let home = home(&app)?;
    let dir = data_dir(&app)?;
    let state = state.inner().clone();
    let token = {
        let mut cleanup = state.cleanup.lock().map_err(|error| error.to_string())?;
        if cleanup.is_some() {
            return Err("cleanup-in-progress".into());
        }
        let mut session = state.session.lock().map_err(|error| error.to_string())?;
        if session.active {
            return Err("scan-in-progress".into());
        }
        let token = state.cleanup_seq.fetch_add(1, Ordering::Relaxed) + 1;
        *cleanup = Some(CleanupSession {
            token,
            progress: None,
        });
        session.index_invalid = session.root.is_some();
        token
    };
    let guard = CleanupGuard::new(app.clone(), state.clone(), token);
    let cleanup_state = state.clone();
    let cleanup_app = app.clone();
    let sink_state = state.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let (rows, custom_dirs) = {
            let mut session = cleanup_state
                .session
                .lock()
                .map_err(|error| error.to_string())?;
            (
                std::mem::take(&mut session.rows),
                store::load_custom_dirs(&dir),
            )
        };
        let running = scan::running_bundle_ids().unwrap_or_default();
        let plan = scan::cleanup::plan_with_custom(
            &home,
            &rows,
            &paths,
            &running,
            &custom_dirs,
            &cleanup_state.cancelled,
        );
        let wanted = plan
            .items
            .iter()
            .map(|item| item.path.clone())
            .collect::<Vec<_>>();
        let planned: Vec<PlanItem> = plan.items.clone();
        let mut rows = rows;
        let done = std::cell::Cell::new(0usize);
        let failed = std::cell::Cell::new(0usize);
        let report_progress = |index: usize, total: usize, current: &str| {
            let payload = CleanupProgress {
                token,
                kind: "caches",
                index,
                total,
                current: current.to_owned(),
                moved: done.get(),
                failed: failed.get(),
            };
            if let Ok(mut cleanup) = sink_state.cleanup.lock() {
                if let Some(session) = cleanup.as_mut() {
                    session.progress = Some(payload.clone());
                }
            }
            let _ = cleanup_app.emit("cleanup-progress", payload);
        };
        let result = scan::cleanup::execute_with_custom(
            &home,
            &mut rows,
            &wanted,
            &running,
            &custom_dirs,
            move_to_trash,
            |index, total, current| {
                if !current.is_empty() {
                    done.set(index);
                }
                report_progress(index, total, current);
            },
        );
        done.set(result.moved.len());
        failed.set(result.skipped.len());
        let freed_bytes = planned
            .iter()
            .filter(|item| result.moved.contains(&item.path))
            .map(|item| item.size)
            .sum();
        let record = store::CleanupRecord {
            finished_at: now_millis(),
            items: planned
                .iter()
                .map(|item| store::CleanupItem {
                    path: item.path.clone(),
                    size: item.size,
                    risk: format!("{:?}", item.risk),
                    ok: result.moved.contains(&item.path),
                    reason: result
                        .skipped
                        .iter()
                        .find(|skipped| skipped.path == item.path)
                        .map(|skipped| skipped.reason.clone()),
                })
                .collect(),
            succeeded: result.moved.len(),
            failed: result.skipped.len(),
            skipped: plan.blocked.len(),
            freed_bytes,
        };
        let _ = store::append_history(&dir, record);
        if let Ok(mut session) = cleanup_state.session.lock() {
            session.rows = rows;
        }
        Ok::<_, String>((result, freed_bytes))
    })
    .await
    .map_err(|error| error.to_string())?;

    match result {
        Ok((result, freed_bytes)) => {
            let outcome = if result.skipped.is_empty() {
                "completed"
            } else if result.moved.is_empty() {
                "failed"
            } else {
                "partial"
            };
            guard.finish(CleanupOutcome {
                token,
                kind: "caches",
                outcome,
                moved: result.moved.len(),
                failed: result.skipped.len(),
                freed_bytes,
                message: None,
            });
            Ok(result)
        }
        Err(error) => {
            guard.finish(CleanupOutcome {
                token,
                kind: "caches",
                outcome: "failed",
                moved: 0,
                failed: 0,
                freed_bytes: 0,
                message: Some(error.clone()),
            });
            Err(error)
        }
    }
}

/// 大文件删除计划：逐项校验守卫，确认位于本次索引的大文件清单内。
#[tauri::command]
fn plan_large_files(
    app: AppHandle,
    state: State<'_, AppState>,
    paths: Vec<String>,
) -> Result<scan::cleanup::CleanupPlan, String> {
    let home = home(&app)?;
    let session = state.session.lock().map_err(|error| error.to_string())?;
    if session.kind != ScanKind::Disk {
        return Err("请先扫描磁盘".into());
    }
    if session.index_invalid {
        return Err("索引已失效，请重新扫描".into());
    }
    Ok(scan::cleanup::plan_large_files(
        &home,
        &session.large_files,
        &paths,
    ))
}

/// 大文件删除：独立会话，逐项守卫 + 废纸篓，结果写入清理历史。
#[tauri::command]
async fn delete_large_files(
    app: AppHandle,
    state: State<'_, AppState>,
    paths: Vec<String>,
) -> Result<scan::cleanup::BatchResult, String> {
    let home = home(&app)?;
    let dir = data_dir(&app)?;
    let state = state.inner().clone();
    let (token, large_files) = {
        let mut cleanup = state.cleanup.lock().map_err(|error| error.to_string())?;
        if cleanup.is_some() {
            return Err("cleanup-in-progress".into());
        }
        let session = state.session.lock().map_err(|error| error.to_string())?;
        if session.active {
            return Err("scan-in-progress".into());
        }
        if session.kind != ScanKind::Disk || session.index_invalid {
            return Err("请先扫描磁盘".into());
        }
        let token = state.cleanup_seq.fetch_add(1, Ordering::Relaxed) + 1;
        *cleanup = Some(CleanupSession {
            token,
            progress: None,
        });
        (token, session.large_files.clone())
    };
    let guard = CleanupGuard::new(app.clone(), state.clone(), token);
    let sink_state = state.clone();
    let sink_app = app.clone();
    let planned = scan::cleanup::plan_large_files(&home, &large_files, &paths);
    let wanted: Vec<String> = planned.items.iter().map(|item| item.path.clone()).collect();
    let wanted_for_history = planned.items.clone();
    let blocked_count = planned.blocked.len();
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        let report_progress = |index: usize, total: usize, current: &str| {
            let payload = CleanupProgress {
                token,
                kind: "large",
                index,
                total,
                current: current.to_owned(),
                moved: 0,
                failed: 0,
            };
            if let Ok(mut cleanup) = sink_state.cleanup.lock() {
                if let Some(session) = cleanup.as_mut() {
                    session.progress = Some(payload.clone());
                }
            }
            let _ = sink_app.emit("cleanup-progress", payload);
        };
        let (result, freed_bytes) = scan::cleanup::delete_large_files(
            &home,
            &large_files,
            &wanted,
            move_to_trash,
            report_progress,
        );
        let moved: std::collections::HashSet<String> = result.moved.iter().cloned().collect();
        let record = store::CleanupRecord {
            finished_at: now_millis(),
            items: wanted_for_history
                .iter()
                .map(|item| store::CleanupItem {
                    path: item.path.clone(),
                    size: item.size,
                    risk: format!("{:?}", item.risk),
                    ok: moved.contains(&item.path),
                    reason: result
                        .skipped
                        .iter()
                        .find(|skipped| skipped.path == item.path)
                        .map(|skipped| skipped.reason.clone()),
                })
                .collect(),
            succeeded: result.moved.len(),
            failed: result.skipped.len(),
            skipped: blocked_count,
            freed_bytes,
        };
        let _ = store::append_history(&dir, record);
        if let Ok(mut session) = sink_state.session.lock() {
            session.index_invalid = session.root.is_some();
        }
        Ok::<_, String>((result, freed_bytes))
    })
    .await
    .map_err(|error| error.to_string())?;

    match outcome {
        Ok((result, freed_bytes)) => {
            let outcome = if result.skipped.is_empty() {
                "completed"
            } else if result.moved.is_empty() {
                "failed"
            } else {
                "partial"
            };
            guard.finish(CleanupOutcome {
                token,
                kind: "large",
                outcome,
                moved: result.moved.len(),
                failed: result.skipped.len(),
                freed_bytes,
                message: None,
            });
            Ok(result)
        }
        Err(error) => {
            guard.finish(CleanupOutcome {
                token,
                kind: "large",
                outcome: "failed",
                moved: 0,
                failed: 0,
                freed_bytes: 0,
                message: Some(error.clone()),
            });
            Err(error)
        }
    }
}

fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

#[tauri::command]
fn custom_dirs(app: AppHandle) -> Result<Vec<String>, String> {
    Ok(store::load_custom_dirs(&data_dir(&app)?))
}

#[tauri::command]
fn add_custom_dir(app: AppHandle, path: String) -> Result<Vec<String>, String> {
    let home = home(&app)?;
    let dir = data_dir(&app)?;
    let target = PathBuf::from(&path);
    if !target.is_absolute() {
        return Err("请选择绝对路径".into());
    }
    let meta = std::fs::symlink_metadata(&target).map_err(|_| "目录不存在".to_string())?;
    if !meta.is_dir() {
        return Err("只能添加目录".into());
    }
    scan::guard::check(&home, &target).map_err(|reject| reject.reason())?;
    let mut dirs = store::load_custom_dirs(&dir);
    if !dirs.iter().any(|item| item == &path) {
        dirs.push(path);
        store::save_custom_dirs(&dir, &dirs)?;
    }
    Ok(dirs)
}

#[tauri::command]
fn remove_custom_dir(app: AppHandle, path: String) -> Result<Vec<String>, String> {
    let dir = data_dir(&app)?;
    let mut dirs = store::load_custom_dirs(&dir);
    dirs.retain(|item| item != &path);
    store::save_custom_dirs(&dir, &dirs)?;
    Ok(dirs)
}

#[tauri::command]
async fn open_trash(app: AppHandle, window: WebviewWindow) -> Result<(), String> {
    if !cfg!(target_os = "macos") || window.label() != "main" {
        return Err("仅支持从 macOS 主窗口打开废纸篓".into());
    }
    let path = home(&app)?.join(".Trash");
    tauri::async_runtime::spawn_blocking(move || {
        let status = Command::new("/usr/bin/open")
            .arg(path)
            .status()
            .map_err(|error| error.to_string())?;
        if !status.success() {
            return Err("无法打开废纸篓，请在 Finder 中打开".into());
        }
        Ok(())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
fn has_native_tools() -> bool {
    cfg!(target_os = "macos")
}

#[tauri::command]
fn has_capture_tools() -> bool {
    cfg!(any(target_os = "macos", windows))
}

#[tauri::command]
fn set_app_theme(app: AppHandle, preference: &str, dark: bool) -> Result<(), String> {
    let theme = match preference {
        "system" => None,
        "light" => Some(tauri::Theme::Light),
        "dark" => Some(tauri::Theme::Dark),
        _ => return Err("不支持的主题".into()),
    };
    app.set_theme(theme);
    status::set_brand_theme(&app, dark)
}

macro_rules! handler {
    ($($module:ident::$command:ident),* $(,)?) => {
        tauri::generate_handler![
            device_hub::hub_get_snapshot,
            device_hub::hub_start_service,
            device_hub::hub_stop_service,
            device_hub::hub_networks,
            device_hub::hub_open_share,
            device_hub::hub_share_control,
            device_hub::hub_offer_files,
            has_native_tools,
            has_capture_tools,
            set_app_theme,
            scan_folder,
            scan_progress,
            scan_children,
            scan_large_files,
            scan_type_breakdown,
            scan_options,
            scan_related_caches,
            cancel_scan,
            reveal,
            trash_cache,
            trash_caches,
            cleanup_catalog,
            plan_cleanup,
            start_cleanup,
            cleanup_progress,
            cleanup_history,
            plan_large_files,
            delete_large_files,
            custom_dirs,
            add_custom_dir,
            remove_custom_dir,
            open_trash,
            status::system_status,
            status::open_main,
            status::open_dashboard,
            status::weather::search_weather_cities,
            status::weather::weather_forecast,
            $($module::$command),*
        ]
    };
}

fn main() {
    let builder = tauri::Builder::default()
        .manage(AppState::default())
        .manage(device_hub::Lifecycle::default())
        .manage(Arc::new(Mutex::new(status::Sampler::default())))
        .setup(|app| {
            status::setup(app.handle())?;
            #[cfg(any(target_os = "macos", windows))]
            capture::setup(app.handle());
            Ok(())
        })
        .on_window_event(|window, event| {
            status::window_event(window, event);
            #[cfg(any(target_os = "macos", windows))]
            capture::drop_pin(window, event);
        })
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init());

    #[cfg(any(target_os = "macos", windows))]
    let builder = builder
        .manage(capture::CaptureState::default())
        .invoke_handler(handler![
            capture::open_capture,
            capture::capture_screen,
            capture::start_capture_overlay,
            capture::take_capture_overlay,
            capture::close_capture_overlay,
            capture::edit_capture_overlay,
            capture::set_capture_overlay_region,
            capture::take_capture_scroll_region,
            capture::capture_display_size,
            capture::capture_shortcut,
            capture::take_capture,
            capture::recognize_capture,
            capture::copy_capture,
            capture::copy_recognized_text,
            capture::save_capture,
            capture::pin_capture,
            capture::take_pin
        ]);

    builder
        .run(tauri::generate_context!())
        .expect("DeskPulse could not start");
}
