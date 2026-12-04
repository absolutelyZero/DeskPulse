pub(crate) mod weather;

use serde::Serialize;
use std::{
    ffi::{c_char, CStr},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use sysinfo::{Components, Disks, Networks, ProcessRefreshKind, ProcessesToUpdate, System};
use tauri::{
    image::Image,
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager, PhysicalPosition, PhysicalSize, State, WindowEvent,
};

#[derive(Clone, Serialize)]
struct Process {
    pid: u32,
    name: String,
    memory: u64,
    cpu: f32,
}

#[derive(Clone, Serialize)]
struct Battery {
    percent: u8,
    source: &'static str,
    charging: bool,
}

#[repr(C)]
struct Sensors {
    thermal: i32,
    memory_pressure: i32,
    gpu_count: i32,
    fan_count: i32,
    battery_cycles: i32,
    gpu_usage: f64,
    gpu_temperature: f64,
    battery_health: f64,
    adapter_watts: f64,
    fans: [f64; 8],
    interface: [c_char; 32],
    model: [c_char; 64],
}

#[cfg(target_os = "macos")]
extern "C" {
    fn dl_read_sensors(output: *mut Sensors);
    fn dl_set_dock_icon(bytes: *const u8, length: usize);
}

#[cfg(target_os = "macos")]
fn sensors() -> Sensors {
    // C fills all fields and terminates the initialized string buffers.
    let mut values: Sensors = unsafe { std::mem::zeroed() };
    unsafe {
        dl_read_sensors(&mut values);
    }
    values
}

#[cfg(windows)]
fn sensors() -> Sensors {
    Sensors {
        thermal: -1,
        memory_pressure: -1,
        gpu_count: -1,
        fan_count: -1,
        battery_cycles: -1,
        gpu_usage: -1.0,
        gpu_temperature: -1.0,
        battery_health: -1.0,
        adapter_watts: -1.0,
        fans: [-1.0; 8],
        interface: [0; 32],
        model: [0; 64],
    }
}

fn hardware_string(buffer: &[c_char]) -> String {
    let bytes: Vec<u8> = buffer.iter().map(|byte| *byte as u8).collect();
    CStr::from_bytes_until_nul(&bytes)
        .map(|text| text.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn reading(value: f64) -> Option<f64> {
    (value.is_finite() && value >= 0.0).then_some(value)
}

fn count(value: i32) -> Option<u32> {
    value.try_into().ok()
}

#[derive(Clone, Serialize)]
pub struct Snapshot {
    cpu: Option<f32>,
    cores: usize,
    physical_cores: Option<usize>,
    cpu_name: String,
    model: String,
    cpu_temperature: Option<f32>,
    load: [f64; 3],
    thermal: i32,
    gpu: Option<f64>,
    gpu_temperature: Option<f64>,
    gpu_count: u32,
    memory_used: u64,
    memory_total: u64,
    memory_pressure: Option<u32>,
    swap_used: u64,
    swap_total: u64,
    disk: Option<(u64, u64)>,
    disk_rates: Option<(u64, u64)>,
    network: Option<(u64, u64)>,
    network_interface: String,
    network_totals: (u64, u64),
    battery: Option<Battery>,
    battery_health: Option<f64>,
    battery_cycles: Option<u32>,
    adapter_watts: Option<f64>,
    fan_count: Option<u32>,
    fans: Vec<(usize, f64)>,
    uptime: u64,
    os: String,
    os_name: &'static str,
    processes: Vec<Process>,
}

pub struct Sampler {
    system: System,
    disks: Disks,
    networks: Networks,
    components: Components,
    sampled: Option<Instant>,
    cached: Option<Snapshot>,
    battery: Option<Battery>,
    battery_at: Option<Instant>,
}

impl Default for Sampler {
    fn default() -> Self {
        Self {
            system: System::new(),
            disks: Disks::new(),
            networks: Networks::new(),
            components: Components::new(),
            sampled: None,
            cached: None,
            battery: None,
            battery_at: None,
        }
    }
}

#[cfg(target_os = "macos")]
fn battery() -> Option<Battery> {
    let output = std::process::Command::new("/usr/bin/pmset")
        .args(["-g", "batt"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let output = String::from_utf8_lossy(&output.stdout);
    let line = output
        .lines()
        .find(|line| line.contains("InternalBattery"))?;
    let percent = line
        .split_whitespace()
        .find_map(|part| part.strip_suffix("%;")?.parse::<u8>().ok())?;
    Some(Battery {
        percent,
        source: if output.contains("AC Power") {
            "电源适配器"
        } else {
            "电池供电"
        },
        charging: line.split(';').any(|part| part.trim() == "charging"),
    })
}

#[cfg(windows)]
fn battery() -> Option<Battery> {
    None
}

fn per_second(counters: (u64, u64), interval: Duration) -> (u64, u64) {
    let seconds = interval.as_secs_f64();
    (
        (counters.0 as f64 / seconds) as u64,
        (counters.1 as f64 / seconds) as u64,
    )
}

impl Sampler {
    fn sample(&mut self) -> Snapshot {
        let now = Instant::now();
        if let (Some(previous), Some(cached)) = (self.sampled, &self.cached) {
            if now - previous < Duration::from_millis(750) {
                return cached.clone();
            }
        }
        let elapsed = self
            .sampled
            .replace(now)
            .map(|previous| now - previous)
            .filter(|duration| !duration.is_zero());
        self.system.refresh_cpu_usage();
        self.system.refresh_memory();
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().with_cpu().with_memory(),
        );
        self.disks.refresh(true);
        self.networks.refresh(true);
        self.components.refresh(true);
        if self
            .battery_at
            .is_none_or(|previous| now - previous >= Duration::from_secs(10))
        {
            self.battery_at = Some(now);
            self.battery = battery();
        }
        let extra = sensors();
        let component_temperature = |kind: &str| {
            self.components
                .iter()
                .filter(|component| component.label().to_ascii_lowercase().contains(kind))
                .filter_map(|component| {
                    component
                        .temperature()
                        .filter(|reading| (1.0..130.0).contains(reading))
                })
                .reduce(f32::max)
        };
        let cpu_temperature = component_temperature("cpu");
        let gpu_temperature =
            reading(extra.gpu_temperature).or_else(|| component_temperature("gpu").map(f64::from));
        let volumes = &self.disks;
        #[cfg(target_os = "macos")]
        let disk = volumes
            .iter()
            .find(|disk| disk.mount_point() == std::path::Path::new("/System/Volumes/Data"))
            .or_else(|| {
                volumes
                    .iter()
                    .find(|disk| disk.mount_point() == std::path::Path::new("/"))
            });
        #[cfg(windows)]
        let disk = volumes
            .iter()
            .find(|disk| {
                std::env::var_os("SystemDrive").is_some_and(|drive| {
                    disk.mount_point()
                        .to_string_lossy()
                        .trim_end_matches('\\')
                        .eq_ignore_ascii_case(&drive.to_string_lossy())
                })
            })
            .or_else(|| volumes.iter().next());
        let disk_rates = disk.zip(elapsed).and_then(|(disk, interval)| {
            let usage = disk.usage();
            (usage.total_read_bytes > 0 || usage.total_written_bytes > 0)
                .then(|| per_second((usage.read_bytes, usage.written_bytes), interval))
        });
        let primary = hardware_string(&extra.interface);
        let mut counters = (0u64, 0u64);
        let mut lifetime = (0u64, 0u64);
        for (name, interface) in self.networks.iter() {
            if (!primary.is_empty() && name != &primary)
                || (primary.is_empty() && cfg!(target_os = "macos") && !name.starts_with("en"))
            {
                continue;
            }
            counters.0 = counters.0.saturating_add(interface.received());
            counters.1 = counters.1.saturating_add(interface.transmitted());
            lifetime.0 = lifetime.0.saturating_add(interface.total_received());
            lifetime.1 = lifetime.1.saturating_add(interface.total_transmitted());
        }
        let mut processes: Vec<_> = self
            .system
            .processes()
            .values()
            .filter(|process| process.memory() > 0)
            .map(|process| Process {
                pid: process.pid().as_u32(),
                name: process.name().to_string_lossy().into_owned(),
                memory: process.memory(),
                cpu: process.cpu_usage(),
            })
            .collect();
        processes.sort_unstable_by_key(|process| (std::cmp::Reverse(process.memory), process.pid));
        let load = System::load_average();
        let snapshot = Snapshot {
            cpu: elapsed.map(|_| self.system.global_cpu_usage()),
            cores: self.system.cpus().len(),
            physical_cores: self.system.physical_core_count(),
            cpu_name: self
                .system
                .cpus()
                .first()
                .map(|cpu| cpu.brand().trim().to_owned())
                .unwrap_or_default(),
            model: hardware_string(&extra.model),
            cpu_temperature,
            load: [load.one, load.five, load.fifteen],
            thermal: extra.thermal,
            gpu: reading(extra.gpu_usage),
            gpu_temperature,
            gpu_count: count(extra.gpu_count).unwrap_or_default(),
            memory_used: self.system.used_memory(),
            memory_total: self.system.total_memory(),
            memory_pressure: count(extra.memory_pressure),
            swap_used: self.system.used_swap(),
            swap_total: self.system.total_swap(),
            disk: disk.map(|disk| (disk.available_space(), disk.total_space())),
            disk_rates,
            network: elapsed.map(|interval| per_second(counters, interval)),
            network_interface: primary,
            network_totals: lifetime,
            battery: self.battery.clone(),
            battery_health: reading(extra.battery_health),
            battery_cycles: count(extra.battery_cycles),
            adapter_watts: reading(extra.adapter_watts),
            fan_count: count(extra.fan_count),
            fans: extra
                .fans
                .iter()
                .enumerate()
                .filter_map(|(index, &rpm)| reading(rpm).map(|value| (index + 1, value)))
                .collect(),
            uptime: System::uptime(),
            os: System::os_version().unwrap_or_default(),
            os_name: if cfg!(windows) { "Windows" } else { "macOS" },
            processes,
        };
        self.cached = Some(snapshot.clone());
        snapshot
    }
}

#[tauri::command]
pub async fn system_status(state: State<'_, Arc<Mutex<Sampler>>>) -> Result<Snapshot, String> {
    let sampler = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || {
        Ok(sampler.lock().map_err(|error| error.to_string())?.sample())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub fn open_main(app: AppHandle) -> Result<(), String> {
    if let Some(popup) = app.get_webview_window("status") {
        let _ = popup.hide();
    }
    let window = app.get_webview_window("main").ok_or("主窗口不可用")?;
    window
        .show()
        .and_then(|_| window.unminimize())
        .and_then(|_| window.set_focus())
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn open_dashboard(app: AppHandle) -> Result<(), String> {
    open_main(app.clone())?;
    let window = app.get_webview_window("main").ok_or("主窗口不可用")?;
    window
        .eval("window.dispatchEvent(new Event('disklens-open-status'))")
        .map_err(|error| error.to_string())
}

#[cfg(target_os = "macos")]
pub fn set_brand_theme(app: &AppHandle, dark: bool) -> Result<(), String> {
    let bytes: &[u8] = if dark {
        include_bytes!("../../icons/icon.png")
    } else {
        include_bytes!("../../icons/icon-mac-light.png")
    };
    app.run_on_main_thread(move || unsafe {
        dl_set_dock_icon(bytes.as_ptr(), bytes.len());
    })
    .map_err(|error| error.to_string())
}

#[cfg(windows)]
pub fn set_brand_theme(app: &AppHandle, dark: bool) -> Result<(), String> {
    let bytes: &[u8] = if dark {
        include_bytes!("../../icons/tray-windows.png")
    } else {
        include_bytes!("../../icons/icon-windows-light.png")
    };
    let icon = Image::from_bytes(bytes).map_err(|error| error.to_string())?;
    if let Some(tray) = app.tray_by_id("status") {
        tray.set_icon(Some(icon.clone()))
            .map_err(|error| error.to_string())?;
    }
    if let Some(window) = app.get_webview_window("main") {
        window.set_icon(icon).map_err(|error| error.to_string())?;
    }
    Ok(())
}

pub fn setup(app: &AppHandle) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "打开 桌面脉搏", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "退出 桌面脉搏", true, None::<&str>)?;
    #[cfg(target_os = "macos")]
    let capture = MenuItem::with_id(app, "capture", "截图工作台", true, None::<&str>)?;
    #[cfg(target_os = "macos")]
    let quick = MenuItem::with_id(app, "quick-capture", "区域截图", true, None::<&str>)?;
    #[cfg(target_os = "macos")]
    let delayed = MenuItem::with_id(app, "menu-capture", "延时截图 · 3 秒", true, None::<&str>)?;
    #[cfg(target_os = "macos")]
    let menu = Menu::with_items(app, &[&open, &capture, &quick, &delayed, &quit])?;
    #[cfg(windows)]
    let menu = Menu::with_items(app, &[&open, &quit])?;
    let tray = TrayIconBuilder::with_id("status");
    #[cfg(target_os = "macos")]
    let tray = tray.icon_templated(Image::from_bytes(include_bytes!("../../icons/tray.png"))?);
    #[cfg(windows)]
    let tray = tray.icon(Image::from_bytes(include_bytes!(
        "../../icons/tray-windows.png"
    ))?);
    tray.tooltip("桌面脉搏 状态")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => {
                let _ = open_main(app.clone());
            }
            #[cfg(target_os = "macos")]
            "capture" => {
                let _ = crate::capture::open_capture(app.clone());
            }
            #[cfg(target_os = "macos")]
            "quick-capture" => crate::capture::quick_capture(app.clone(), false),
            #[cfg(target_os = "macos")]
            "menu-capture" => crate::capture::quick_capture(app.clone(), true),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                position,
                ..
            } = event
            else {
                return;
            };
            let Some(window) = tray.app_handle().get_webview_window("status") else {
                return;
            };
            if window.is_visible().unwrap_or(false) {
                let _ = window.hide();
                return;
            }
            if let Ok(Some(monitor)) = window.monitor_from_point(position.x, position.y) {
                let work = monitor.work_area();
                let width = ((420.0 * monitor.scale_factor()) as u32).min(work.size.width);
                let height = ((710.0 * monitor.scale_factor()) as u32)
                    .min(work.size.height.saturating_sub(12));
                let x = (position.x as i32 - width as i32 / 2).clamp(
                    work.position.x,
                    work.position.x + (work.size.width - width) as i32,
                );
                let _ = window.set_size(PhysicalSize::new(width, height));
                #[cfg(target_os = "macos")]
                let y = work.position.y + 6;
                #[cfg(windows)]
                let y = (position.y as i32 - height as i32 - 6).clamp(
                    work.position.y,
                    work.position.y + (work.size.height - height) as i32,
                );
                let _ = window.set_position(PhysicalPosition::new(x, y));
            }
            let _ = window.show();
            let _ = window.set_focus();
        })
        .build(app)?;
    Ok(())
}

pub fn window_event(window: &tauri::Window, event: &WindowEvent) {
    if window.label() == "status" && matches!(event, WindowEvent::Focused(false)) {
        let _ = window.hide();
    }
    if let WindowEvent::CloseRequested { api, .. } = event {
        if window.label().starts_with("pin-") {
            return;
        }
        api.prevent_close();
        let _ = window.hide();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_host_telemetry() {
        let mut sampler = Sampler::default();
        let first = sampler.sample();
        assert!(first.cores > 0);
        assert!(first.memory_total >= first.memory_used && first.memory_total > 0);
        assert!(first.cpu.is_none());
        assert!(!first.processes.is_empty());

        std::thread::sleep(Duration::from_millis(800));
        let second = sampler.sample();
        assert!(second.cpu.is_some_and(|cpu| (0.0..=100.0).contains(&cpu)));
        assert!(second.network.is_some());
    }
}
