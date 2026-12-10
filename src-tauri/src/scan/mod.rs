use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, HashMap, HashSet};
use std::fs;

#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
#[cfg(windows)]
use std::os::windows::fs::MetadataExt;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::Serialize;

pub mod cache_rules;
pub mod cleanup;
pub mod guard;

use cache_rules::{candidates, rule_candidates, RiskLevel, RuleGroup, RuleMeta, APPS, RULES};

/// 进度上报的最小间隔，避免遍历时把 IPC 打满。
pub const PROGRESS_INTERVAL: Duration = Duration::from_millis(200);

/// 索引里保留明细的深度预算。超出预算的节点只记大小，首次下钻时再补全。
pub const INDEX_DEPTH_BUDGET: usize = 2;
/// 大文件列表保留的条数上限。
pub const LARGE_FILE_LIMIT: usize = 200;
/// 大文件默认阈值：100 MB。
pub const LARGE_FILE_THRESHOLD: u64 = 100 * 1024 * 1024;
/// 扫描时进入候选堆的文件条数上限：放宽到阈值的四分之一，切换阈值时不必重扫。
pub const LARGE_FILE_KEPT: u64 = 25 * 1024 * 1024;
/// 界面提供的四档阈值。
pub const LARGE_FILE_THRESHOLDS: [u64; 4] = [
    50 * 1024 * 1024,
    100 * 1024 * 1024,
    500 * 1024 * 1024,
    1024 * 1024 * 1024,
];
/// 回涨判定阈值：当前大小必须同时超过它和上次记录。
pub const REAPPEAR_THRESHOLD: u64 = 50 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Debug)]
#[serde(rename_all = "snake_case")]
pub enum ScanPhase {
    Walking,
    Aggregating,
}

#[derive(Clone, Serialize)]
pub struct ScanProgress {
    pub token: u64,
    pub directories: u64,
    pub files: u64,
    pub bytes: u64,
    pub current: String,
    pub elapsed_ms: u64,
    pub phase: ScanPhase,
}

pub type Sink<'a> = &'a dyn Fn(ScanProgress);

/// 遍历过程中的计数器与节流上报器。sink 为空时只计数不回调，供不需要进度的调用方使用。
pub struct Tracker<'a> {
    token: u64,
    started: Instant,
    last_emit: Instant,
    directories: u64,
    files: u64,
    bytes: u64,
    current: String,
    phase: ScanPhase,
    sink: Option<Sink<'a>>,
}

impl<'a> Tracker<'a> {
    pub fn new(token: u64, sink: Option<Sink<'a>>) -> Self {
        let now = Instant::now();
        Self {
            token,
            started: now,
            last_emit: now,
            directories: 0,
            files: 0,
            bytes: 0,
            current: String::new(),
            phase: ScanPhase::Walking,
            sink,
        }
    }

    pub fn idle() -> Self {
        Self::new(0, None)
    }

    fn snapshot(&self) -> ScanProgress {
        ScanProgress {
            token: self.token,
            directories: self.directories,
            files: self.files,
            bytes: self.bytes,
            current: self.current.clone(),
            elapsed_ms: self.started.elapsed().as_millis() as u64,
            phase: self.phase,
        }
    }

    fn count_directory(&mut self, path: &Path) {
        self.directories = self.directories.saturating_add(1);
        self.tick(path);
    }

    fn count_file(&mut self, path: &Path, bytes: u64) {
        self.files = self.files.saturating_add(1);
        self.bytes = self.bytes.saturating_add(bytes);
        self.tick(path);
    }

    fn tick(&mut self, path: &Path) {
        let Some(sink) = self.sink else {
            return;
        };
        if self.last_emit.elapsed() < PROGRESS_INTERVAL {
            return;
        }
        self.last_emit = Instant::now();
        self.current = path.to_string_lossy().into_owned();
        sink(self.snapshot());
    }

    /// 遍历结束、进入结果整理阶段。
    pub fn aggregate(&mut self) {
        self.phase = ScanPhase::Aggregating;
        self.flush();
    }

    /// 遍历结束后强制上报一次，让调用方拿到精确的终态计数。
    pub fn flush(&mut self) {
        if let Some(sink) = self.sink {
            self.last_emit = Instant::now();
            sink(self.snapshot());
        }
    }

    /// 已遍历的文件数。下钻读索引时用它确认没有触发新的遍历。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn scanned_files(&self) -> u64 {
        self.files
    }
}

#[derive(Default, Clone, Copy)]
struct Usage {
    bytes: u64,
    skipped: u64,
}

/// 打开目录的超时时间。macOS 上被 TCC 保护的目录（例如某些 App 容器里的 Data 目录）
/// 会让 open(2) 永久阻塞，同步读目录会把整次扫描卡死，只能放到独立线程里等。
const READ_DIR_TIMEOUT: Duration = Duration::from_secs(5);

/// 打开目录失败的原因：真正的 IO 错误，或者等不到返回。
#[derive(Debug)]
enum DirError {
    Io(std::io::Error),
    TimedOut,
}

impl DirError {
    fn message(self) -> String {
        match self {
            Self::Io(error) => error.to_string(),
            Self::TimedOut => "打开目录超时，可能被系统保护".into(),
        }
    }

    fn into_io(self) -> std::io::Error {
        match self {
            Self::Io(error) => error,
            Self::TimedOut => {
                std::io::Error::new(std::io::ErrorKind::TimedOut, "打开目录超时，可能被系统保护")
            }
        }
    }
}

type DirJob = (
    PathBuf,
    std::sync::mpsc::Sender<Result<fs::ReadDir, std::io::Error>>,
);

/// 执行阻塞 open 的常驻工作线程池。正常情况下一个目录只多一次线程间投递，
/// 不额外创建线程；只有真的超时了才丢下那个卡住的线程并补一个新的。
struct DirPool {
    idle: std::sync::Mutex<Vec<std::sync::mpsc::Sender<DirJob>>>,
}

const DIR_WORKERS: usize = 8;

impl DirPool {
    fn global() -> &'static DirPool {
        static POOL: std::sync::OnceLock<DirPool> = std::sync::OnceLock::new();
        POOL.get_or_init(|| DirPool {
            idle: std::sync::Mutex::new(Vec::new()),
        })
    }

    fn spawn_worker() -> std::sync::mpsc::Sender<DirJob> {
        let (sender, receiver) = std::sync::mpsc::channel::<DirJob>();
        let worker = std::thread::Builder::new()
            .stack_size(128 * 1024)
            .spawn(move || {
                while let Ok((path, reply)) = receiver.recv() {
                    let _ = reply.send(fs::read_dir(&path));
                }
            });
        if worker.is_err() {
            // 线程起不来就退化成同步打开，至少不会因此扫不了。
            return sender;
        }
        sender
    }

    fn take(&self) -> std::sync::mpsc::Sender<DirJob> {
        if let Ok(mut idle) = self.idle.lock() {
            if let Some(sender) = idle.pop() {
                return sender;
            }
        }
        Self::spawn_worker()
    }

    fn give_back(&self, sender: std::sync::mpsc::Sender<DirJob>) {
        if let Ok(mut idle) = self.idle.lock() {
            if idle.len() < DIR_WORKERS {
                idle.push(sender);
                return;
            }
        }
        // 池子满了就让这个线程收到断开信号后自行退出。
    }
}

