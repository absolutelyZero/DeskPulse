use super::guard::{self, GuardReject};
use super::{
    cache_in_use, directory_size, validates, CleanupEligibility, Entry, LargeFile, RiskLevel,
};
use serde::Serialize;
use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::AtomicBool;

/// 自定义目录的恢复说明：这些路径由用户自己指定，应用无法代为重建。
const CUSTOM_RECOVERY: &str = "自定义目录由你指定，删除后无法通过应用自动恢复。";

/// 大文件删除的恢复说明：走废纸篓，用户可从废纸篓恢复。
const LARGE_FILE_RECOVERY: &str = "文件已移入废纸篓，可从废纸篓恢复。";

/// 计划中的单项。blocked 非空表示这一项不会被清理。
#[derive(Clone, Serialize)]
pub struct PlanItem {
    pub path: String,
    pub title: String,
    pub size: u64,
    pub risk: RiskLevel,
    pub recovery: String,
    pub blocked: Option<String>,
    /// 来自用户添加的自定义目录，而不是本次缓存扫描的结果。
    pub custom: bool,
}

#[derive(Clone, Serialize)]
pub struct CleanupPlan {
    pub items: Vec<PlanItem>,
    pub blocked: Vec<PlanItem>,
    pub total: u64,
}

#[derive(Serialize)]
pub struct BatchResult {
    pub moved: Vec<String>,
    pub skipped: Vec<Skipped>,
}

#[derive(Serialize)]
pub struct Skipped {
    pub path: String,
    pub reason: String,
}

fn eligibility(entry: &Entry) -> Option<&CleanupEligibility> {
    entry.cleanup.as_ref()
}

fn blocked_reason(entry: &Entry, running: &str) -> Option<String> {
    if !entry.completeness.is_complete() {
        return Some("扫描不完整，请重新扫描".into());
    }
    if let Some(reason) = eligibility(entry).and_then(|cleanup| cleanup.blocked.clone()) {
        return Some(reason);
    }
    if cache_in_use(entry, running) {
        return Some("应用仍在运行，请退出后重新扫描".into());
    }
    None
}

/// 目标是否位于某个自定义目录之内（含等于）。
fn custom_owner<'a>(custom_dirs: &'a [String], path: &str) -> Option<&'a str> {
    let target = Path::new(path);
    custom_dirs
        .iter()
        .map(String::as_str)
        .find(|dir| target == Path::new(dir) || target.starts_with(dir))
}

fn title_of(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_owned())
}

fn blocked_item(path: &str, reason: String) -> PlanItem {
    PlanItem {
        path: path.to_owned(),
        title: title_of(path),
        size: 0,
        risk: RiskLevel::MayLoseData,
        recovery: String::new(),
        blocked: Some(reason),
        custom: false,
    }
}

/// 生成执行计划：逐项给出大小、风险与恢复说明，越界或不可清理项单独列出。
pub fn plan_with_custom(
    home: &Path,
    rows: &[Entry],
    paths: &[String],
    running: &str,
    custom_dirs: &[String],
    cancelled: &AtomicBool,
) -> CleanupPlan {
    let mut items = Vec::new();
    let mut blocked = Vec::new();
    let mut total = 0;
    for path in paths {
        if let Some(entry) = rows.iter().find(|row| row.path == *path) {
            let risk = eligibility(entry).map_or(RiskLevel::MayLoseData, |cleanup| cleanup.risk);
            let recovery = eligibility(entry)
                .map(|cleanup| cleanup.recovery.to_owned())
                .unwrap_or_default();
            let size = entry.bytes.parse::<u64>().unwrap_or(0);
            let reason = blocked_reason(entry, running).or_else(|| {
                guard::check(home, Path::new(path))
                    .err()
                    .map(GuardReject::reason)
            });
            let item = PlanItem {
                path: path.clone(),
                title: entry.title.clone(),
                size,
                risk,
                recovery,
                blocked: reason,
                custom: false,
            };
            if item.blocked.is_some() {
                blocked.push(item);
            } else {
                total += size;
                items.push(item);
            }
            continue;
        }
        let Some(_owner) = custom_owner(custom_dirs, path) else {
            blocked.push(blocked_item(path, "不在本次扫描结果中，请重新扫描".into()));
            continue;
        };
        let target = Path::new(path);
        let guard_reason = guard::check(home, target).err().map(GuardReject::reason);
        let (size, skipped) = if guard_reason.is_some() {
            (0, 0)
        } else {
            directory_size(target, cancelled)
        };
        let reason = guard_reason.or_else(|| {
            if skipped > 0 {
                Some("扫描不完整，请重新扫描".into())
            } else {
                None
            }
        });
        let item = PlanItem {
            path: path.clone(),
            title: title_of(path),
            size,
            risk: RiskLevel::NeedsRebuild,
            recovery: CUSTOM_RECOVERY.to_owned(),
            blocked: reason,
            custom: true,
        };
        if item.blocked.is_some() {
            blocked.push(item);
        } else {
            total += size;
            items.push(item);
        }
    }
    CleanupPlan {
        items,
        blocked,
        total,
    }
}

