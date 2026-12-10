use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// 清理历史文件的结构版本。版本不识别时不覆盖原文件。
pub const HISTORY_VERSION: u32 = 1;
/// 只保留最近若干条记录，避免历史文件无限增长。
pub const HISTORY_LIMIT: usize = 50;

const HISTORY_FILE: &str = "cleanup-history.json";
const CUSTOM_FILE: &str = "custom-dirs.json";

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct CleanupItem {
    pub path: String,
    pub size: u64,
    pub risk: String,
    #[serde(default)]
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct CleanupRecord {
    /// Unix 毫秒时间戳。
    pub finished_at: u64,
    pub items: Vec<CleanupItem>,
    pub succeeded: usize,
    pub failed: usize,
    pub skipped: usize,
    pub freed_bytes: u64,
}

#[derive(Serialize, Deserialize, Default)]
struct HistoryFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    entries: Vec<CleanupRecord>,
}

#[derive(Serialize, Deserialize, Default)]
struct CustomFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    dirs: Vec<String>,
}

fn path_in(dir: &Path, name: &str) -> PathBuf {
    dir.join(name)
}

/// 写临时文件再 rename，保证读到的永远是完整 JSON。
fn write_atomic(path: &Path, body: &str) -> Result<(), String> {
    let temp = path.with_extension("tmp");
    fs::write(&temp, body).map_err(|error| error.to_string())?;
    fs::rename(&temp, path).map_err(|error| error.to_string())
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Option<T> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

/// 读取历史。文件缺失、解析失败或版本不识别时返回空列表。
pub fn load_history(dir: &Path) -> Vec<CleanupRecord> {
    let Some(file) = read_json::<HistoryFile>(&path_in(dir, HISTORY_FILE)) else {
        return Vec::new();
    };
    if file.version != HISTORY_VERSION {
        return Vec::new();
    }
    file.entries
}

/// 追加一条历史并裁剪到上限。已有文件版本不识别时拒绝写入，避免覆盖用户数据。
pub fn append_history(dir: &Path, record: CleanupRecord) -> Result<(), String> {
    let path = path_in(dir, HISTORY_FILE);
    if path.exists() {
        let parsed = read_json::<HistoryFile>(&path);
        match parsed {
            Some(file) if file.version != HISTORY_VERSION => {
                return Err("清理历史版本不识别，已停止写入".into())
            }
            None => return Err("清理历史文件已损坏，已停止写入".into()),
            Some(_) => {}
        }
    }
    let mut entries = load_history(dir);
    entries.push(record);
    if entries.len() > HISTORY_LIMIT {
        let drop = entries.len() - HISTORY_LIMIT;
        entries.drain(0..drop);
    }
    let file = HistoryFile {
        version: HISTORY_VERSION,
        entries,
    };
    let body = serde_json::to_string_pretty(&file).map_err(|error| error.to_string())?;
    write_atomic(&path, &body)
}

pub fn load_custom_dirs(dir: &Path) -> Vec<String> {
    let Some(file) = read_json::<CustomFile>(&path_in(dir, CUSTOM_FILE)) else {
        return Vec::new();
    };
    if file.version != HISTORY_VERSION {
        return Vec::new();
    }
    file.dirs
}

pub fn save_custom_dirs(dir: &Path, dirs: &[String]) -> Result<(), String> {
    let file = CustomFile {
        version: HISTORY_VERSION,
        dirs: dirs.to_vec(),
    };
    let body = serde_json::to_string_pretty(&file).map_err(|error| error.to_string())?;
    write_atomic(&path_in(dir, CUSTOM_FILE), &body)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn record(at: u64, path: &str) -> CleanupRecord {
        CleanupRecord {
            finished_at: at,
            items: vec![CleanupItem {
                path: path.to_owned(),
                size: 1024,
                risk: "safe".into(),
                ok: true,
                reason: None,
            }],
            succeeded: 1,
            failed: 0,
            skipped: 0,
            freed_bytes: 1024,
        }
    }

    #[test]
    fn history_round_trips_and_keeps_the_newest_entries() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        assert!(load_history(dir).is_empty());
        for index in 0..(HISTORY_LIMIT + 3) {
            append_history(dir, record(index as u64, "/tmp/item")).unwrap();
        }
        let history = load_history(dir);
        assert_eq!(history.len(), HISTORY_LIMIT);
        assert_eq!(
            history.last().unwrap().finished_at,
            (HISTORY_LIMIT + 2) as u64
        );
        assert_eq!(history.first().unwrap().finished_at, 3);
    }

    #[test]
    fn corrupt_history_is_empty_and_never_overwritten() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let path = path_in(dir, HISTORY_FILE);
        fs::write(&path, b"not json").unwrap();
        assert!(load_history(dir).is_empty());
        assert!(append_history(dir, record(1, "/tmp/item")).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"not json");

        fs::write(&path, br#"{"version":99,"entries":[]}"#).unwrap();
        assert!(load_history(dir).is_empty());
        assert!(append_history(dir, record(2, "/tmp/item")).is_err());
    }

    #[test]
    fn custom_dirs_persist() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        assert!(load_custom_dirs(dir).is_empty());
        save_custom_dirs(dir, &["/tmp/a".to_string()]).unwrap();
        assert_eq!(load_custom_dirs(dir), ["/tmp/a"]);
    }
}