/// 带超时地打开目录：被系统保护的目录会让 open(2) 永久阻塞，
/// 同步读会把整次扫描卡死，所以放进工作线程里等，超时就当这个目录读不了。
fn open_dir(path: &Path) -> Result<fs::ReadDir, DirError> {
    let pool = DirPool::global();
    let sender = pool.take();
    let (reply, answer) = std::sync::mpsc::channel();
    if sender.send((path.to_path_buf(), reply)).is_err() {
        return fs::read_dir(path).map_err(DirError::Io);
    }
    match answer.recv_timeout(READ_DIR_TIMEOUT) {
        Ok(Ok(entries)) => {
            pool.give_back(sender);
            Ok(entries)
        }
        Ok(Err(error)) => {
            pool.give_back(sender);
            Err(DirError::Io(error))
        }
        // 超时：那个线程还卡在 open 上收不回来，丢弃它的发送端，不再复用。
        Err(_) => Err(DirError::TimedOut),
    }
}

#[cfg(unix)]
fn device(meta: &fs::Metadata) -> u64 {
    meta.dev()
}

#[cfg(windows)]
fn device(_meta: &fs::Metadata) -> u64 {
    0
}

#[cfg(windows)]
fn is_reparse_point(meta: &fs::Metadata) -> bool {
    // Junctions and mount points are reparse points even if reported as directories.
    meta.file_attributes() & 0x400 != 0
}

#[cfg(unix)]
fn is_reparse_point(_meta: &fs::Metadata) -> bool {
    false
}

/// 节点完整性。合并时取更严重的一档。
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Completeness {
    Complete,
    DepthTruncated,
    PermissionDenied,
    ReadError,
}

impl Completeness {
    fn severity(self) -> u8 {
        match self {
            Completeness::Complete => 0,
            Completeness::DepthTruncated => 1,
            Completeness::PermissionDenied => 2,
            Completeness::ReadError => 3,
        }
    }

    fn worse(self, other: Completeness) -> Completeness {
        if other.severity() > self.severity() {
            other
        } else {
            self
        }
    }

    pub fn is_complete(self) -> bool {
        matches!(self, Completeness::Complete)
    }
}

/// 目录索引节点。children 为 None 表示明细未保留（超出深度预算或尚未补全）。
#[derive(Clone, Serialize, Debug)]
pub struct IndexNode {
    pub path: String,
    pub title: String,
    pub size: u64,
    pub direct_children: usize,
    pub skipped: u64,
    pub completeness: Completeness,
    pub directory: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub children: Option<Vec<IndexNode>>,
}

#[derive(Clone, Serialize, Debug)]
pub struct LargeFile {
    pub path: String,
    pub size: u64,
    pub parent: String,
}

impl PartialEq for LargeFile {
    fn eq(&self, other: &Self) -> bool {
        self.size == other.size
    }
}
impl Eq for LargeFile {}
impl PartialOrd for LargeFile {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for LargeFile {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.size.cmp(&other.size)
    }
}

/// 类型构成：七类字节数与占比。
#[derive(Clone, Serialize, Debug)]
pub struct TypeShare {
    pub category: &'static str,
    pub bytes: u64,
    pub share: f64,
}

pub const TYPE_CATEGORIES: [&str; 7] = [
    "应用与安装包",
    "文档",
    "图片",
    "音视频",
    "开发产物",
    "缓存",
    "其他",
];

fn category_of(name: &str) -> &'static str {
    let extension = name
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .unwrap_or_default();
    match extension.as_str() {
        "app" | "dmg" | "pkg" | "mpkg" | "zip" | "rar" | "7z" | "tar" | "gz" | "xz" | "iso" => {
            "应用与安装包"
        }
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "pages" | "numbers" | "key"
        | "txt" | "md" | "rtf" | "epub" | "csv" | "json" | "yaml" | "yml" | "toml" => "文档",
        "jpg" | "jpeg" | "png" | "gif" | "heic" | "heif" | "webp" | "tiff" | "tif" | "bmp"
        | "svg" | "raw" | "dng" | "psd" | "ai" | "sketch" | "fig" => "图片",
        "mp4" | "mov" | "m4v" | "avi" | "mkv" | "webm" | "mp3" | "m4a" | "wav" | "flac" | "aac"
        | "ogg" => "音视频",
        "o" | "a" | "so" | "dylib" | "dll" | "rlib" | "rmeta" | "class" | "jar" | "pyc"
        | "wasm" | "map" | "swiftmodule" | "pdb" | "ilk" | "gcda" | "gcno" => "开发产物",
        "tmp" | "temp" | "cache" | "log" | "lock" | "partial" | "crdownload" | "download" => "缓存",
        _ => "其他",
    }
}

/// 递归统计一个目录的总大小，供缓存清理与子扫描补全使用。
fn walk(
    path: &Path,
    root_device: u64,
    seen: &mut HashSet<(u64, u64)>,
    cancelled: &AtomicBool,
    tracker: &mut Tracker,
) -> Usage {
    let mut usage = Usage::default();
    let mut directories = Vec::new();
    count_entry(
        path.to_path_buf(),
        root_device,
        seen,
        &mut directories,
        &mut usage,
        tracker,
    );
    while let Some(directory) = directories.pop() {
        if cancelled.load(Ordering::Relaxed) {
            break;
        }
        match open_dir(&directory) {
            Ok(entries) => {
                for entry in entries {
                    if cancelled.load(Ordering::Relaxed) {
                        break;
                    }
                    match entry {
                        Ok(entry) => count_entry(
                            entry.path(),
                            root_device,
                            seen,
                            &mut directories,
                            &mut usage,
                            tracker,
                        ),
                        Err(_) => usage.skipped += 1,
                    }
                }
            }
            Err(_) => usage.skipped += 1,
        }
    }
    usage
}

fn count_entry(
    path: PathBuf,
    root_device: u64,
    seen: &mut HashSet<(u64, u64)>,
    directories: &mut Vec<PathBuf>,
    usage: &mut Usage,
    tracker: &mut Tracker,
) {
    match fs::symlink_metadata(&path) {
        Ok(meta) if device(&meta) == root_device && meta.is_dir() && !is_reparse_point(&meta) => {
            tracker.count_directory(&path);
            directories.push(path)
        }
        Ok(meta) if device(&meta) == root_device && meta.is_file() && !is_reparse_point(&meta) => {
            #[cfg(windows)]
            let _ = seen;
            #[cfg(windows)]
            let added = meta.len();
            #[cfg(unix)]
            let added = if meta.nlink() <= 1 || seen.insert((meta.dev(), meta.ino())) {
                meta.len()
            } else {
                0
            };
            usage.bytes = usage.bytes.saturating_add(added);
            tracker.count_file(&path, added);
        }
        _ => usage.skipped += 1,
    }
}

