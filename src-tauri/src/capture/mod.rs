use std::{
    collections::HashMap,
    fs,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Mutex,
    },
    time::Duration,
};
#[cfg(target_os = "macos")]
use std::{
    ffi::{c_char, c_void, CStr, CString},
    os::unix::ffi::OsStrExt,
    process::Command,
    sync::OnceLock,
};
use tauri::{
    ipc::{InvokeBody, Request, Response},
    AppHandle, Manager, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent,
};
use tauri_plugin_dialog::DialogExt;

const MAX_BYTES: usize = 75 * 1024 * 1024;
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
#[cfg(target_os = "macos")]
static APP: OnceLock<AppHandle> = OnceLock::new();

#[cfg(windows)]
mod windows;

#[cfg(target_os = "macos")]
extern "C" {
    fn dl_recognize_text(bytes: *const u8, length: usize) -> *mut c_char;
    fn dl_free_text(text: *mut c_char);
    fn dl_copy_image(bytes: *const u8, length: usize) -> bool;
    fn dl_copy_text(bytes: *const u8, length: usize) -> bool;
    fn dl_register_capture_hotkey(callback: extern "C" fn()) -> bool;
    fn dl_capture_screen_size(width: *mut u32, height: *mut u32);
    fn dl_prepare_capture_overlay(window: *mut c_void);
    fn dl_write_display_png(path: *const c_char) -> bool;
}

type ImageResult = Result<Vec<u8>, String>;

#[derive(Default)]
pub struct CaptureState {
    busy: AtomicBool,
    shortcut: AtomicBool,
    inbox: Mutex<Option<ImageResult>>,
    overlay: Mutex<Option<Vec<u8>>>,
    restore_editor: AtomicBool,
    overlay_region: Mutex<Option<Region>>,
    scroll_seed: Mutex<Option<Region>>,
    pins: Mutex<HashMap<String, Vec<u8>>>,
    next_pin: AtomicU64,
}

struct CaptureGuard<'a>(&'a AtomicBool);

impl Drop for CaptureGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

fn editor(app: &AppHandle) -> Result<WebviewWindow, String> {
    app.get_webview_window("capture")
        .ok_or_else(|| "截图工作台不可用".into())
}