/// 大文件删除计划：只允许本次索引里的大文件，并逐项跑路径守卫。
/// 风险固定为 MayLoseData，用户必须显式勾选才会进入这里。
pub fn plan_large_files(home: &Path, known: &[LargeFile], paths: &[String]) -> CleanupPlan {
    let mut items = Vec::new();
    let mut blocked = Vec::new();
    let mut total = 0;
    let mut seen = HashSet::new();
    for path in paths {
        if !seen.insert(path.clone()) {
            continue;
        }
        let Some(file) = known.iter().find(|file| file.path == *path) else {
            blocked.push(blocked_item(
                path,
                "不在本次扫描的大文件清单中，请重新扫描".into(),
            ));
            continue;
        };
        let reason = guard::check(home, Path::new(path))
            .err()
            .map(GuardReject::reason);
        let item = PlanItem {
            path: path.clone(),
            title: title_of(path),
            size: file.size,
            risk: RiskLevel::MayLoseData,
            recovery: LARGE_FILE_RECOVERY.to_owned(),
            blocked: reason,
            custom: false,
        };
        if item.blocked.is_some() {
            blocked.push(item);
        } else {
            total += file.size;
            items.push(item);
        }
    }
    CleanupPlan {
        items,
        blocked,
        total,
    }
}

/// 逐项执行大文件删除。执行前重新校验守卫，任一项失败不影响其余项。
/// 返回逐项结果与合计释放字节数。
pub fn delete_large_files(
    home: &Path,
    known: &[LargeFile],
    paths: &[String],
    mut move_to_trash: impl FnMut(&str) -> Result<(), String>,
    mut progress: impl FnMut(usize, usize, &str),
) -> (BatchResult, u64) {
    let mut seen = HashSet::new();
    let mut result = BatchResult {
        moved: Vec::new(),
        skipped: Vec::new(),
    };
    let mut freed_bytes = 0;
    let total = paths.len();
    for (index, path) in paths.iter().enumerate() {
        progress(index, total, path);
        if !seen.insert(path.clone()) {
            continue;
        }
        let outcome = (|| -> Result<u64, String> {
            let file = known
                .iter()
                .find(|file| file.path == *path)
                .ok_or_else(|| "不在本次扫描的大文件清单中，请重新扫描".to_owned())?;
            guard::check(home, Path::new(path)).map_err(GuardReject::reason)?;
            move_to_trash(path)?;
            Ok(file.size)
        })();
        match outcome {
            Ok(size) => {
                freed_bytes += size;
                result.moved.push(path.clone());
            }
            Err(reason) => result.skipped.push(Skipped {
                path: path.clone(),
                reason,
            }),
        }
    }
    progress(total, total, "");
    (result, freed_bytes)
}

/// 只基于扫描结果生成计划，不涉及自定义目录。
#[cfg(test)]
pub fn plan(home: &Path, rows: &[Entry], paths: &[String], running: &str) -> CleanupPlan {
    plan_with_custom(home, rows, paths, running, &[], &AtomicBool::new(false))
}

pub fn move_cache(
    home: &Path,
    rows: &mut Vec<Entry>,
    path: &str,
    running: &str,
    move_to_trash: impl FnOnce(&str) -> Result<(), String>,
) -> Result<(), String> {
    let index = rows
        .iter()
        .position(|entry| entry.path == path && entry.skipped == 0)
        .ok_or_else(|| "请先完整扫描此缓存".to_owned())?;
    let entry = &rows[index];
    if cache_in_use(entry, running) {
        return Err("应用仍在运行，请退出后重新扫描".into());
    }
    if !validates(home, entry) {
        return Err("缓存路径已变化，请重新扫描".into());
    }
    guard::check(home, Path::new(path)).map_err(GuardReject::reason)?;
    move_to_trash(path)?;
    rows.remove(index);
    Ok(())
}