/// 索引构建过程中顺带收集的大文件与类型构成。
struct Collected {
    large: BinaryHeap<Reverse<LargeFile>>,
    types: BTreeMap<&'static str, u64>,
}

impl Collected {
    fn new() -> Self {
        Self {
            large: BinaryHeap::new(),
            types: BTreeMap::new(),
        }
    }

    fn add(&mut self, path: &Path, parent: &Path, name: &str, size: u64) {
        if size >= LARGE_FILE_KEPT {
            self.large.push(Reverse(LargeFile {
                path: path.to_string_lossy().into_owned(),
                size,
                parent: parent.to_string_lossy().into_owned(),
            }));
            if self.large.len() > LARGE_FILE_LIMIT {
                self.large.pop();
            }
        }
        *self.types.entry(category_of(name)).or_default() += size;
    }

    fn finish(self) -> (Vec<LargeFile>, Vec<(&'static str, u64)>) {
        let mut files: Vec<LargeFile> = self.large.into_iter().map(|item| item.0).collect();
        files.sort_by(|left, right| {
            right
                .size
                .cmp(&left.size)
                .then_with(|| left.path.cmp(&right.path))
        });
        (files, self.types.into_iter().collect())
    }
}

fn title_of(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

fn node_for(path: &Path, depth: usize, directory: bool) -> IndexNode {
    let kept = directory && depth < INDEX_DEPTH_BUDGET;
    IndexNode {
        path: path.to_string_lossy().into_owned(),
        title: title_of(path),
        size: 0,
        direct_children: 0,
        skipped: 0,
        completeness: if directory && !kept {
            Completeness::DepthTruncated
        } else {
            Completeness::Complete
        },
        directory,
        children: if kept { Some(Vec::new()) } else { None },
    }
}

struct Frame {
    node: IndexNode,
    pending: fs::ReadDir,
    depth: usize,
    device: u64,
}

/// 构建整棵索引：遍历覆盖全树，只按深度预算决定是否保留子项明细。
fn build_index(
    root: &Path,
    cancelled: &AtomicBool,
    tracker: &mut Tracker,
    collected: &mut Collected,
) -> std::io::Result<IndexNode> {
    let meta = fs::symlink_metadata(root)?;
    if !meta.is_dir() || is_reparse_point(&meta) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "请选择实际目录",
        ));
    }
    let root_device = device(&meta);
    let mut seen = HashSet::new();
    let mut stack = vec![Frame {
        node: node_for(root, 0, true),
        pending: open_dir(root).map_err(DirError::into_io)?,
        depth: 0,
        device: root_device,
    }];
    while !stack.is_empty() {
        if cancelled.load(Ordering::Relaxed) {
            break;
        }
        let mut descend: Option<(PathBuf, usize)> = None;
        let mut finished = false;
        {
            let frame = stack.last_mut().expect("栈非空");
            match frame.pending.next() {
                None => finished = true,
                Some(Err(_)) => {
                    frame.node.skipped += 1;
                    frame.node.completeness =
                        frame.node.completeness.worse(Completeness::ReadError);
                }
                Some(Ok(entry)) => {
                    let path = entry.path();
                    let name = entry.file_name().to_string_lossy().into_owned();
                    match fs::symlink_metadata(&path) {
                        Ok(child) if child.is_dir() && device(&child) == frame.device => {
                            if is_reparse_point(&child) {
                                frame.node.skipped += 1;
                                frame.node.completeness = frame
                                    .node
                                    .completeness
                                    .worse(Completeness::PermissionDenied);
                            } else {
                                frame.node.direct_children += 1;
                                // 深度预算只决定是否保留明细；遍历始终覆盖全树，否则父级大小会偏小。
                                descend = Some((path, frame.depth + 1));
                            }
                        }
                        Ok(child) if child.is_file() && device(&child) == frame.device => {
                            #[cfg(windows)]
                            let added = child.len();
                            #[cfg(unix)]
                            let added =
                                if child.nlink() <= 1 || seen.insert((child.dev(), child.ino())) {
                                    child.len()
                                } else {
                                    0
                                };
                            frame.node.direct_children += 1;
                            frame.node.size = frame.node.size.saturating_add(added);
                            collected.add(&path, Path::new(&frame.node.path), &name, added);
                            tracker.count_file(&path, added);
                            if let Some(children) = &mut frame.node.children {
                                let mut leaf = node_for(&path, frame.depth + 1, false);
                                leaf.size = added;
                                children.push(leaf);
                            }
                        }
                        _ => {
                            frame.node.skipped += 1;
                            frame.node.completeness = frame
                                .node
                                .completeness
                                .worse(Completeness::PermissionDenied);
                        }
                    }
                }
            }
        }
        if let Some((path, depth)) = descend {
            match open_dir(&path) {
                Ok(pending) => {
                    tracker.count_directory(&path);
                    stack.push(Frame {
                        node: node_for(&path, depth, true),
                        pending,
                        depth,
                        device: root_device,
                    });
                }
                Err(_) => {
                    let frame = stack.last_mut().expect("栈非空");
                    frame.node.skipped += 1;
                    frame.node.completeness = frame
                        .node
                        .completeness
                        .worse(Completeness::PermissionDenied);
                    // 打不开的目录仍然留在索引里，让用户看得见它没被统计进去。
                    if let Some(children) = &mut frame.node.children {
                        let mut leaf = node_for(&path, depth, true);
                        leaf.completeness = Completeness::PermissionDenied;
                        children.push(leaf);
                    }
                }
            }
            continue;
        }
        if finished {
            let frame = stack.pop().expect("栈非空");
            match stack.last_mut() {
                Some(parent) => {
                    parent.node.size = parent.node.size.saturating_add(frame.node.size);
                    parent.node.skipped += frame.node.skipped;
                    parent.node.completeness =
                        parent.node.completeness.worse(frame.node.completeness);
                    if let Some(children) = &mut parent.node.children {
                        children.push(frame.node);
                    }
                }
                None => return Ok(frame.node),
            }
        }
    }
    // 取消：返回已经建好的部分，并标记为不完整，调用方不会把它当成完整结果。
    let mut node = stack
        .into_iter()
        .next()
        .map(|frame| frame.node)
        .unwrap_or_else(|| node_for(root, 0, true));
    node.completeness = node.completeness.worse(Completeness::ReadError);
    Ok(node)
}

impl IndexNode {
    pub fn find(&self, path: &str) -> Option<&IndexNode> {
        if self.path == path {
            return Some(self);
        }
        for child in self.children.as_deref().unwrap_or_default() {
            if let Some(found) = child.find(path) {
                return Some(found);
            }
        }
        None
    }

