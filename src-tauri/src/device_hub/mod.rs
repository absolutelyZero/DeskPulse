use device_hub_protocol::{Action, HubSnapshot, Reply, ServiceState, PROTOCOL_VERSION};
use std::{
    net::Ipv4Addr,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
use tauri::{Manager, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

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
        Some(Reply::Incompatible { supported: 1 | 2 }) => {
            Ok(HubSnapshot::new(ServiceState::UpgradeRequired))
        }
        Some(Reply::Rejected { message }) => Err(message),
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
    if current.service == ServiceState::UpgradeRequired {
        if let Some(Reply::Incompatible {
            supported: supported @ (1 | 2),
        }) = device_hub_api::request(&runtime, Action::Snapshot)
            .await
            .map_err(|error| error.to_string())?
        {
            match device_hub_api::request_version(&runtime, supported, Action::Stop)
                .await
                .map_err(|error| error.to_string())?
            {
                Some(Reply::Stopped) => {
                    wait_for_service(&runtime, ServiceState::NotConnected).await?;
                }
                None => {}
                _ => return Err("无法停止旧版互传后台服务".into()),
            }
        }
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
        Some(Reply::Rejected { message }) => Err(message),
    }
}

#[derive(serde::Serialize)]
pub struct Network {
    address: Ipv4Addr,
    name: String,
}

fn networks() -> Result<Vec<Network>, String> {
    let mut networks = if_addrs::get_if_addrs()
        .map_err(|error| format!("无法读取网卡：{error}"))?
        .into_iter()
        .filter_map(|interface| match interface.ip() {
            std::net::IpAddr::V4(address) if address.is_private() || address.is_link_local() => {
                Some(Network {
                    address,
                    name: interface.name,
                })
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    networks.sort_by_key(|network| (network.address.is_link_local(), network.address));
    networks.dedup_by_key(|network| network.address);
    Ok(networks)
}

#[tauri::command]
pub fn hub_networks(window: WebviewWindow) -> Result<Vec<Network>, String> {
    runtime(&window)?;
    networks()
}

async fn apply(runtime: &Path, action: Action) -> Result<HubSnapshot, String> {
    match device_hub_api::request(runtime, action)
        .await
        .map_err(|error| error.to_string())?
    {
        Some(Reply::Snapshot { snapshot }) if snapshot.protocol_version == PROTOCOL_VERSION => {
            Ok(snapshot)
        }
        Some(Reply::Rejected { message }) => Err(message),
        Some(Reply::Incompatible { .. } | Reply::Snapshot { .. }) => {
            Err("互传后台服务版本不兼容".into())
        }
        Some(Reply::Stopped) | None => Err("请先启动互传后台服务".into()),
    }
}

#[tauri::command]
pub async fn hub_open_share(
    window: WebviewWindow,
    address: Ipv4Addr,
    choose_folder: bool,
) -> Result<Option<HubSnapshot>, String> {
    let runtime = runtime(&window)?;
    if !networks()?.iter().any(|network| network.address == address) {
        return Err("该网卡地址已不可用，请重新选择".into());
    }
    let receive_directory = if choose_folder {
        let (send, receive) = tokio::sync::oneshot::channel();
        window
            .dialog()
            .file()
            .set_parent(&window)
            .pick_folder(move |result| {
                let _ = send.send(result);
            });
        let Some(path) = receive.await.map_err(|error| error.to_string())? else {
            return Ok(None);
        };
        path.into_path().map_err(|error| error.to_string())?
    } else {
        window
            .app_handle()
            .path()
            .download_dir()
            .map_err(|error| error.to_string())?
            .join("DeskPulse")
    };
    apply(
        &runtime,
        Action::OpenShare {
            address,
            receive_directory,
        },
    )
    .await
    .map(Some)
}

#[derive(serde::Deserialize)]
#[serde(
    tag = "action",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum ShareControl {
    CloseShare,
    RefreshCode,
    DecidePairing { device_id: String, allow: bool },
    Disconnect { device_id: String },
    CancelTransfer { transfer_id: String },
}

#[tauri::command]
pub async fn hub_share_control(
    window: WebviewWindow,
    control: ShareControl,
) -> Result<HubSnapshot, String> {
    let runtime = runtime(&window)?;
    let action = match control {
        ShareControl::CloseShare => Action::CloseShare,
        ShareControl::RefreshCode => Action::RefreshCode,
        ShareControl::DecidePairing { device_id, allow } => {
            Action::DecidePairing { device_id, allow }
        }
        ShareControl::Disconnect { device_id } => Action::Disconnect { device_id },
        ShareControl::CancelTransfer { transfer_id } => Action::CancelTransfer { transfer_id },
    };
    apply(&runtime, action).await
}

#[tauri::command]
pub async fn hub_offer_files(
    window: WebviewWindow,
    device_id: String,
) -> Result<Option<HubSnapshot>, String> {
    let runtime = runtime(&window)?;
    let (send, receive) = tokio::sync::oneshot::channel();
    window
        .dialog()
        .file()
        .set_parent(&window)
        .pick_files(move |result| {
            let _ = send.send(result);
        });
    let Some(paths) = receive.await.map_err(|error| error.to_string())? else {
        return Ok(None);
    };
    let paths = paths
        .into_iter()
        .map(|path| path.into_path())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    apply(&runtime, Action::OfferFiles { device_id, paths })
        .await
        .map(Some)
}
