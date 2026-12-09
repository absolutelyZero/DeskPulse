use std::collections::HashSet;
use std::fs;

#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
#[cfg(windows)]
use std::os::windows::fs::MetadataExt;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::Serialize;

mod cache_rules;
pub mod cleanup;

use cache_rules::{candidates, APPS};

/// 进度上报的最小间隔，避免遍历时把 IPC 打满。
pub const PROGRESS_INTERVAL: Duration = Duration::from_millis(200);

#[derive(Clone, Serialize)]
pub struct ScanProgress {
    pub token: u64,
    pub directories: u64,
    pub files: u64,
    pub bytes: u64,
    pub current: String,
    pub elapsed_ms: u64,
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

    /// 遍历结束后强制上报一次，让调用方拿到精确的终态计数。
    pub fn flush(&mut self) {
        if let Some(sink) = self.sink {
            self.last_emit = Instant::now();
            sink(self.snapshot());
        }
    }
}

#[derive(Default)]
struct Usage {
    bytes: u64,
    skipped: u64,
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
        match fs::read_dir(directory) {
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

#[derive(Clone, Serialize)]
pub struct Entry {
    pub path: String,
    pub title: String,
    pub bytes: String,
    pub skipped: u64,
    pub directory: bool,
    #[serde(skip)]
    pub identity: String,
    #[serde(skip)]
    cache_relative: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cleanup: Option<CleanupEligibility>,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CleanupEligibility {
    Recommended,
    Review,
    Running,
}

#[derive(Clone, Serialize)]
pub struct Scan {
    pub path: String,
    pub rows: Vec<Entry>,
    pub skipped: u64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cache_apps: Vec<CacheApp>,
}

#[derive(Clone, Serialize)]
pub struct CacheApp {
    name: &'static str,
    candidates: usize,
}

fn row(path: &Path, title: &str, usage: Usage, identity: String, directory: bool) -> Entry {
    Entry {
        path: path.to_string_lossy().into_owned(),
        title: title.to_owned(),
        bytes: usage.bytes.to_string(),
        skipped: usage.skipped,
        directory,
        identity,
        cache_relative: None,
        app: None,
        cleanup: None,
    }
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
    let meta = fs::symlink_metadata(root)?;
    if !meta.is_dir() || is_reparse_point(&meta) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "请选择实际目录",
        ));
    }
    let mut rows = Vec::new();
    let mut seen = HashSet::new();
    let mut skipped = 0;
    for entry in fs::read_dir(root)? {
        if cancelled.load(Ordering::Relaxed) {
            break;
        }
        let Ok(entry) = entry else {
            skipped += 1;
            continue;
        };
        let Ok(title) = entry.file_name().into_string() else {
            skipped += 1;
            continue;
        };
        let path = entry.path();
        let directory = fs::symlink_metadata(&path).ok().filter(|child| {
            child.is_dir() && !is_reparse_point(child) && device(child) == device(&meta)
        });
        let id = directory
            .as_ref()
            .map(directory_identity)
            .unwrap_or_default();
        let usage = walk(&path, device(&meta), &mut seen, cancelled, tracker);
        rows.push((
            usage.bytes,
            row(&path, &title, usage, id, directory.is_some()),
        ));
    }
    tracker.flush();
    rows.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.title.cmp(&b.1.title)));
    Ok(Scan {
        path: root.to_string_lossy().into_owned(),
        rows: rows.into_iter().map(|item| item.1).collect(),
        skipped,
        cache_apps: Vec::new(),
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
        .and_then(|(root, _)| fs::read_dir(root).ok())
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect()
}

#[cfg(test)]
pub fn caches(home: &Path, cancelled: &AtomicBool, running: &str) -> Scan {
    scan_caches(home, cancelled, running, None)
}

pub fn caches_reported(
    home: &Path,
    cancelled: &AtomicBool,
    running: &str,
    tracker: &mut Tracker,
) -> Scan {
    scan_caches_reported(home, cancelled, running, None, tracker)
}

pub fn related_caches(
    home: &Path,
    selected: &Entry,
    cancelled: &AtomicBool,
    running: &str,
) -> Result<Scan, String> {
    let mut tracker = Tracker::idle();
    related_caches_reported(home, selected, cancelled, running, &mut tracker)
}

pub fn related_caches_reported(
    home: &Path,
    selected: &Entry,
    cancelled: &AtomicBool,
    running: &str,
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
        tracker,
    ))
}

#[cfg(test)]
fn scan_caches(home: &Path, cancelled: &AtomicBool, running: &str, scope: Option<&Path>) -> Scan {
    let mut tracker = Tracker::idle();
    scan_caches_reported(home, cancelled, running, scope, &mut tracker)
}