    pub fn find_mut(&mut self, path: &str) -> Option<&mut IndexNode> {
        if self.path == path {
            return Some(self);
        }
        let children = self.children.as_mut()?;
        for child in children.iter_mut() {
            if let Some(found) = child.find_mut(path) {
                return Some(found);
            }
        }
        None
    }

    pub fn count(&self) -> usize {
        1 + self
            .children
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(IndexNode::count)
            .sum::<usize>()
    }

    /// 索引在堆上实际占用的字节数：节点本身、路径与标题字符串、子项向量。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn footprint(&self) -> usize {
        let children = self.children.as_deref().unwrap_or_default();
        let own = std::mem::size_of::<IndexNode>() + self.path.len() + self.title.len();
        own + children.len() * std::mem::size_of::<IndexNode>()
            + children.iter().map(IndexNode::footprint).sum::<usize>()
    }
}

/// 补全一个未保留明细的节点：遍历它的直接子项并递归统计每个子目录的大小。
/// 取消时已获得的子项仍然保留在节点上，节点保持未完成状态。
pub fn expand(node: &mut IndexNode, cancelled: &AtomicBool) -> Result<(), String> {
    // 被取消的补全会留下部分子项但仍标记为 DepthTruncated，这种节点要允许重新补全。
    if node.children.is_some() && node.completeness != Completeness::DepthTruncated {
        return Ok(());
    }
    let path = PathBuf::from(&node.path);
    let meta = fs::symlink_metadata(&path).map_err(|error| error.to_string())?;
    if !meta.is_dir() {
        node.children = Some(Vec::new());
        return Ok(());
    }
    let root_device = device(&meta);
    let entries = open_dir(&path).map_err(DirError::message)?;
    let mut children = Vec::new();
    let mut skipped = 0;
    let mut completeness = Completeness::Complete;
    for entry in entries {
        if cancelled.load(Ordering::Relaxed) {
            node.children = Some(children);
            return Err("扫描已取消".into());
        }
        let Ok(entry) = entry else {
            skipped += 1;
            completeness = completeness.worse(Completeness::ReadError);
            continue;
        };
        let child_path = entry.path();
        match fs::symlink_metadata(&child_path) {
            Ok(child) if child.is_dir() && device(&child) == root_device => {
                let usage = walk(
                    &child_path,
                    root_device,
                    &mut HashSet::new(),
                    cancelled,
                    &mut Tracker::idle(),
                );
                let mut leaf = node_for(&child_path, INDEX_DEPTH_BUDGET, true);
                leaf.size = usage.bytes;
                leaf.skipped = usage.skipped;
                leaf.completeness = if usage.skipped > 0 {
                    Completeness::PermissionDenied
                } else {
                    Completeness::DepthTruncated
                };
                children.push(leaf);
            }
            Ok(child) if child.is_file() => {
                let mut leaf = node_for(&child_path, INDEX_DEPTH_BUDGET, false);
                leaf.size = child.len();
                children.push(leaf);
            }
            _ => {
                skipped += 1;
                completeness = completeness.worse(Completeness::PermissionDenied);
            }
        }
    }
    node.children = Some(children);
    node.skipped += skipped;
    node.completeness = completeness;
    Ok(())
}

#[derive(Clone, Serialize)]
pub struct Entry {
    pub path: String,
    pub title: String,
    pub bytes: String,
    pub skipped: u64,
    pub directory: bool,
    pub completeness: Completeness,
    #[serde(skip)]
    pub identity: String,
    #[serde(skip)]
    cache_relative: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<RuleGroup>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cleanup: Option<CleanupEligibility>,
}

/// 清理资格：风险、恢复说明、不可清理原因与回涨信息。
#[derive(Clone, Serialize)]
pub struct CleanupEligibility {
    pub risk: RiskLevel,
    pub recovery: &'static str,
    pub blocked: Option<String>,
    pub reappeared: bool,
    pub last_size: Option<u64>,
}

#[derive(Clone, Serialize)]
pub struct Scan {
    pub path: String,
    pub rows: Vec<Entry>,
    pub skipped: u64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cache_apps: Vec<CacheApp>,
    #[serde(skip)]
    pub root: Option<IndexNode>,
    #[serde(skip)]
    pub large_files: Vec<LargeFile>,
    #[serde(skip)]
    pub types: Vec<(&'static str, u64)>,
}

#[derive(Clone, Serialize)]
pub struct CacheApp {
    name: String,
    candidates: usize,
}

fn row(path: &Path, title: &str, usage: Usage, identity: String, directory: bool) -> Entry {
    Entry {
        path: path.to_string_lossy().into_owned(),
        title: title.to_owned(),
        bytes: usage.bytes.to_string(),
        skipped: usage.skipped,
        directory,
        completeness: if usage.skipped > 0 {
            Completeness::PermissionDenied
        } else {
            Completeness::Complete
        },
        identity,
        cache_relative: None,
        app: None,
        group: None,
        cleanup: None,
    }
}

fn node_row(node: &IndexNode) -> Entry {
    Entry {
        path: node.path.clone(),
        title: node.title.clone(),
        bytes: node.size.to_string(),
        skipped: node.skipped,
        directory: node.directory,
        completeness: node.completeness,
        identity: fs::symlink_metadata(&node.path)
            .map(|meta| directory_identity(&meta))
            .unwrap_or_default(),
        cache_relative: None,
        app: None,
        group: None,
        cleanup: None,
    }
}

/// 把索引节点的子项转成列表行，按大小降序。
pub fn children_rows(node: &IndexNode) -> Vec<Entry> {
    let mut rows: Vec<Entry> = node
        .children
        .as_deref()
        .unwrap_or_default()
        .iter()
        .map(node_row)
        .collect();
    rows.sort_by(|left, right| {
        let left_bytes = left.bytes.parse::<u64>().unwrap_or(0);
        let right_bytes = right.bytes.parse::<u64>().unwrap_or(0);
        right_bytes
            .cmp(&left_bytes)
            .then_with(|| left.title.cmp(&right.title))
    });
    rows
}

#[cfg(test)]
pub fn disk(root: &Path, cancelled: &AtomicBool) -> std::io::Result<Scan> {
    let mut tracker = Tracker::idle();
    disk_reported(root, cancelled, &mut tracker)
}

pub fn disk_reported(
    root: &Path,
    cancelled: &AtomicBool,
    tracker: &mut Tracker,
) -> std::io::Result<Scan> {
    let mut collected = Collected::new();
    let node = build_index(root, cancelled, tracker, &mut collected)?;
    tracker.aggregate();
    let rows = children_rows(&node);
    let skipped = rows.iter().map(|row| row.skipped).sum();
    let (large_files, types) = collected.finish();
    Ok(Scan {
        path: root.to_string_lossy().into_owned(),
        rows,
        skipped,
        cache_apps: Vec::new(),
        root: Some(node),
        large_files,
        types,
    })
}

#[cfg(unix)]
fn directory_identity(meta: &fs::Metadata) -> String {
    format!("{}:{}", meta.dev(), meta.ino())
}

#[cfg(windows)]
fn directory_identity(_: &fs::Metadata) -> String {
    String::new()
}

fn cache_path(home: &Path, relative: &Path) -> Option<(PathBuf, fs::Metadata)> {
    let mut path = fs::canonicalize(home).ok()?;
    if path.parent().is_none() {
        return None;
    }
    let mut meta = fs::symlink_metadata(&path).ok()?;
    let root_device = device(&meta);
    for part in relative.components() {
        let std::path::Component::Normal(part) = part else {
            return None;
        };
        path.push(part);
        meta = fs::symlink_metadata(&path).ok()?;
        if !meta.is_dir() || is_reparse_point(&meta) || device(&meta) != root_device {
            return None;
        }
    }
    Some((path, meta))
}

#[cfg(unix)]
fn identity(meta: &fs::Metadata) -> String {
    format!(
        "{}:{}:{}:{}",
        meta.dev(),
        meta.ino(),
        meta.ctime(),
        meta.ctime_nsec()
    )
}

#[cfg(windows)]
fn identity(_meta: &fs::Metadata) -> String {
    // The Windows build rejects cleanup commands before any cache validation.
    String::new()
}

fn profiles(home: &Path, relative: &Path) -> Vec<String> {
    cache_path(home, relative)
        .and_then(|(root, _)| open_dir(&root).ok())
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect()
}

/// 目录型规则的子项枚举，供 rule_candidates 展开。
fn children_of(home: &Path, relative: &Path) -> Vec<(String, bool)> {
    let Some((root, _)) = cache_path(home, relative) else {
        return Vec::new();
    };
    open_dir(&root)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let is_dir = entry.file_type().ok()?.is_dir();
            Some((name, is_dir))
        })
        .collect()
}

