use super::{read_capture_png, ImageResult, Region};
use std::{fs, os::windows::process::CommandExt, path::Path, process::Command, time::Duration};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[link(name = "user32")]
extern "system" {
    fn GetSystemMetrics(index: i32) -> i32;
}

pub fn display_size() -> Region {
    Region {
        x: 0,
        y: 0,
        width: unsafe { GetSystemMetrics(0) }.max(0) as u32,
        height: unsafe { GetSystemMetrics(1) }.max(0) as u32,
    }
}

fn powershell(script: &str, variables: &[(&str, &str)]) -> Result<(), String> {
    let root = std::env::var_os("SystemRoot").ok_or("找不到 Windows 系统目录")?;
    let executable = Path::new(&root).join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let mut command = Command::new(executable);
    command
        .args(["-NoProfile", "-NonInteractive", "-Sta", "-Command", script])
        .creation_flags(CREATE_NO_WINDOW);
    for (name, value) in variables {
        command.env(name, value);
    }
    let output = command.output().map_err(|error| error.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        let message = String::from_utf8_lossy(&output.stderr);
        Err(format!(
            "Windows 截图操作失败：{}",
            message.trim().chars().take(300).collect::<String>()
        ))
    }
}

const SCREENSHOT: &str = r#"
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class DeskPulseScreen {
  [StructLayout(LayoutKind.Sequential)] public struct Rect { public int Left, Top, Right, Bottom; }
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr window, out Rect rect);
}
'@
[DeskPulseScreen]::SetProcessDPIAware() | Out-Null
$x = 0; $y = 0
$width = [int]$env:DESKPULSE_WIDTH; $height = [int]$env:DESKPULSE_HEIGHT
if ($env:DESKPULSE_MODE -eq 'window') {
  $handle = [DeskPulseScreen]::GetForegroundWindow()
  $rect = New-Object DeskPulseScreen+Rect
  if ($handle -eq [IntPtr]::Zero -or -not [DeskPulseScreen]::GetWindowRect($handle, [ref]$rect)) { throw '无法定位当前窗口' }
  $x = $rect.Left; $y = $rect.Top
  $width = $rect.Right - $rect.Left; $height = $rect.Bottom - $rect.Top
} elseif ($env:DESKPULSE_MODE -eq 'fixed') {
  $x = [int]$env:DESKPULSE_X; $y = [int]$env:DESKPULSE_Y
}
if ($width -lt 2 -or $height -lt 2 -or ([long]$width * $height) -gt 40000000) { throw '截图范围无效或过大' }
$bitmap = New-Object System.Drawing.Bitmap($width, $height)
try {
  $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
  try { $graphics.CopyFromScreen($x, $y, 0, 0, $bitmap.Size) }
  finally { $graphics.Dispose() }
  $bitmap.Save($env:DESKPULSE_CAPTURE_PATH, [System.Drawing.Imaging.ImageFormat]::Png)
} finally { $bitmap.Dispose() }
"#;

pub fn read_screen(mode: &str, delayed: bool, region: Option<Region>) -> ImageResult {
    if mode == "area" {
        return Err("请使用区域按钮在屏幕上框选".into());
    }
    let screen = display_size();
    if screen.width == 0 || screen.height == 0 {
        return Err("无法读取主屏幕尺寸".into());
    }
    let fixed = match mode {
        "display" | "window" => Region {
            x: 0,
            y: 0,
            width: screen.width,
            height: screen.height,
        },
        "fixed" => {
            let region = region.ok_or("请先设置固定截图范围")?;
            if region.width < 2
                || region.height < 2
                || region.x.saturating_add(region.width) > screen.width
                || region.y.saturating_add(region.height) > screen.height
            {
                return Err("固定范围超出主屏幕，请重新选择".into());
            }
            region
        }
        _ => return Err("不支持的截图方式".into()),
    };
    std::thread::sleep(if delayed || mode == "window" {
        Duration::from_secs(3)
    } else {
        Duration::from_millis(250)
    });
    let directory = tempfile::tempdir().map_err(|error| error.to_string())?;
    let path = directory.path().join("capture.png");
    let path_text = path.to_string_lossy();
    let width = fixed.width.to_string();
    let height = fixed.height.to_string();
    let x = fixed.x.to_string();
    let y = fixed.y.to_string();
    powershell(
        SCREENSHOT,
        &[
            ("DESKPULSE_CAPTURE_PATH", &path_text),
            ("DESKPULSE_MODE", mode),
            ("DESKPULSE_WIDTH", &width),
            ("DESKPULSE_HEIGHT", &height),
            ("DESKPULSE_X", &x),
            ("DESKPULSE_Y", &y),
        ],
    )?;
    read_capture_png(&path)
}

pub fn copy_image(bytes: &[u8]) -> Result<(), String> {
    let directory = tempfile::tempdir().map_err(|error| error.to_string())?;
    let path = directory.path().join("clipboard.png");
    fs::write(&path, bytes).map_err(|error| error.to_string())?;
    powershell(
        "$ErrorActionPreference='Stop'; Add-Type -AssemblyName System.Windows.Forms; Add-Type -AssemblyName System.Drawing; $image=[System.Drawing.Image]::FromFile($env:DESKPULSE_CLIPBOARD_PATH); try { [System.Windows.Forms.Clipboard]::SetImage($image) } finally { $image.Dispose() }",
        &[("DESKPULSE_CLIPBOARD_PATH", &path.to_string_lossy())],
    )
}

pub fn copy_text(text: &str) -> Result<(), String> {
    let directory = tempfile::tempdir().map_err(|error| error.to_string())?;
    let path = directory.path().join("clipboard.txt");
    fs::write(&path, text).map_err(|error| error.to_string())?;
    powershell(
        "$ErrorActionPreference='Stop'; Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.Clipboard]::SetText([System.IO.File]::ReadAllText($env:DESKPULSE_CLIPBOARD_PATH, [System.Text.Encoding]::UTF8))",
        &[("DESKPULSE_CLIPBOARD_PATH", &path.to_string_lossy())],
    )
}