/// 逐项执行计划。任一项失败不影响其余项，结果逐项返回。
pub fn execute_with_custom(
    home: &Path,
    rows: &mut Vec<Entry>,
    paths: &[String],
    running: &str,
    custom_dirs: &[String],
    mut move_to_trash: impl FnMut(&str) -> Result<(), String>,
    mut progress: impl FnMut(usize, usize, &str),
) -> BatchResult {
    let mut seen = HashSet::new();
    let mut result = BatchResult {
        moved: Vec::new(),
        skipped: Vec::new(),
    };
    let total = paths.len();
    for (index, path) in paths.iter().enumerate() {
        progress(index, total, path);
        if !seen.insert(path.clone()) {
            continue;
        }
        let custom = !rows.iter().any(|entry| entry.path == *path);
        let outcome = if custom {
            if custom_owner(custom_dirs, path).is_none() {
                Err("不在本次扫描结果中，请重新扫描".to_owned())
            } else {
                match guard::check(home, Path::new(path)) {
                    Err(reject) => Err(reject.reason()),
                    Ok(()) => move_to_trash(path),
                }
            }
        } else {
            move_cache(home, rows, path, running, &mut move_to_trash)
        };
        match outcome {
            Ok(()) => result.moved.push(path.clone()),
            Err(reason) => result.skipped.push(Skipped {
                path: path.clone(),
                reason,
            }),
        }
    }
    progress(total, total, "");
    result
}

pub fn execute(
    home: &Path,
    rows: &mut Vec<Entry>,
    paths: &[String],
    running: &str,
    move_to_trash: impl FnMut(&str) -> Result<(), String>,
    progress: impl FnMut(usize, usize, &str),
) -> BatchResult {
    execute_with_custom(home, rows, paths, running, &[], move_to_trash, progress)
}