#[cfg(test)]
pub fn caches(home: &Path, cancelled: &AtomicBool, running: &str) -> Scan {
    caches_reported(
        home,
        cancelled,
        running,
        &HashMap::new(),
        &mut Tracker::idle(),
    )
}

pub fn caches_reported(
    home: &Path,
    cancelled: &AtomicBool,
    running: &str,
    last_sizes: &HashMap<String, u64>,
    tracker: &mut Tracker,
) -> Scan {
    scan_caches_reported(home, cancelled, running, None, last_sizes, tracker)
}

pub fn related_caches(
    home: &Path,
    selected: &Entry,
    cancelled: &AtomicBool,
    running: &str,
    last_sizes: &HashMap<String, u64>,
) -> Result<Scan, String> {
    let mut tracker = Tracker::idle();
    related_caches_reported(home, selected, cancelled, running, last_sizes, &mut tracker)
}

pub fn related_caches_reported(
    home: &Path,
    selected: &Entry,
    cancelled: &AtomicBool,
    running: &str,
    last_sizes: &HashMap<String, u64>,
    tracker: &mut Tracker,
) -> Result<Scan, String> {
    let path = Path::new(&selected.path);
    let changed = "所选目录已变化，请重新扫描磁盘";
    let meta = fs::symlink_metadata(path).map_err(|_| changed)?;
    if !selected.directory || !meta.is_dir() || directory_identity(&meta) != selected.identity {
        return Err(changed.into());
    }
    let scope = fs::canonicalize(path).map_err(|_| changed)?;
    let resolved = fs::symlink_metadata(&scope).map_err(|_| changed)?;
    if directory_identity(&resolved) != selected.identity {
        return Err(changed.into());
    }
    Ok(scan_caches_reported(
        home,
        cancelled,
        running,
        Some(&scope),
        last_sizes,
        tracker,
    ))
}

fn reappearance(path: &str, size: u64, last_sizes: &HashMap<String, u64>) -> (bool, Option<u64>) {
    let Some(&last) = last_sizes.get(path) else {
        return (false, None);
    };
    (size > REAPPEAR_THRESHOLD && size > last, Some(last))
}

struct CacheHit<'a> {
    path: &'a Path,
    meta: &'a fs::Metadata,
    relative: PathBuf,
    kind: String,
    app: &'static str,
    meta_rule: RuleMeta,
    risk: RiskLevel,
    in_use: bool,
}

fn cache_entry(
    hit: CacheHit<'_>,
    cancelled: &AtomicBool,
    last_sizes: &HashMap<String, u64>,
    tracker: &mut Tracker,
) -> (Entry, u64) {
    let usage = walk(
        hit.path,
        device(hit.meta),
        &mut HashSet::new(),
        cancelled,
        tracker,
    );
    let (reappeared, last_size) =
        reappearance(&hit.path.to_string_lossy(), usage.bytes, last_sizes);
    let mut entry = row(hit.path, &hit.kind, usage, identity(hit.meta), true);
    entry.app = Some(hit.app.to_owned());
    entry.group = Some(hit.meta_rule.group);
    entry.cache_relative = Some(hit.relative);
    let blocked = if hit.in_use {
        Some("应用正在运行，请退出后重新扫描".to_owned())
    } else if usage.skipped > 0 {
        Some("扫描不完整，请重新扫描".to_owned())
    } else {
        None
    };
    entry.cleanup = Some(CleanupEligibility {
        risk: hit.risk,
        recovery: hit.meta_rule.recovery,
        blocked,
        reappeared,
        last_size,
    });
    (entry, usage.skipped)
}

fn scan_caches_reported(
    home: &Path,
    cancelled: &AtomicBool,
    running: &str,
    scope: Option<&Path>,
    last_sizes: &HashMap<String, u64>,
    tracker: &mut Tracker,
) -> Scan {
    let mut rows = Vec::new();
    let mut cache_apps = Vec::new();
    let mut seen = HashSet::new();
    let mut skipped = 0;

    let mut collect = |app: &'static str,
                       found: Vec<cache_rules::Candidate>,
                       in_use: bool,
                       rows: &mut Vec<Entry>,
                       tracker: &mut Tracker| {
        let mut count = 0;
        for candidate in found {
            if cancelled.load(Ordering::Relaxed) {
                break;
            }
            let Some((path, meta)) = cache_path(home, &candidate.relative) else {
                continue;
            };
            if scope.is_some_and(|scope| !path.starts_with(scope)) {
                continue;
            }
            if !seen.insert(path.clone()) {
                continue;
            }
            let (entry, missed) = cache_entry(
                CacheHit {
                    path: &path,
                    meta: &meta,
                    relative: candidate.relative.clone(),
                    kind: candidate.kind.clone(),
                    app,
                    meta_rule: candidate.meta,
                    risk: candidate.risk,
                    in_use,
                },
                cancelled,
                last_sizes,
                tracker,
            );
            skipped += missed;
            rows.push(entry);
            count += 1;
        }
        count
    };

    for rule in APPS {
        if cancelled.load(Ordering::Relaxed) {
            break;
        }
        let in_use = cache_rules::is_running(rule.meta.name, running);
        let count = collect(
            rule.meta.name,
            candidates(rule, |root| profiles(home, root)),
            in_use,
            &mut rows,
            tracker,
        );
        cache_apps.push(CacheApp {
            name: rule.meta.name.to_owned(),
            candidates: count,
        });
    }
    for rule in RULES {
        if cancelled.load(Ordering::Relaxed) {
            break;
        }
        let in_use = cache_rules::is_running(rule.meta.name, running);
        let count = collect(
            rule.meta.name,
            rule_candidates(rule, |relative| children_of(home, relative)),
            in_use,
            &mut rows,
            tracker,
        );
        if count > 0 {
            cache_apps.push(CacheApp {
                name: rule.meta.name.to_owned(),
                candidates: count,
            });
        }
    }
    tracker.aggregate();
    rows.sort_by(|a, b| a.app.cmp(&b.app).then_with(|| a.path.cmp(&b.path)));
    Scan {
        path: scope.unwrap_or(home).to_string_lossy().into_owned(),
        rows,
        skipped,
        cache_apps,
        root: None,
        large_files: Vec::new(),
        types: Vec::new(),
    }
}

