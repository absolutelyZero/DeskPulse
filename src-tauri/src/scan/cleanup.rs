use super::{cache_in_use, validates, Entry};
use serde::Serialize;
use std::{collections::HashSet, path::Path};

#[derive(Serialize)]
pub struct BatchResult {
    moved: Vec<String>,
    skipped: Vec<Skipped>,
}

#[derive(Serialize)]
struct Skipped {
    path: String,
    reason: String,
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
    move_to_trash(path)?;
    rows.remove(index);
    Ok(())
}

pub fn move_batch(
    home: &Path,
    rows: &mut Vec<Entry>,
    paths: Vec<String>,
    running: &str,
    mut move_to_trash: impl FnMut(&str) -> Result<(), String>,
) -> BatchResult {
    let mut seen = HashSet::new();
    let mut result = BatchResult {
        moved: Vec::new(),
        skipped: Vec::new(),
    };
    for path in &paths {
        if !seen.insert(path) {
            continue;
        }
        match move_cache(home, rows, path, running, &mut move_to_trash) {
            Ok(()) => result.moved.push(path.clone()),
            Err(reason) => result.skipped.push(Skipped {
                path: path.clone(),
                reason,
            }),
        }
    }
    result
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::scan::{caches, CleanupEligibility};
    use std::{fs, os::unix::fs::symlink, sync::atomic::AtomicBool};

    #[test]
    fn bulk_cleanup_rechecks_scope_identity_and_app_state() {
        let temp = tempfile::tempdir().unwrap();
        let home = fs::canonicalize(temp.path()).unwrap();
        let chrome = home.join("Library/Caches/Google/Chrome/Default/Cache");
        let vs_code = home.join("Library/Application Support/Code/GPUCache");
        let cursor = home.join("Library/Application Support/Cursor/GPUCache");
        let discord = home.join("Library/Application Support/discord/GPUCache");
        let npm = home.join(".npm/_cacache");
        let personal = home.join("Documents");
        for path in [&chrome, &vs_code, &cursor, &discord, &npm, &personal] {
            fs::create_dir_all(path).unwrap();
            fs::write(path.join("fixture"), b"data").unwrap();
        }
        symlink(&personal, discord.join("link")).unwrap();
        let mut report = caches(&home, &AtomicBool::new(false), "com.google.Chrome.helper");
        let eligibility = |path: &Path| {
            report
                .rows
                .iter()
                .find(|entry| Path::new(&entry.path) == path)
                .unwrap()
                .cleanup
        };
        assert!(matches!(
            eligibility(&chrome),
            Some(CleanupEligibility::Running)
        ));
        assert!(matches!(
            eligibility(&npm),
            Some(CleanupEligibility::Review)
        ));
        assert!(matches!(
            eligibility(&vs_code),
            Some(CleanupEligibility::Recommended)
        ));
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
        let paths = [&vs_code, &vs_code, &chrome, &cursor, &discord, &personal]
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
        assert_eq!(result.skipped.len(), 4);
        assert_eq!(report.rows.len(), 4);
        assert_eq!(fs::read(personal.join("fixture")).unwrap(), b"data");
    }
}