fn scan_caches_reported(
    home: &Path,
    cancelled: &AtomicBool,
    running: &str,
    scope: Option<&Path>,
    tracker: &mut Tracker,
) -> Scan {
    let mut rows = Vec::new();
    let mut cache_apps = Vec::new();
    let mut seen = HashSet::new();
    let mut skipped = 0;
    for rule in APPS {
        if cancelled.load(Ordering::Relaxed) {
            break;
        }
        let mut count = 0;
        let in_use = cache_rules::is_running(rule.name, running);
        for candidate in candidates(rule, |root| profiles(home, root)) {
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
            let usage = walk(
                &path,
                device(&meta),
                &mut HashSet::new(),
                cancelled,
                tracker,
            );
            skipped += usage.skipped;
            let mut entry = row(&path, candidate.kind, usage, identity(&meta), true);
            entry.app = Some(rule.name);
            entry.cache_relative = Some(candidate.relative);
            entry.cleanup = Some(if in_use {
                CleanupEligibility::Running
            } else if candidate.review_only {
                CleanupEligibility::Review
            } else {
                CleanupEligibility::Recommended
            });
            rows.push(entry);
            count += 1;
        }
        cache_apps.push(CacheApp {
            name: rule.name,
            candidates: count,
        });
    }
    tracker.flush();
    rows.sort_by(|a, b| a.app.cmp(&b.app).then_with(|| a.path.cmp(&b.path)));
    Scan {
        path: scope.unwrap_or(home).to_string_lossy().into_owned(),
        rows,
        skipped,
        cache_apps,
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
        .is_some_and(|app| cache_rules::is_running(app, running))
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::sync::Arc;

    #[test]
    fn related_cache_scan_limits_preview_and_cleanup_to_the_selected_directory() {
        let temp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(temp.path()).unwrap();
        let chrome = root.join("Library/Caches/Google/Chrome");
        let default = chrome.join("Default");
        let cache = default.join("Cache");
        let prefix_sibling = chrome.join("Default Extra/Cache");
        let other_profile = chrome.join("Profile 1/Cache");
        let site_data = default.join("IndexedDB");
        let nested = cache.join("objects");
        let link = chrome.join("Linked");
        for path in [&prefix_sibling, &other_profile, &site_data, &nested] {
            fs::create_dir_all(path).unwrap();
            fs::write(path.join("data"), b"fixture").unwrap();
        }
        symlink(&default, &link).unwrap();
        let cancelled = AtomicBool::new(false);
        let scan = disk(&chrome, &cancelled).unwrap();
        let selected = scan.rows.iter().find(|row| row.title == "Default").unwrap();
        let linked = scan.rows.iter().find(|row| row.title == "Linked").unwrap();
        let nested_scan = disk(&cache, &cancelled).unwrap();
        let nested_row = nested_scan.rows.first().unwrap();
        assert!(related_caches(&root, linked, &cancelled, "").is_err());
        assert!(related_caches(&root, nested_row, &cancelled, "")
            .unwrap()
            .rows
            .is_empty());

        let mut report = related_caches(&root, selected, &cancelled, "").unwrap();
        assert_eq!(report.rows.len(), 1);
        assert_eq!(Path::new(&report.rows[0].path), cache);
        let paths = [&other_profile, &prefix_sibling, &site_data, &cache]
            .map(|path| path.to_str().unwrap().to_owned())
            .to_vec();
        let mut moved = Vec::new();
        cleanup::move_batch(&root, &mut report.rows, paths, "", |path| {
            moved.push(path.to_owned());
            Ok(())
        });
        assert_eq!(moved, [cache.to_str().unwrap()]);
        fs::rename(&default, default.with_extension("old")).unwrap();
        fs::create_dir(&default).unwrap();
        assert!(related_caches(&root, selected, &cancelled, "").is_err());
    }

    #[test]
    fn scans_all_app_rules_without_including_local_user_data() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        for app in APPS {
            let candidate = candidates(app, |_| Vec::new()).remove(0);
            let path = root.join(candidate.relative);
            fs::create_dir_all(&path).unwrap();
            fs::write(path.join("cache"), b"fixture").unwrap();
        }
        let chrome = root.join("Library/Caches/Google/Chrome/Profile 12");
        let firefox = root.join("Library/Caches/Firefox/Profiles/unusual.default-release");
        let denied_profile = root.join("Library/Caches/Google/Chrome/Unknown");
        let stateful = [
            chrome.join("IndexedDB"),
            firefox.join("storage"),
            denied_profile.join("Cache"),
            root.join("Library/Application Support/Slack/Session Storage"),
            root.join("Library/Containers/com.docker.docker/Data/vms/0/data"),
            root.join("Library/Containers/com.tencent.xinWeChat/Data/Documents"),
            root.join(".ollama/models"),
            root.join(".cache/lm-studio/models"),
            root.join(".grokbot"),
        ];
        for path in &stateful {
            fs::create_dir_all(path).unwrap();
            fs::write(path.join("keep"), b"personal data").unwrap();
        }
        for path in [chrome.join("Cache"), firefox.join("cache2")] {
            fs::create_dir_all(path).unwrap();
        }
        let linked_profile = root.join("Library/Caches/Google/Chrome/Profile 9");
        symlink(&denied_profile, &linked_profile).unwrap();

        let cancelled = AtomicBool::new(false);
        let report = caches(root, &cancelled, "");
        assert_eq!(report.cache_apps.len(), 34);
        assert!(report.cache_apps.iter().all(|app| app.candidates > 0));
        assert_eq!(report.rows.len(), 36);
        assert!(report.rows.iter().all(|entry| validates(root, entry)));
        assert!(report.rows.iter().all(|entry| {
            let path = Path::new(&entry.path);
            !stateful
                .iter()
                .any(|protected| path.starts_with(protected) || protected.starts_with(path))
                && !path.starts_with(&linked_profile)
        }));
    }

    #[test]
    fn scans_fixture_and_rejects_stale_cache_identity() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let sample = root.join("sample");
        let cache = root.join("Library/Developer/Xcode/DerivedData");
        fs::create_dir_all(&sample).unwrap();
        fs::create_dir_all(&cache).unwrap();
        fs::write(sample.join("payload"), b"12345").unwrap();
        fs::write(cache.join("payload"), b"abc").unwrap();
        fs::create_dir(root.join(".npm")).unwrap();
        symlink(&sample, root.join(".npm/_cacache")).unwrap();

        let cancelled = AtomicBool::new(false);
        let report = disk(root, &cancelled).unwrap();
        let row = report
            .rows
            .iter()
            .find(|row| row.title == "sample")
            .unwrap();
        assert_eq!(row.bytes, "5");
        assert!(row.directory);

        let report = caches(root, &cancelled, "");
        assert_eq!(report.cache_apps.len(), 34);
        assert_eq!(report.rows.len(), 1);
        let entry = &report.rows[0];
        assert_eq!(entry.bytes, "3");
        assert!(validates(root, entry));
        fs::rename(&cache, cache.with_extension("old")).unwrap();
        fs::create_dir(&cache).unwrap();
        assert!(!validates(root, entry));

        cancelled.store(true, Ordering::Relaxed);
        assert!(disk(root, &cancelled).unwrap().rows.is_empty());
    }

    #[test]
    fn reported_scan_counts_directories_and_files_and_flushes_a_final_snapshot() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let nested = root.join("a/b");
        fs::create_dir_all(&nested).unwrap();
        fs::write(root.join("a/file1"), b"12345").unwrap();
        fs::write(nested.join("file2"), b"123").unwrap();
        fs::write(root.join("c.txt"), b"12").unwrap();

        let payloads = std::cell::RefCell::new(Vec::new());
        let sink = |payload: ScanProgress| payloads.borrow_mut().push(payload);
        let cancelled = AtomicBool::new(false);
        let mut tracker = Tracker::new(7, Some(&sink));
        let report = disk_reported(root, &cancelled, &mut tracker).unwrap();

        let payloads = payloads.into_inner();
        // flush 保证至少有一帧，且最后一帧就是终态计数。
        let last = payloads.last().unwrap();
        assert_eq!(last.token, 7);
        assert_eq!(last.directories, 2);
        assert_eq!(last.files, 3);
        assert_eq!(last.bytes, 10);
        assert_eq!(
            report
                .rows
                .iter()
                .map(|row| row.bytes.parse::<u64>().unwrap())
                .sum::<u64>(),
            10
        );
        assert!(payloads.iter().all(|payload| payload.token == 7));
    }

    /// 真实个人目录的进度回归：默认忽略，需要时用 `cargo test -- --ignored` 手动跑。
    #[test]
    #[ignore]
    fn reports_progress_on_the_real_home_directory() {
        let home = std::env::var_os("HOME").expect("需要 HOME");
        let payloads = std::sync::Mutex::new(Vec::new());
        let sink = |payload: ScanProgress| payloads.lock().unwrap().push(payload);
        let cancelled = Arc::new(AtomicBool::new(false));
        let stopper = cancelled.clone();
        // 20 秒后置取消，避免在超大目录上跑满整轮。
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(20));
            stopper.store(true, Ordering::Relaxed);
        });
        let mut tracker = Tracker::new(1, Some(&sink));
        let _ = disk_reported(Path::new(&home), &cancelled, &mut tracker);

        let payloads = payloads.into_inner().unwrap();
        assert!(payloads.len() >= 2, "进度帧数太少: {}", payloads.len());
        assert!(payloads
            .windows(2)
            .all(|pair| pair[0].directories <= pair[1].directories));
        let last = payloads.last().unwrap();
        assert!(last.directories > 0);
        assert!(last.elapsed_ms > 0);
        println!(
            "帧数 {} · 最后 {} 个目录 / {} 个文件 / {} 字节",
            payloads.len(),
            last.directories,
            last.files,
            last.bytes
        );
    }
}