pub fn validates(home: &Path, entry: &Entry) -> bool {
    entry
        .cache_relative
        .as_deref()
        .and_then(|relative| cache_path(home, relative))
        .is_some_and(|(expected, meta)| {
            expected == Path::new(&entry.path) && identity(&meta) == entry.identity
        })
}

pub fn cache_in_use(entry: &Entry, running: &str) -> bool {
    entry
        .app
        .as_deref()
        .is_some_and(|app| cache_rules::is_running(app, running))
}

/// 统计单个目录的当前大小与跳过项数，供自定义目录的计划与执行使用。
pub fn directory_size(path: &Path, cancelled: &AtomicBool) -> (u64, u64) {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return (0, 1);
    };
    if !meta.is_dir() || is_reparse_point(&meta) {
        return (0, 1);
    }
    let usage = walk(
        path,
        device(&meta),
        &mut HashSet::new(),
        cancelled,
        &mut Tracker::idle(),
    );
    (usage.bytes, usage.skipped)
}

/// 按阈值筛选大文件，返回 (命中列表, 超出条数上限而被省略的数量)。
pub fn large_files(files: &[LargeFile], threshold: u64, limit: usize) -> (Vec<LargeFile>, usize) {
    let mut matched: Vec<LargeFile> = files
        .iter()
        .filter(|file| file.size >= threshold)
        .cloned()
        .collect();
    matched.sort_by(|left, right| {
        right
            .size
            .cmp(&left.size)
            .then_with(|| left.path.cmp(&right.path))
    });
    let omitted = matched.len().saturating_sub(limit);
    matched.truncate(limit);
    (matched, omitted)
}

