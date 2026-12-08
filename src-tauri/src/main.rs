#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(any(target_os = "macos", windows))]
mod capture;
mod device_hub;
mod scan;
mod status;

use scan::{Entry, Scan};
use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};
use tauri::{AppHandle, Manager, State, WebviewWindow};

#[derive(Default)]
struct Session {
    active: bool,
    caches: bool,
    rows: Vec<Entry>,
    related_rows: Vec<Entry>,
}

#[derive(Clone, Default)]
struct AppState {
    session: Arc<Mutex<Session>>,
    cancelled: Arc<AtomicBool>,
}

fn home(app: &AppHandle) -> Result<PathBuf, String> {
    app.path().home_dir().map_err(|error| error.to_string())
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
    {
        let mut session = state.session.lock().map_err(|error| error.to_string())?;
        if session.active {
            return Err("已有扫描正在运行".into());
        }
        state.cancelled.store(false, Ordering::Relaxed);
        *session = Session {
            active: true,
            caches,
            ..Session::default()
        };
    }
    tauri::async_runtime::spawn_blocking(move || {
        let result = if caches {
            scan::running_bundle_ids()
                .map(|running| scan::caches(&root, &state.cancelled, &running))
        } else {
            scan::disk(&root, &state.cancelled).map_err(|error| error.to_string())
        };
        let mut session = state.session.lock().map_err(|error| error.to_string())?;
        session.active = false;
        if state.cancelled.load(Ordering::Relaxed) {
            return Err("扫描已取消".into());
        }
        let result = result?;
        session.rows = result.rows.clone();
        Ok(result)
    })
    .await
    .map_err(|error| error.to_string())?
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
        if session.active || session.caches {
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
        selected
    };
    tauri::async_runtime::spawn_blocking(move || {
        let result = scan::running_bundle_ids()
            .and_then(|running| scan::related_caches(&home, &selected, &state.cancelled, &running));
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
    if !session.rows.iter().any(|entry| entry.path == path) {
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
        if session.active || !session.caches {
            return Err("请先扫描应用缓存".into());
        }
        let running = scan::running_bundle_ids()?;
        scan::cleanup::move_cache(&home, &mut session.rows, &path, &running, |path| {
            trash::delete(path).map_err(|error| error.to_string())
        })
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
        if session.active || (!session.caches && session.related_rows.is_empty()) {
            return Err("请先扫描应用缓存".into());
        }
        let running = scan::running_bundle_ids()?;
        let rows = if session.caches {
            &mut session.rows
        } else {
            &mut session.related_rows
        };
        Ok(scan::cleanup::move_batch(
            &home,
            rows,
            paths,
            &running,
            |path| trash::delete(path).map_err(|error| error.to_string()),
        ))
    })
    .await
    .map_err(|error| error.to_string())?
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
            scan_related_caches,
            cancel_scan,
            reveal,
            trash_cache,
            trash_caches,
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