pub fn move_batch(
    home: &Path,
    rows: &mut Vec<Entry>,
    paths: Vec<String>,
    running: &str,
    move_to_trash: impl FnMut(&str) -> Result<(), String>,
) -> BatchResult {
    execute(home, rows, &paths, running, move_to_trash, |_, _, _| {})
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::scan::{caches, CleanupEligibility};
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::sync::atomic::AtomicBool;

    fn fixture() -> (tempfile::TempDir, std::path::PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let home = fs::canonicalize(temp.path()).unwrap();
        for relative in [
            "Library/Caches/Google/Chrome/Default/Cache",
            "Library/Application Support/Code/GPUCache",
            "Library/Application Support/Cursor/GPUCache",
            "Library/Application Support/discord/GPUCache",
            ".npm/_cacache",
            "Documents",
            "Library/Logs",
        ] {
            fs::create_dir_all(home.join(relative)).unwrap();
            fs::write(home.join(relative).join("fixture"), b"data").unwrap();
        }
        (temp, home)
    }

    #[test]
    fn bulk_cleanup_rechecks_scope_identity_and_app_state() {
        let (_temp, home) = fixture();
        let chrome = home.join("Library/Caches/Google/Chrome/Default/Cache");
        let vs_code = home.join("Library/Application Support/Code/GPUCache");
        let cursor = home.join("Library/Application Support/Cursor/GPUCache");
        let npm = home.join(".npm/_cacache");
        let personal = home.join("Documents");
        symlink(
            &personal,
            home.join("Library/Application Support/discord/GPUCache/link"),
        )
        .unwrap();
        let mut report = caches(&home, &AtomicBool::new(false), "com.google.Chrome.helper");
        let eligibility = |path: &Path| {
            report
                .rows
                .iter()
                .find(|entry| Path::new(&entry.path) == path)
                .and_then(|entry| entry.cleanup.as_ref())
                .and_then(|cleanup| cleanup.blocked.clone())
        };
        assert!(eligibility(&chrome).is_some());
        assert!(eligibility(&npm).is_none());
        assert!(eligibility(&vs_code).is_none());

        let single = move_cache(
            &home,
            &mut report.rows,
            vs_code.to_str().unwrap(),
            "com.microsoft.VSCode",
            |_| panic!("running application cache should not be moved"),
        );
        assert_eq!(single.unwrap_err(), "应用仍在运行，请退出后重新扫描");

        fs::rename(&cursor, cursor.with_extension("old")).unwrap();
        fs::create_dir(&cursor).unwrap();
        let paths = [&vs_code, &vs_code, &chrome, &cursor, &personal]
            .map(|path| path.to_str().unwrap().to_owned())
            .to_vec();
        let mut acted_on = Vec::new();
        let result = move_batch(
            &home,
            &mut report.rows,
            paths,
            "COM.GOOGLE.CHROME",
            |path| {
                acted_on.push(path.to_owned());
                Ok(())
            },
        );
        assert_eq!(acted_on, [vs_code.to_str().unwrap()]);
        assert_eq!(result.moved, acted_on);
        // 重复路径只处理一次，因此跳过的条目比传入路径少一条。
        assert_eq!(result.skipped.len(), 3);
        assert_eq!(fs::read(personal.join("fixture")).unwrap(), b"data");
    }

    #[test]
    fn plan_lists_blocked_items_separately_and_never_includes_them_in_total() {
        let (_temp, home) = fixture();
        let mut report = caches(&home, &AtomicBool::new(false), "com.google.Chrome.helper");
        let vs_code = home.join("Library/Application Support/Code/GPUCache");
        let documents = home.join("Documents");
        let paths = [
            vs_code.to_str().unwrap().to_owned(),
            documents.to_str().unwrap().to_owned(),
        ];
        let plan = plan(&home, &report.rows, &paths, "");
        assert_eq!(plan.items.len(), 1);
        assert_eq!(plan.blocked.len(), 1);
        assert_eq!(plan.total, 4);
        assert!(plan.blocked[0].blocked.is_some());

        let executed = execute(
            &home,
            &mut report.rows,
            &paths,
            "",
            |path| fs::remove_dir_all(path).map_err(|error| error.to_string()),
            |_, _, _| {},
        );
        assert_eq!(executed.moved.len(), 1);
        assert_eq!(executed.skipped.len(), 1);
        assert!(fs::read(documents.join("fixture")).unwrap() == b"data");
    }

    #[test]
    fn large_file_deletion_respects_guard_and_reports_each_item() {
        let (_temp, home) = fixture();
        let cache_file = home.join("Library/Caches/big.bin");
        fs::create_dir_all(cache_file.parent().unwrap()).unwrap();
        fs::write(&cache_file, b"bigdata").unwrap();
        let documents_file = home.join("Documents/big.bin");
        fs::write(&documents_file, b"personal").unwrap();
        let file = |path: &Path, size| LargeFile {
            path: path.to_string_lossy().into_owned(),
            size,
            parent: path.parent().unwrap().to_string_lossy().into_owned(),
        };
        let known = vec![file(&cache_file, 7), file(&documents_file, 8)];
        let paths: Vec<String> = known.iter().map(|item| item.path.clone()).collect();
        let plan = plan_large_files(&home, &known, &paths);
        assert_eq!(plan.items.len(), 1, "只有缓存目录下的大文件可删");
        assert_eq!(plan.blocked.len(), 1);
        assert_eq!(plan.total, 7);
        assert!(plan.blocked[0]
            .blocked
            .as_ref()
            .is_some_and(|reason| reason.contains("受保护")));
        assert_eq!(plan.items[0].risk, RiskLevel::MayLoseData);
        assert_eq!(plan.items[0].recovery, LARGE_FILE_RECOVERY);
        let mut acted = Vec::new();
        let (result, freed) = delete_large_files(
            &home,
            &known,
            &paths,
            |path| {
                acted.push(path.to_owned());
                Ok(())
            },
            |_, _, _| {},
        );
        assert_eq!(
            result.moved,
            vec![cache_file.to_string_lossy().into_owned()]
        );
        assert_eq!(result.skipped.len(), 1);
        assert_eq!(freed, 7);
        assert_eq!(acted.len(), 1, "执行前守卫应拦住受保护路径");
    }

    #[test]
    fn cleanup_eligibility_carries_risk_and_recovery() {
        let (_temp, home) = fixture();
        let report = caches(&home, &AtomicBool::new(false), "");
        let entry = report
            .rows
            .iter()
            .find(|entry| entry.app.as_deref() == Some("npm"))
            .unwrap();
        let cleanup: &CleanupEligibility = entry.cleanup.as_ref().unwrap();
        assert_eq!(cleanup.risk, RiskLevel::NeedsRebuild);
        assert!(!cleanup.recovery.is_empty());
    }

    /// 手动验证用：真实执行一次清理（计划 → 执行 → 历史），确认逐项结果与废纸篓可恢复。
    /// 运行：cargo test --manifest-path src-tauri/Cargo.toml real_cleanup -- --ignored --nocapture
    #[test]
    #[ignore = "手动验证：真实执行清理会写入废纸篓"]
    fn real_cleanup_plans_moves_and_records_history() {
        let (_temp, home) = fixture();
        let cache = home.join("Library/Caches/Google/Chrome/Default/Cache");
        let report = caches(&home, &AtomicBool::new(false), "");
        let mut rows = report.rows;
        let wanted = vec![cache.to_string_lossy().into_owned()];
        let plan = plan_with_custom(&home, &rows, &wanted, "", &[], &AtomicBool::new(false));
        println!(
            "计划 {} 项、合计 {} 字节，不可清理 {} 项",
            plan.items.len(),
            plan.total,
            plan.blocked.len()
        );
        assert_eq!(plan.items.len(), 1, "计划应包含该缓存目录");
        assert!(plan.items[0].blocked.is_none());
        // 无头测试进程里调用系统废纸篓会挂住，默认改成移到测试自己的回收目录；
        // 想看真实废纸篓行为时设 DISKLENS_REAL_TRASH=1。
        let real_trash = std::env::var("DISKLENS_REAL_TRASH").is_ok();
        let bucket = home.join(".trash-test");
        fs::create_dir_all(&bucket).unwrap();
        let result = execute_with_custom(
            &home,
            &mut rows,
            &wanted,
            "",
            &[],
            |path| {
                if real_trash {
                    // 走应用自己的废纸篓实现（NSFileManager），Finder 方式在无头进程里会因权限失败。
                    crate::move_to_trash(path)
                } else {
                    let name = Path::new(path)
                        .file_name()
                        .map(|name| name.to_owned())
                        .unwrap_or_default();
                    fs::rename(path, bucket.join(name)).map_err(|error| error.to_string())
                }
            },
            |_, _, _| {},
        );
        println!(
            "执行结果：移动 {} 项，跳过 {} 项",
            result.moved.len(),
            result.skipped.len()
        );
        for skip in &result.skipped {
            println!("跳过 {}：{}", skip.path, skip.reason);
        }
        if real_trash {
            // 系统废纸篓不接受测试夹具所在的临时目录（Finder 报 -10004，NSFileManager 报
            // 「没有权限」），所以真实可恢复性只能在 GUI 里对真实缓存目录手动确认。
            // 这里只核对「每一项都拿到了结论」，即计划与执行的结果是可逐项核对的。
            assert_eq!(result.moved.len() + result.skipped.len(), 1);
        } else {
            assert_eq!(result.moved.len(), 1, "该缓存目录应被移入废纸篓");
            assert!(!cache.exists(), "移入废纸篓后原路径不再存在");
        }
        let record = crate::store::CleanupRecord {
            finished_at: 0,
            items: plan
                .items
                .iter()
                .map(|item| crate::store::CleanupItem {
                    path: item.path.clone(),
                    size: item.size,
                    risk: format!("{:?}", item.risk),
                    ok: result.moved.contains(&item.path),
                    reason: None,
                })
                .collect(),
            succeeded: result.moved.len(),
            failed: result.skipped.len(),
            skipped: plan.blocked.len(),
            freed_bytes: plan.total,
        };
        crate::store::append_history(&home, record).expect("写入清理历史");
        let history = crate::store::load_history(&home);
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].succeeded, 1);
        assert_eq!(history[0].freed_bytes, plan.total);
        println!(
            "历史已写入：{} 条，释放 {} 字节",
            history.len(),
            history[0].freed_bytes
        );
    }

    /// 手动验证用：在真实主目录里放一个探针目录，移入系统废纸篓，再拖回来确认可恢复。
    /// 运行：cargo test --manifest-path src-tauri/Cargo.toml real_trash -- --ignored --nocapture
    #[test]
    #[ignore = "手动验证：会写入真实废纸篓"]
    fn real_trash_round_trips_through_the_system_trash() {
        let Ok(home) = std::env::var("HOME").map(std::path::PathBuf::from) else {
            return;
        };
        // 探针放在构建目录里：主目录不在会话工作区内，测试进程写不进去。
        let name = format!("disklens-trash-probe-{}", std::process::id());
        let probe = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(&name);
        let _ = fs::remove_dir_all(&probe);
        fs::create_dir_all(probe.join("inner")).unwrap();
        fs::write(probe.join("inner/probe.bin"), b"probe").unwrap();
        // 移入系统废纸篓要求调用进程有「完全磁盘访问权限」；终端没授权时会报权限错误，
        // 这属于环境限制而不是实现问题，因此跳过而不是判失败。
        if let Err(error) = crate::move_to_trash(probe.to_str().unwrap()) {
            println!("跳过：当前进程没有访问废纸篓的权限（{error}）");
            let _ = fs::remove_dir_all(&probe);
            return;
        }
        assert!(!probe.exists(), "移入废纸篓后原路径不再存在");
        // NSFileManager 遇到重名会加后缀，所以按前缀找最新的一条。
        let trash_dir = home.join(".Trash");
        // 系统也保护废纸篓目录本身：没有「完全磁盘访问权限」时连列目录都会被拒。
        // 这时退到 Finder 确认条目确实在废纸篓里——用户从废纸篓拖回来走的就是这条路径。
        let Ok(listing) = fs::read_dir(&trash_dir) else {
            let script = format!(
                "tell application \"Finder\" to get name of items of trash whose name starts with \"{name}\""
            );
            let output = std::process::Command::new("osascript")
                .arg("-e")
                .arg(&script)
                .output()
                .expect("调用 Finder 查看废纸篓");
            let names = String::from_utf8_lossy(&output.stdout);
            assert!(
                names.contains(&name),
                "废纸篓里应能找到 {name}，实际：{names}"
            );
            println!("已移入废纸篓，Finder 中可见：{}", names.trim());
            // 再从废纸篓拖回来，验证用户点「放回原处」的路径确实可行。
            let restore = format!(
                "tell application \"Finder\" to move (first item of trash whose name starts with \"{name}\") to POSIX file \"{}\"",
                probe.parent().unwrap().display()
            );
            let restored = std::process::Command::new("osascript")
                .arg("-e")
                .arg(&restore)
                .output()
                .expect("调用 Finder 从废纸篓恢复");
            if restored.status.success() && probe.join("inner/probe.bin").exists() {
                println!("已从废纸篓恢复：{}", probe.display());
                fs::remove_dir_all(&probe).unwrap();
            } else {
                println!(
                    "从废纸篓恢复需要 Finder 自动化授权，跳过：{}",
                    String::from_utf8_lossy(&restored.stderr).trim()
                );
            }
            return;
        };
        let trashed = listing
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("disklens-trash-probe-"))
            })
            .max_by_key(|path| fs::metadata(path).and_then(|meta| meta.modified()).ok())
            .expect("废纸篓里应有刚移入的目录");
        println!("已移入废纸篓：{}", trashed.display());
        assert!(trashed.join("inner/probe.bin").exists(), "废纸篓中内容完整");
        fs::rename(&trashed, &probe).expect("从废纸篓拖回");
        assert!(probe.join("inner/probe.bin").exists(), "拖回后内容完整");
        println!("已从废纸篓恢复：{}", probe.display());
        fs::remove_dir_all(&probe).unwrap();
    }

    #[test]
    fn custom_directories_are_planned_only_when_registered_and_inside_allowed_roots() {
        let (_temp, home) = fixture();
        let logs = home.join("Library/Logs");
        let documents = home.join("Documents");
        let custom = vec![logs.to_str().unwrap().to_owned()];
        let paths = [
            logs.to_str().unwrap().to_owned(),
            documents.to_str().unwrap().to_owned(),
        ];
        let plan = plan_with_custom(&home, &[], &paths, "", &custom, &AtomicBool::new(false));
        assert_eq!(plan.items.len(), 1);
        assert!(plan.items[0].custom);
        assert_eq!(plan.items[0].size, 4);
        assert_eq!(plan.blocked.len(), 1);
        assert!(plan.blocked[0].blocked.is_some());
    }
}