fn validate_image(bytes: &[u8]) -> Result<(u32, u32), String> {
    if bytes.len() > MAX_BYTES
        || bytes.len() < 24
        || !bytes.starts_with(PNG)
        || &bytes[12..16] != b"IHDR"
    {
        return Err("截图格式有误或图片超过 75 MB".into());
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
    let height = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > 40_000_000 {
        return Err("图片超过 4000 万像素".into());
    }
    Ok((width, height))
}

fn image_from_request(request: &Request<'_>) -> Result<Vec<u8>, String> {
    if let InvokeBody::Raw(bytes) = request.body() {
        validate_image(bytes)?;
        Ok(bytes.clone())
    } else {
        Err("未收到截图数据".into())
    }
}

#[tauri::command]
pub fn open_capture(app: AppHandle) -> Result<(), String> {
    if let Some(status) = app.get_webview_window("status") {
        let _ = status.hide();
    }
    let window = editor(&app)?;
    window
        .show()
        .and_then(|_| window.unminimize())
        .and_then(|_| window.set_focus())
        .map_err(|error| error.to_string())
}

#[derive(Clone, Copy, serde::Deserialize, serde::Serialize)]
pub struct Region {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

#[tauri::command]
pub fn capture_display_size() -> Region {
    #[cfg(windows)]
    return windows::display_size();
    #[cfg(target_os = "macos")]
    {
        let mut region = Region {
            x: 0,
            y: 0,
            width: 0,
            height: 0,
        };
        unsafe {
            dl_capture_screen_size(&mut region.width, &mut region.height);
        }
        region
    }
}

#[cfg(target_os = "macos")]
fn read_screen(mode: &str, delayed: bool, region: Option<Region>) -> ImageResult {
    let directory = tempfile::tempdir().map_err(|error| error.to_string())?;
    let path = directory.path().join("capture.png");
    let mut process = Command::new("/usr/sbin/screencapture");
    process.args(["-x", "-t", "png"]);
    match mode {
        "area" => {
            process.arg("-is");
        }
        "window" => {
            process.arg("-iw");
        }
        "display" => {
            process.args(["-m", "-T", "0"]);
        }
        "fixed" => {
            let region = region.ok_or("请先设置固定截图范围")?;
            let screen = capture_display_size();
            if region.width < 2
                || region.height < 2
                || region.x.saturating_add(region.width) > screen.width
                || region.y.saturating_add(region.height) > screen.height
            {
                return Err("固定范围超出主屏幕，请重新选择".into());
            }
            process.arg(format!(
                "-R{},{},{},{}",
                region.x, region.y, region.width, region.height
            ));
        }
        _ => return Err("不支持的截图方式".into()),
    }
    std::thread::sleep(if delayed {
        Duration::from_secs(3)
    } else {
        Duration::from_millis(250)
    });
    let output = process
        .arg(&path)
        .output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() || !path.is_file() {
        let message = String::from_utf8_lossy(&output.stderr);
        if message.is_empty() && (output.status.success() || mode != "display") {
            return Err("已取消截图".into());
        }
        return Err(
            "截图失败。请在系统设置的屏幕录制权限中允许 桌面脉搏；权限变更后重新启动。".into(),
        );
    }
    read_capture_png(&path)
}

#[cfg(windows)]
fn read_screen(mode: &str, delayed: bool, region: Option<Region>) -> ImageResult {
    windows::read_screen(mode, delayed, region)
}

fn read_capture_png(path: &std::path::Path) -> ImageResult {
    let size = fs::metadata(path).map_err(|error| error.to_string())?.len();
    if size > MAX_BYTES as u64 {
        return Err("截图文件超过 75 MB".into());
    }
    let bytes = fs::read(path).map_err(|error| error.to_string())?;
    validate_image(&bytes)?;
    Ok(bytes)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum OverlayCapture {
    HideEditor,
    PreserveScreen { delayed: bool },
}

impl OverlayCapture {
    fn for_window(label: &str, delayed: bool) -> Result<Self, String> {
        match label {
            "capture" if !delayed => Ok(Self::HideEditor),
            "main" | "status" | "capture" => Ok(Self::PreserveScreen { delayed }),
            _ => Err("此窗口无法开始截图".into()),
        }
    }
}

fn snapshot_overlay(mode: OverlayCapture) -> ImageResult {
    let pause = match mode {
        OverlayCapture::HideEditor => Duration::from_millis(250),
        OverlayCapture::PreserveScreen { delayed: true } => Duration::from_secs(3),
        OverlayCapture::PreserveScreen { delayed: false } => Duration::ZERO,
    };
    if !pause.is_zero() {
        std::thread::sleep(pause);
    }
    #[cfg(target_os = "macos")]
    {
        let directory = tempfile::tempdir().map_err(|error| error.to_string())?;
        let path = directory.path().join("display.png");
        let native_path =
            CString::new(path.as_os_str().as_bytes()).map_err(|error| error.to_string())?;
        if unsafe { dl_write_display_png(native_path.as_ptr()) } {
            return read_capture_png(&path);
        }
    }
    read_screen("display", false, None)
}

async fn run_capture(
    app: &AppHandle,
    mode: String,
    delayed: bool,
    from_editor: bool,
    region: Option<Region>,
) -> ImageResult {
    let state = app.state::<CaptureState>();
    if state.busy.swap(true, Ordering::Acquire) {
        return Err("已有截图正在进行".into());
    }
    let _guard = CaptureGuard(&state.busy);
    let window = editor(app)?;
    let was_visible = window.is_visible().unwrap_or(false);
    window.hide().map_err(|error| error.to_string())?;
    let result = tauri::async_runtime::spawn_blocking(move || read_screen(&mode, delayed, region))
        .await
        .map_err(|error| error.to_string())
        .and_then(|result| result);
    if from_editor || was_visible {
        let _ = open_capture(app.clone());
    }
    result
}

#[tauri::command]
pub async fn capture_screen(
    app: AppHandle,
    mode: String,
    delayed: bool,
    region: Option<Region>,
) -> Result<Response, String> {
    run_capture(&app, mode, delayed, true, region)
        .await
        .map(Response::new)
}

fn overlay_window(app: &AppHandle) -> Result<WebviewWindow, String> {
    app.get_webview_window("capture-overlay")
        .ok_or_else(|| "截图选区不可用".into())
}

fn send_to_editor(
    app: &AppHandle,
    result: ImageResult,
    region: Option<Region>,
) -> Result<(), String> {
    let state = app.state::<CaptureState>();
    *state
        .scroll_seed
        .lock()
        .map_err(|error| error.to_string())? = region;
    let mut inbox = app
        .state::<CaptureState>()
        .inner()
        .inbox
        .lock()
        .map_err(|error| error.to_string())?;
    *inbox = Some(result);
    drop(inbox);
    open_capture(app.clone())?;
    editor(app)?
        .eval("window.dispatchEvent(new Event('disklens-capture-ready'))")
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn start_capture_overlay(
    app: AppHandle,
    window: WebviewWindow,
    delayed: bool,
) -> Result<(), String> {
    let mode = OverlayCapture::for_window(window.label(), delayed)?;
    select_on_screen(app, mode).await
}

async fn select_on_screen(app: AppHandle, mode: OverlayCapture) -> Result<(), String> {
    let window = overlay_window(&app)?;
    if window.is_visible().unwrap_or(false) {
        return window.set_focus().map_err(|error| error.to_string());
    }
    let state = app.state::<CaptureState>();
    if state.busy.swap(true, Ordering::Acquire) {
        return Err("已有截图正在进行".into());
    }
    let _guard = CaptureGuard(&state.busy);
    let editor_window = editor(&app)?;
    let restore = editor_window.is_visible().unwrap_or(false);
    let monitor = window
        .primary_monitor()
        .map_err(|error| error.to_string())?
        .ok_or("无法定位主屏幕")?;
    let hide_editor = || {
        if let Some(status) = app.get_webview_window("status") {
            let _ = status.hide();
        }
        editor_window.hide().map_err(|error| error.to_string())
    };
    let hide_first = mode == OverlayCapture::HideEditor;
    if hide_first {
        hide_editor()?;
    }
    let result = tauri::async_runtime::spawn_blocking(move || snapshot_overlay(mode))
        .await
        .map_err(|error| error.to_string())
        .and_then(|result| result);
    let shown = result.and_then(|bytes| {
        if !hide_first {
            hide_editor()?;
        }
        window
            .set_position(*monitor.position())
            .map_err(|error| error.to_string())?;
        window
            .set_size(*monitor.size())
            .map_err(|error| error.to_string())?;
        *state.overlay.lock().map_err(|error| error.to_string())? = Some(bytes);
        state.restore_editor.store(restore, Ordering::Relaxed);
        #[cfg(target_os = "macos")]
        {
            let (send, receive) = tauri::async_runtime::channel(1);
            let app_window = window.clone();
            window
                .run_on_main_thread(move || {
                    let result = (|| {
                        unsafe {
                            dl_prepare_capture_overlay(app_window.ns_window()?);
                        }
                        app_window.show()?;
                        app_window.set_focus()?;
                        app_window.eval("window.dispatchEvent(new Event('disklens-overlay-ready'))")
                    })();
                    let _ = send.try_send(result);
                })
                .map_err(|error| error.to_string())?;
            Ok(receive)
        }
        #[cfg(windows)]
        {
            window.show().map_err(|error| error.to_string())?;
            window.set_focus().map_err(|error| error.to_string())?;
            window
                .eval("window.dispatchEvent(new Event('disklens-overlay-ready'))")
                .map_err(|error| error.to_string())?;
            Ok(())
        }
    });
    #[cfg(target_os = "macos")]
    let result = match shown {
        Ok(mut receive) => receive
            .recv()
            .await
            .ok_or("无法显示选区".to_owned())
            .and_then(|result| result.map_err(|error| error.to_string())),
        Err(error) => Err(error),
    };
    #[cfg(windows)]
    let result = shown;
    if result.is_err() {
        let _ = window.hide();
        if let Ok(mut pending) = state.overlay.lock() {
            pending.take();
        }
        state.restore_editor.store(false, Ordering::Relaxed);
        if restore {
            let _ = open_capture(app.clone());
        }
    }
    result
}

#[tauri::command]
pub fn take_capture_overlay(
    window: WebviewWindow,
    state: State<'_, CaptureState>,
) -> Result<Response, String> {
    if window.label() != "capture-overlay" {
        return Err("截图选区不可用".into());
    }
    let image = state
        .overlay
        .lock()
        .map_err(|error| error.to_string())?
        .take();
    Ok(Response::new(image.unwrap_or_default()))
}

#[tauri::command]
pub fn close_capture_overlay(app: AppHandle, window: WebviewWindow) -> Result<(), String> {
    dismiss_capture_overlay(&app, window, true)
}

fn dismiss_capture_overlay(
    app: &AppHandle,
    window: WebviewWindow,
    restore_focus: bool,
) -> Result<(), String> {
    if window.label() != "capture-overlay" {
        return Err("截图选区不可用".into());
    }
    window.hide().map_err(|error| error.to_string())?;
    let state = app.state::<CaptureState>();
    state
        .overlay
        .lock()
        .map_err(|error| error.to_string())?
        .take();
    state
        .overlay_region
        .lock()
        .map_err(|error| error.to_string())?
        .take();
    let restore_editor = state.restore_editor.swap(false, Ordering::Relaxed);
    if restore_focus && restore_editor {
        open_capture(app.clone())?;
    }
    Ok(())
}

#[tauri::command]
pub fn edit_capture_overlay(
    app: AppHandle,
    window: WebviewWindow,
    request: Request<'_>,
) -> Result<(), String> {
    let bytes = image_from_request(&request)?;
    let state = app.state::<CaptureState>();
    let region = state
        .overlay_region
        .lock()
        .map_err(|error| error.to_string())?
        .take();
    dismiss_capture_overlay(&app, window, false)?;
    send_to_editor(&app, Ok(bytes), region)
}

#[tauri::command]
pub fn set_capture_overlay_region(
    window: WebviewWindow,
    state: State<'_, CaptureState>,
    region: Region,
) -> Result<(), String> {
    if window.label() != "capture-overlay" {
        return Err("截图选区不可用".into());
    }
    let screen = capture_display_size();
    if region.width < 2
        || region.height < 2
        || region.x.saturating_add(region.width) > screen.width
        || region.y.saturating_add(region.height) > screen.height
    {
        return Err("选区超出主屏幕".into());
    }
    *state
        .overlay_region
        .lock()
        .map_err(|error| error.to_string())? = Some(region);
    Ok(())
}

#[tauri::command]
pub fn take_capture_scroll_region(
    state: State<'_, CaptureState>,
) -> Result<Option<Region>, String> {
    Ok(state
        .scroll_seed
        .lock()
        .map_err(|error| error.to_string())?
        .take())
}

pub fn quick_capture(app: AppHandle, delayed: bool) {
    tauri::async_runtime::spawn(async move {
        if let Err(error) =
            select_on_screen(app.clone(), OverlayCapture::PreserveScreen { delayed }).await
        {
            if error != "已有截图正在进行" {
                let _ = send_to_editor(&app, Err(error), None);
            }
        }
    });
}

#[cfg(target_os = "macos")]
extern "C" fn shortcut_capture() {
    if let Some(app) = APP.get() {
        quick_capture(app.clone(), false);
    }
}

pub fn setup(app: &AppHandle) {
    #[cfg(windows)]
    {
        let _ = app;
    }
    #[cfg(target_os = "macos")]
    {
        let _ = APP.set(app.clone());
        let registered = unsafe { dl_register_capture_hotkey(shortcut_capture) };
        app.state::<CaptureState>()
            .shortcut
            .store(registered, Ordering::Relaxed);
    }
}

#[tauri::command]
pub fn capture_shortcut(state: State<'_, CaptureState>) -> bool {
    state.shortcut.load(Ordering::Relaxed)
}

#[tauri::command]
pub fn take_capture(state: State<'_, CaptureState>) -> Result<Response, String> {
    state
        .inbox
        .lock()
        .map_err(|error| error.to_string())?
        .take()
        .unwrap_or_else(|| Ok(Vec::new()))
        .map(Response::new)
}

#[tauri::command]
pub async fn recognize_capture(request: Request<'_>) -> Result<String, String> {
    let bytes = image_from_request(&request)?;
    #[cfg(windows)]
    {
        let _ = bytes;
        return Err("Windows 文字识别暂不可用".into());
    }
    #[cfg(target_os = "macos")]
    {
        tauri::async_runtime::spawn_blocking(move || {
            let text = unsafe { dl_recognize_text(bytes.as_ptr(), bytes.len()) };
            if text.is_null() {
                return Err("系统文字识别未完成".into());
            }
            let result = unsafe { CStr::from_ptr(text) }
                .to_string_lossy()
                .into_owned();
            unsafe { dl_free_text(text) };
            Ok(result)
        })
        .await
        .map_err(|error| error.to_string())?
    }
}

#[tauri::command]
pub async fn copy_capture(app: AppHandle, request: Request<'_>) -> Result<(), String> {
    let bytes = image_from_request(&request)?;
    #[cfg(windows)]
    {
        let _ = app;
        return tauri::async_runtime::spawn_blocking(move || windows::copy_image(&bytes))
            .await
            .map_err(|error| error.to_string())?;
    }
    #[cfg(target_os = "macos")]
    {
        copy_on_main(app, move || unsafe {
            dl_copy_image(bytes.as_ptr(), bytes.len())
        })
        .await
    }
}

#[tauri::command]
pub async fn copy_recognized_text(app: AppHandle, text: String) -> Result<(), String> {
    if text.len() > 512 * 1024 {
        return Err("文字内容过长".into());
    }
    #[cfg(windows)]
    {
        let _ = app;
        return tauri::async_runtime::spawn_blocking(move || windows::copy_text(&text))
            .await
            .map_err(|error| error.to_string())?;
    }
    #[cfg(target_os = "macos")]
    {
        copy_on_main(app, move || unsafe {
            dl_copy_text(text.as_ptr(), text.len())
        })
        .await
    }
}

#[cfg(target_os = "macos")]
async fn copy_on_main(
    app: AppHandle,
    action: impl FnOnce() -> bool + Send + 'static,
) -> Result<(), String> {
    let (send, mut receive) = tauri::async_runtime::channel(1);
    app.run_on_main_thread(move || {
        let _ = send.try_send(action());
    })
    .map_err(|error| error.to_string())?;
    if receive.recv().await == Some(true) {
        Ok(())
    } else {
        Err("无法写入剪贴板".into())
    }
}

#[tauri::command]
pub async fn save_capture(
    app: AppHandle,
    window: WebviewWindow,
    request: Request<'_>,
) -> Result<bool, String> {
    let bytes = image_from_request(&request)?;
    let (send, mut receive) = tauri::async_runtime::channel(1);
    let dialog = app
        .dialog()
        .file()
        .add_filter("PNG", &["png"])
        .set_file_name("DeskPulse.png")
        .set_parent(&window);
    dialog.save_file(move |path| {
        let _ = send.try_send(path);
    });
    let Some(path) = receive.recv().await.flatten() else {
        return Ok(false);
    };
    let path = path.into_path().map_err(|error| error.to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        fs::write(path, bytes).map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())??;
    Ok(true)
}

#[tauri::command]
pub fn pin_capture(
    app: AppHandle,
    state: State<'_, CaptureState>,
    request: Request<'_>,
) -> Result<(), String> {
    let bytes = image_from_request(&request)?;
    let (width, height) = validate_image(&bytes)?;
    let id = state.next_pin.fetch_add(1, Ordering::Relaxed);
    let label = format!("pin-{id}");
    state
        .pins
        .lock()
        .map_err(|error| error.to_string())?
        .insert(label.clone(), bytes);
    let scale = (600.0 / f64::from(width))
        .min(440.0 / f64::from(height))
        .min(1.0);
    let result =
        WebviewWindowBuilder::new(&app, &label, WebviewUrl::App("screenshots/pin.html".into()))
            .title("桌面脉搏 贴图")
            .inner_size(
                (f64::from(width) * scale).max(170.0),
                (f64::from(height) * scale).max(90.0),
            )
            .always_on_top(true)
            .build();
    if let Err(error) = result {
        if let Ok(mut pins) = state.pins.lock() {
            pins.remove(&label);
        }
        return Err(error.to_string());
    }
    Ok(())
}

#[tauri::command]
pub fn take_pin(window: WebviewWindow, state: State<'_, CaptureState>) -> Result<Response, String> {
    if !window.label().starts_with("pin-") {
        return Err("贴图窗口不可用".into());
    }
    state
        .pins
        .lock()
        .map_err(|error| error.to_string())?
        .remove(window.label())
        .map(Response::new)
        .ok_or_else(|| "贴图内容已读取".into())
}

pub fn drop_pin(window: &tauri::Window, event: &WindowEvent) {
    if window.label().starts_with("pin-") && matches!(event, WindowEvent::Destroyed) {
        if let Ok(mut pins) = window.state::<CaptureState>().pins.lock() {
            pins.remove(window.label());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::OverlayCapture;

    #[test]
    fn screenshot_buttons_preserve_current_screen_except_in_the_editor() {
        for window in ["main", "status"] {
            assert_eq!(
                OverlayCapture::for_window(window, false).unwrap(),
                OverlayCapture::PreserveScreen { delayed: false }
            );
        }
        assert_eq!(
            OverlayCapture::for_window("capture", false).unwrap(),
            OverlayCapture::HideEditor
        );
        assert_eq!(
            OverlayCapture::for_window("capture", true).unwrap(),
            OverlayCapture::PreserveScreen { delayed: true }
        );
        assert!(OverlayCapture::for_window("capture-overlay", false).is_err());
    }
}
