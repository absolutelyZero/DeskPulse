use device_hub_protocol::{Action, HubSnapshot, Reply, ServiceState, PROTOCOL_VERSION};
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
use tauri::{Manager, State, WebviewWindow};

#[derive(Default)]
pub struct Lifecycle(tokio::sync::Mutex<()>);

fn runtime(window: &WebviewWindow) -> Result<PathBuf, String> {
    if window.label() != "main" {
        return Err("互传功能仅在主窗口可用".into());
    }
    window
        .app_handle()
        .path()
        .app_local_data_dir()
        .map(|directory| directory.join("hub"))
        .map_err(|error| error.to_string())
}

async fn snapshot(runtime: &Path) -> Result<HubSnapshot, String> {
    match device_hub_api::request(runtime, Action::Snapshot)
        .await
        .map_err(|error| error.to_string())?
    {
        Some(Reply::Snapshot { snapshot }) if snapshot.protocol_version == PROTOCOL_VERSION => {
            Ok(snapshot)
        }
        Some(Reply::Incompatible { .. } | Reply::Snapshot { .. }) => {
            Err("互传后台服务版本不兼容".into())
        }
        Some(Reply::Stopped) => Err("互传后台服务返回了意外状态".into()),
        None => Ok(HubSnapshot::new(ServiceState::NotConnected)),
    }
}

fn spawn_service(runtime: &Path) -> Result<(), String> {
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let directory = executable.parent().ok_or("找不到互传后台服务目录")?;
    let filename = format!("device-hub-daemon{}", std::env::consts::EXE_SUFFIX);
    let mut command = Command::new(directory.join(filename));
    command
        .arg("--serve")
        .arg(runtime)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("无法启动互传后台服务：{error}"))?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

async fn wait_for_service(runtime: &Path, expected: ServiceState) -> Result<HubSnapshot, String> {
    for _ in 0..30 {
        let current = snapshot(runtime).await?;
        if current.service == expected {
            return Ok(current);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Err("互传后台服务未及时响应".into())
}

#[tauri::command]
pub async fn hub_get_snapshot(window: WebviewWindow) -> Result<HubSnapshot, String> {
    snapshot(&runtime(&window)?).await
}

#[tauri::command]
pub async fn hub_start_service(
    window: WebviewWindow,
    lifecycle: State<'_, Lifecycle>,
) -> Result<HubSnapshot, String> {
    let runtime = runtime(&window)?;
    let _guard = lifecycle.0.lock().await;
    let current = snapshot(&runtime).await?;
    if current.service == ServiceState::Idle {
        return Ok(current);
    }
    spawn_service(&runtime)?;
    wait_for_service(&runtime, ServiceState::Idle).await
}

#[tauri::command]
pub async fn hub_stop_service(
    window: WebviewWindow,
    lifecycle: State<'_, Lifecycle>,
) -> Result<HubSnapshot, String> {
    let runtime = runtime(&window)?;
    let _guard = lifecycle.0.lock().await;
    match device_hub_api::request(&runtime, Action::Stop)
        .await
        .map_err(|error| error.to_string())?
    {
        None => Ok(HubSnapshot::new(ServiceState::NotConnected)),
        Some(Reply::Stopped) => wait_for_service(&runtime, ServiceState::NotConnected).await,
        Some(Reply::Incompatible { .. }) => Err("互传后台服务版本不兼容".into()),
        Some(Reply::Snapshot { .. }) => Err("互传后台服务未确认停止".into()),
    }
}