/// 把类型字节数换算成占比：空分类缺席，占比之和恰为 100。
pub fn type_shares(types: &[(&'static str, u64)]) -> Vec<TypeShare> {
    let total: u64 = types.iter().map(|(_, bytes)| *bytes).sum();
    if total == 0 {
        return Vec::new();
    }
    let mut shares: Vec<TypeShare> = types
        .iter()
        .filter(|(_, bytes)| *bytes > 0)
        .map(|(category, bytes)| TypeShare {
            category,
            bytes: *bytes,
            share: (*bytes as f64) * 100.0 / (total as f64),
        })
        .collect();
    shares.sort_by(|left, right| right.bytes.cmp(&left.bytes));
    let rest: f64 = shares.iter().skip(1).map(|item| item.share).sum();
    if let Some(first) = shares.first_mut() {
        first.share = 100.0 - rest;
    }
    shares
}

#[cfg(target_os = "macos")]
pub fn running_bundle_ids() -> Result<String, String> {
    use std::ffi::{c_char, CStr};

    extern "C" {
        fn dl_running_bundle_ids() -> *mut c_char;
        fn dl_free_text(text: *mut c_char);
    }

    // The native function returns a newly allocated C string or null on allocation failure.
    unsafe {
        let ids = dl_running_bundle_ids();
        if ids.is_null() {
            return Err("无法读取正在运行的应用".into());
        }
        let result = CStr::from_ptr(ids).to_string_lossy().into_owned();
        dl_free_text(ids);
        Ok(result)
    }
}

#[cfg(not(target_os = "macos"))]
pub fn running_bundle_ids() -> Result<String, String> {
    Ok(String::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir()
            .join("disklens-scan-".to_owned() + name + "-" + &std::process::id().to_string());
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("创建临时目录");
        fs::canonicalize(&dir).expect("解析临时目录")
    }

    fn write(path: &Path, bytes: usize) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("创建父目录");
        }
        fs::write(path, vec![b'x'; bytes]).expect("写入文件");
    }

    #[test]
    fn index_keeps_two_levels_and_marks_the_third() {
        let root = scratch("depth");
        write(&root.join("a/b/c/deep.bin"), 11);
        write(&root.join("a/top.bin"), 7);
        let scan = disk(&root, &AtomicBool::new(false)).expect("扫描临时目录");
        let node = scan.root.expect("磁盘扫描应建索引");
        assert_eq!(node.size, 18, "根大小等于所有文件字节之和");
        let a = node
            .find(&root.join("a").to_string_lossy())
            .expect("第一层节点");
        assert!(a.children.is_some(), "预算内目录保留子项");
        let b = node
            .find(&root.join("a/b").to_string_lossy())
            .expect("第二层节点");
        assert!(b.children.is_none(), "超出预算的目录不保留明细");
        assert_eq!(b.completeness, Completeness::DepthTruncated);
        assert_eq!(b.size, 11, "即使不保留明细，大小仍覆盖全树");
        assert_eq!(scan.rows.len(), 1, "一级列表仍只有根的直接子项");
    }

    #[test]
    fn expand_fills_a_truncated_node_and_keeps_its_size() {
        let root = scratch("expand");
        write(&root.join("a/b/one.bin"), 5);
        write(&root.join("a/b/two.bin"), 6);
        write(&root.join("a/b/c/three.bin"), 3);
        let mut scan = disk(&root, &AtomicBool::new(false)).expect("扫描临时目录");
        let mut index = scan.root.take().expect("磁盘扫描应建索引");
        let path = root.join("a/b").to_string_lossy().into_owned();
        let size_before = index.find(&path).expect("第二层节点").size;
        assert_eq!(size_before, 14, "父级大小覆盖全部后代");
        let target = index.find_mut(&path).expect("第二层节点");
        expand(target, &AtomicBool::new(false)).expect("补全应成功");
        let node = index.find(&path).expect("第二层节点");
        assert_eq!(node.size, size_before, "补全不改变父级统计");
        let rows = children_rows(node);
        assert_eq!(rows.len(), 3, "补全后能看到三个子项");
        assert_eq!(rows[0].title, "two.bin", "子项按大小降序");
    }

    #[test]
    fn cancelled_expand_keeps_partial_children_and_reports_cancel() {
        let root = scratch("cancel");
        write(&root.join("a/b/one.bin"), 5);
        write(&root.join("a/b/two.bin"), 6);
        let mut scan = disk(&root, &AtomicBool::new(false)).expect("扫描临时目录");
        let mut index = scan.root.take().expect("磁盘扫描应建索引");
        let path = root.join("a/b").to_string_lossy().into_owned();
        let target = index.find_mut(&path).expect("第二层节点");
        let cancelled = AtomicBool::new(true);
        assert!(expand(target, &cancelled).is_err(), "取消时返回错误");
        let node = index.find(&path).expect("第二层节点");
        assert!(node.children.is_some(), "已获得的子项仍保留在索引中");
    }

    #[cfg(unix)]
    #[test]
    fn skipped_entries_mark_the_node_incomplete() {
        let root = scratch("skipped");
        write(&root.join("a/real.bin"), 4);
        std::os::unix::fs::symlink(root.join("a/real.bin"), root.join("a/link.bin"))
            .expect("创建符号链接");
        let scan = disk(&root, &AtomicBool::new(false)).expect("扫描临时目录");
        let node = scan.root.expect("磁盘扫描应建索引");
        assert_eq!(node.size, 4, "符号链接不计入大小");
        assert!(node.skipped >= 1, "跳过的条目要计数");
        assert_ne!(
            node.completeness,
            Completeness::Complete,
            "有跳过项时节点标记为不完整"
        );
    }

    /// 手动验证用：扫描真实主目录，记录索引节点数与估算内存，并确认补全不改变父级统计。
    /// 运行：cargo test --manifest-path src-tauri/Cargo.toml home_scan -- --ignored --nocapture
    #[test]
    #[ignore = "手动验证：真实主目录扫描"]
    fn home_scan_records_index_size_and_expands_without_rescanning() {
        // 默认扫真实主目录；用 DISKLENS_SCAN_ROOT 指定较小的真实目录可以先验证吞吐。
        let Ok(root_path) = std::env::var("DISKLENS_SCAN_ROOT")
            .or_else(|_| std::env::var("HOME"))
            .map(PathBuf::from)
        else {
            return;
        };
        let started = std::time::Instant::now();
        // 真实主目录扫一次要几分钟，边扫边打印进度，方便判断是卡住还是单纯慢。
        let last = std::cell::Cell::new(std::time::Instant::now());
        let sink = |progress: ScanProgress| {
            if last.get().elapsed() < std::time::Duration::from_secs(10) {
                return;
            }
            last.set(std::time::Instant::now());
            println!(
                "已遍历 {} 个目录、{} 个文件、{} 字节，当前 {}",
                progress.directories, progress.files, progress.bytes, progress.current
            );
        };
        let mut tracker = Tracker::new(0, Some(&sink));
        let mut scan =
            disk_reported(&root_path, &AtomicBool::new(false), &mut tracker).expect("扫描主目录");
        let elapsed = started.elapsed();
        let mut index = scan.root.take().expect("磁盘扫描应建索引");
        let nodes = index.count();
        let footprint = index.footprint();
        println!(
            "索引节点 {nodes} 个，实测内存 {footprint} 字节（估算 {} 字节），耗时 {elapsed:?}",
            nodes * 160
        );
        assert!(footprint < 100 * 1024 * 1024, "索引内存应在 100 MB 以内");
        let root_size = index.size;
        // 下钻与返回都读索引，不该触发新的遍历，进度与已用时间也不该变。
        let before = tracker.snapshot();
        let scanned = tracker.scanned_files();
        let first_level: Vec<&IndexNode> = index
            .children
            .as_deref()
            .unwrap_or_default()
            .iter()
            .filter(|child| child.directory)
            .collect();
        let mut drilled = 0;
        let mut second_level = 0;
        for child in &first_level {
            // 进入第一层目录时看到的是第二层条目，全部来自索引。
            second_level += children_rows(child).len();
            drilled += 1;
        }
        assert_eq!(
            tracker.scanned_files(),
            scanned,
            "读索引下钻不应触发新的遍历"
        );
        let after = tracker.snapshot();
        assert_eq!(
            after.directories, before.directories,
            "下钻不应新增目录计数"
        );
        assert_eq!(after.files, before.files, "下钻不应新增文件计数");
        assert_eq!(after.bytes, before.bytes, "下钻不应新增字节计数");
        println!(
            "下钻第一层 {drilled} 个目录、第二层 {second_level} 个条目，未新增遍历（第三层超出预算，需补全）"
        );
        // 只补全少量节点：每次补全都会重新遍历该目录整棵子树，真实主目录上全量补全会跑很久。
        // 预算内的第一层目录已有明细，可补全的是第二层；按大小从小到大挑，避免挑到等于重扫半个磁盘的目录。
        let mut candidates: Vec<&IndexNode> = index
            .children
            .as_deref()
            .unwrap_or_default()
            .iter()
            .flat_map(|child| child.children.as_deref().unwrap_or_default())
            .filter(|child| child.directory && child.children.is_none())
            .collect();
        candidates.sort_by_key(|child| child.size);
        let targets: Vec<String> = candidates
            .iter()
            .take(3)
            .map(|child| child.path.clone())
            .collect();
        let mut expanded = 0;
        for path in targets {
            if let Some(node) = index.find_mut(&path) {
                let before = node.size;
                expand(node, &AtomicBool::new(false)).expect("补全应成功");
                assert_eq!(node.size, before, "补全不改变该目录的大小");
                expanded += 1;
            }
        }
        println!("补全了 {expanded} 个节点");
        assert_eq!(index.size, root_size, "补全不改变父级统计");
    }

    #[test]
    fn a_cancelled_expand_can_be_retried() {
        let root = scratch("retry");
        write(&root.join("a/one.bin"), 5);
        write(&root.join("a/b/two.bin"), 6);
        let scan = disk(&root, &AtomicBool::new(false)).expect("扫描临时目录");
        let mut index = scan.root.expect("磁盘扫描应建索引");
        let target = root.join("a/b").to_string_lossy().into_owned();
        let mut node = index.find_mut(&target).expect("找到 a/b").clone();
        assert!(
            expand(&mut node, &AtomicBool::new(true)).is_err(),
            "取消时补全应报错"
        );
        assert_eq!(
            node.completeness,
            Completeness::DepthTruncated,
            "取消后仍标记为未补全"
        );
        expand(&mut node, &AtomicBool::new(false)).expect("再次补全应成功");
        assert_eq!(children_rows(&node).len(), 1, "重试后拿到完整子项");
    }

    #[test]
    fn reading_children_of_a_budgeted_node_does_not_scan_again() {
        let root = scratch("budgeted");
        write(&root.join("a/one.bin"), 5);
        write(&root.join("a/two.bin"), 6);
        let mut tracker = Tracker::idle();
        let scan =
            disk_reported(&root, &AtomicBool::new(false), &mut tracker).expect("扫描临时目录");
        let node = scan.root.expect("磁盘扫描应建索引");
        let before = tracker.scanned_files();
        let child = node.children.as_deref().expect("预算内目录要保留明细");
        let first = child.first().expect("应有一级子项");
        let rows = children_rows(first);
        assert_eq!(rows.len(), 2, "预算内目录直接读索引就能拿到子项");
        assert_eq!(tracker.scanned_files(), before, "读索引不应触发新的遍历");
    }

    #[test]
    fn opening_a_directory_returns_entries_and_reports_missing_ones() {
        let root = scratch("open-dir");
        write(&root.join("a/one.bin"), 5);
        let entries = open_dir(&root).expect("可读目录应能打开");
        assert_eq!(entries.count(), 1, "应读到 a 这一个子项");
        assert!(
            matches!(open_dir(&root.join("missing")), Err(DirError::Io(_))),
            "不存在的目录按 IO 错误返回"
        );
    }

    #[test]
    fn drilling_three_levels_and_back_never_rescans_the_root() {
        let root = scratch("drill");
        write(&root.join("a/b/c/deep.bin"), 11);
        write(&root.join("a/b/two.bin"), 7);
        write(&root.join("a/one.bin"), 5);
        let mut tracker = Tracker::idle();
        let scan =
            disk_reported(&root, &AtomicBool::new(false), &mut tracker).expect("扫描临时目录");
        let mut index = scan.root.expect("磁盘扫描应建索引");
        let root_size = index.size;
        assert_eq!(root_size, 23, "根大小是全部文件之和");
        let after_scan = tracker.scanned_files();

        // 第一层与第二层都在索引里，下钻只读索引。
        let first = index
            .children
            .as_deref()
            .expect("第一层保留明细")
            .first()
            .expect("应有一级子项")
            .path
            .clone();
        assert_eq!(children_rows(index.find(&first).unwrap()).len(), 2);
        // 第二层（深度 2）已超出预算，第一次下钻补全一次，之后不再遍历。
        let second = root.join("a/b").to_string_lossy().into_owned();
        let mut node = index.find_mut(&second).expect("第二层节点存在").clone();
        assert!(node.children.is_none(), "超出预算的节点没有明细");
        expand(&mut node, &AtomicBool::new(false)).expect("补全第二层");
        assert_eq!(children_rows(&node).len(), 2);
        // 与 scan_children 一致：补全结果合并回同一份索引。
        *index.find_mut(&second).expect("第二层节点存在") = node.clone();
        // 第三层仍在预算外，补全后同样能直接给出子项。
        let third = root.join("a/b/c").to_string_lossy().into_owned();
        let mut deep = index.find_mut(&third).expect("第三层节点存在").clone();
        expand(&mut deep, &AtomicBool::new(false)).expect("补全第三层");
        assert_eq!(children_rows(&deep).len(), 1);

        // 逐层返回：全部读索引，不再触碰磁盘遍历。
        assert_eq!(children_rows(&node).len(), 2, "回到第二层读索引");
        assert_eq!(
            children_rows(index.find(&first).unwrap()).len(),
            2,
            "返回第一层"
        );
        assert_eq!(
            tracker.scanned_files(),
            after_scan,
            "下钻与返回都没有触发新的遍历"
        );
        assert_eq!(index.size, root_size, "补全不改变父级统计");
    }

    #[test]
    fn large_file_list_keeps_the_largest_and_reports_the_rest() {
        let mut files = Vec::new();
        for index in 1..=LARGE_FILE_LIMIT + 50 {
            files.push(LargeFile {
                path: format!("/tmp/big-{index:04}.bin"),
                size: index as u64,
                parent: "/tmp".to_owned(),
            });
        }
        let (listed, omitted) = large_files(&files, 1, LARGE_FILE_LIMIT);
        assert_eq!(listed.len(), LARGE_FILE_LIMIT, "只保留上限条数");
        assert_eq!(omitted, 50, "其余数量要被报告");
        assert_eq!(listed[0].size, (LARGE_FILE_LIMIT + 50) as u64, "按大小降序");
        let smallest_listed = listed.last().expect("非空").size;
        assert!(
            smallest_listed > 50,
            "被丢弃的都不大于列出的最小值，实际最小值 {smallest_listed}"
        );
    }

    #[test]
    fn large_file_threshold_filters_without_rescanning() {
        let files = vec![
            LargeFile {
                path: "/tmp/a".into(),
                size: 60 * 1024 * 1024,
                parent: "/tmp".into(),
            },
            LargeFile {
                path: "/tmp/b".into(),
                size: 600 * 1024 * 1024,
                parent: "/tmp".into(),
            },
        ];
        let (all, omitted) = large_files(&files, 50 * 1024 * 1024, LARGE_FILE_LIMIT);
        assert_eq!(all.len(), 2, "50 MB 档两个都列");
        assert_eq!(omitted, 0);
        let (only_big, _) = large_files(&files, 500 * 1024 * 1024, LARGE_FILE_LIMIT);
        assert_eq!(only_big.len(), 1, "500 MB 档只剩一个");
        assert_eq!(only_big[0].path, "/tmp/b");
        let (capped, omitted) = large_files(&files, 1, 1);
        assert_eq!(capped.len(), 1, "上限生效");
        assert_eq!(omitted, 1, "超出上限的条目数要报告");
        assert_eq!(capped[0].path, "/tmp/b", "保留最大的那个");
    }

    #[test]
    fn type_breakdown_sums_to_one_hundred_and_skips_empty_categories() {
        let types = [("应用与安装包", 10u64), ("文档", 30), ("图片", 60)];
        let shares = type_shares(&types);
        assert_eq!(shares.len(), 3, "空分类不出现在结果中");
        let sum: f64 = shares.iter().map(|share| share.share).sum();
        assert!((sum - 100.0).abs() < 0.001, "占比合计应为 100，实际 {sum}");
        assert_eq!(shares[0].category, "图片", "按大小降序");
    }

    #[test]
    fn reappearance_needs_both_thresholds() {
        let mut last = HashMap::new();
        last.insert("/tmp/grew".to_owned(), 60 * 1024 * 1024u64);
        last.insert("/tmp/small".to_owned(), 1024u64);
        let grew = reappearance("/tmp/grew", 200 * 1024 * 1024, &last);
        assert_eq!(
            grew,
            (true, Some(60 * 1024 * 1024)),
            "超过 50 MB 且比上次大才标记"
        );
        assert_eq!(
            reappearance("/tmp/grew", 40 * 1024 * 1024, &last).0,
            false,
            "不足 50 MB 不标记"
        );
        assert_eq!(
            reappearance("/tmp/grew", 30 * 1024 * 1024, &last).0,
            false,
            "比上次小不标记"
        );
        assert_eq!(
            reappearance("/tmp/small", 1024, &last).0,
            false,
            "没有历史记录不标记"
        );
    }
}
