use std::fs;
use std::path::{Path, PathBuf};

/// 拒绝原因。文案直接面向用户，不再二次加工。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuardReject {
    NotAbsolute,
    OutsideRoot,
    RootItself,
    Protected(&'static str),
    Symlink,
    CrossDevice,
    Unresolvable,
}

impl GuardReject {
    pub fn reason(self) -> String {
        match self {
            GuardReject::NotAbsolute => "路径必须是绝对路径".into(),
            GuardReject::OutsideRoot => "路径不在允许清理的范围内".into(),
            GuardReject::RootItself => "不能清理允许范围的根目录本身".into(),
            GuardReject::Protected(name) => format!("{name} 是受保护路径，不参与清理"),
            GuardReject::Symlink => "符号链接不清理".into(),
            GuardReject::CrossDevice => "目标不在同一个卷上".into(),
            GuardReject::Unresolvable => "路径无法解析，可能已不存在".into(),
        }
    }
}

/// 主目录下必须原样保留的用户数据目录：目标与其任何祖先、子孙都不允许清理。
const PROTECTED_TREES: &[&str] = &[
    "Documents",
    "Desktop",
    "Downloads",
    "Library/Keychains",
    "Library/Mobile Documents",
    "Library/Mail",
    "Library/Messages",
    "Pictures/Photos Library.photoslibrary",
    ".ssh",
];

/// 只允许作为「祖先」存在：清理这些目录会连带删掉受保护数据，因此等于它们也拒绝。
const PROTECTED_ANCESTORS: &[&str] = &["", "Library"];

/// 受保护路径的展示文案，用于在界面上说明哪些位置不会被清理。
pub const PROTECTED_LABELS: &[&str] = &[
    "个人文件夹（主目录本身）",
    "~/Library",
    "~/Documents",
    "~/Desktop",
    "~/Downloads",
    "~/Library/Keychains",
    "~/Library/Mobile Documents（iCloud 云盘）",
    "~/Library/Mail",
    "~/Library/Messages",
    "~/Pictures/Photos Library.photoslibrary",
    "~/.ssh",
];

#[cfg(unix)]
fn device(meta: &fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    meta.dev()
}

#[cfg(windows)]
fn device(_meta: &fs::Metadata) -> u64 {
    0
}

/// 允许根：用户主目录与用户临时目录。返回真实路径。
pub fn allowed_roots(home: &Path) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(real) = fs::canonicalize(home) {
        roots.push(real);
    }
    let temp = std::env::temp_dir();
    if let Ok(real) = fs::canonicalize(&temp) {
        if !roots.contains(&real) {
            roots.push(real);
        }
    }
    roots
}

fn label(relative: &str) -> &'static str {
    match relative {
        "" => "用户主目录",
        "Library" => "~/Library",
        "Documents" => "~/Documents",
        "Desktop" => "~/Desktop",
        "Downloads" => "~/Downloads",
        "Library/Keychains" => "~/Library/Keychains",
        "Library/Mobile Documents" => "iCloud 同步目录",
        "Library/Mail" => "邮件数据",
        "Library/Messages" => "信息数据",
        "Pictures/Photos Library.photoslibrary" => "照片图库",
        ".ssh" => "~/.ssh",
        _ => "受保护目录",
    }
}

/// 校验单个清理目标。计划生成与执行前各调用一次。
pub fn check(home: &Path, target: &Path) -> Result<(), GuardReject> {
    if !target.is_absolute() {
        return Err(GuardReject::NotAbsolute);
    }
    if fs::symlink_metadata(target)
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(false)
    {
        return Err(GuardReject::Symlink);
    }
    let home_real = fs::canonicalize(home).map_err(|_| GuardReject::Unresolvable)?;
    let target_real = fs::canonicalize(target).map_err(|_| GuardReject::Unresolvable)?;
    if target_real == home_real {
        return Err(GuardReject::RootItself);
    }
    let roots = allowed_roots(home);
    let root = roots
        .iter()
        .find(|root| target_real.starts_with(root))
        .ok_or(GuardReject::OutsideRoot)?;
    if target_real == *root {
        return Err(GuardReject::RootItself);
    }
    let target_meta = fs::metadata(&target_real).map_err(|_| GuardReject::Unresolvable)?;
    let root_meta = fs::metadata(root).map_err(|_| GuardReject::Unresolvable)?;
    if device(&target_meta) != device(&root_meta) {
        return Err(GuardReject::CrossDevice);
    }
    for relative in PROTECTED_ANCESTORS {
        let protected = if relative.is_empty() {
            home_real.clone()
        } else {
            home_real.join(relative)
        };
        if target_real == protected || protected.starts_with(&target_real) {
            return Err(GuardReject::Protected(label(relative)));
        }
    }
    for relative in PROTECTED_TREES {
        let protected = home_real.join(relative);
        if target_real == protected
            || target_real.starts_with(&protected)
            || protected.starts_with(&target_real)
        {
            return Err(GuardReject::Protected(label(relative)));
        }
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn fixture() -> (tempfile::TempDir, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let home = fs::canonicalize(temp.path()).unwrap();
        for relative in [
            "Library/Caches/com.example.app",
            "Documents/work",
            "Desktop",
            "Downloads",
            "Library/Keychains",
            "Library/Mobile Documents/com~apple~CloudDocs",
            "Library/Mail",
            "Library/Messages",
            "Pictures/Photos Library.photoslibrary",
            ".ssh",
            "Library/Logs",
        ] {
            fs::create_dir_all(home.join(relative)).unwrap();
        }
        (temp, home)
    }

    #[test]
    fn cache_directories_are_allowed() {
        let (_temp, home) = fixture();
        assert!(check(&home, &home.join("Library/Caches/com.example.app")).is_ok());
        assert!(check(&home, &home.join("Library/Logs")).is_ok());
    }

    #[test]
    fn protected_paths_are_rejected() {
        let (_temp, home) = fixture();
        for relative in [
            "",
            "Library",
            "Documents",
            "Documents/work",
            "Desktop",
            "Downloads",
            "Library/Keychains",
            "Library/Mobile Documents",
            "Library/Mail",
            "Library/Messages",
            "Pictures/Photos Library.photoslibrary",
            ".ssh",
        ] {
            let target = if relative.is_empty() {
                home.clone()
            } else {
                home.join(relative)
            };
            assert!(
                matches!(
                    check(&home, &target),
                    Err(GuardReject::Protected(_) | GuardReject::RootItself)
                ),
                "{relative} 应被拒绝"
            );
        }
    }

    #[test]
    fn outside_roots_and_symlinks_are_rejected() {
        let (_temp, home) = fixture();
        // 系统目录既不在主目录内，也不在用户临时目录内。
        let outside = std::path::Path::new("/usr");
        assert_eq!(check(&home, outside), Err(GuardReject::OutsideRoot));
        assert_eq!(
            check(&home, Path::new("relative/path")),
            Err(GuardReject::NotAbsolute)
        );

        let link = home.join("Library/Caches/linked");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        assert_eq!(check(&home, &link), Err(GuardReject::Symlink));
    }

    #[test]
    fn missing_paths_are_rejected() {
        let (_temp, home) = fixture();
        assert_eq!(
            check(&home, &home.join("Library/Caches/gone")),
            Err(GuardReject::Unresolvable)
        );
    }
}
