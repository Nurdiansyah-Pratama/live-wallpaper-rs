use std::mem::size_of;
use wallpaper_common::config::Config;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Shell::{
    SHQueryUserNotificationState, QUNS_BUSY, QUNS_RUNNING_D3D_FULL_SCREEN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId, IsIconic,
    IsWindowVisible, IsZoomed,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PauseReason {
    Manual,
    SessionLocked,
    DisplayOff,
    Battery,
    Fullscreen,
    Maximized,
}

impl PauseReason {
    pub fn label(self) -> &'static str {
        match self {
            Self::Manual => "Paused",
            Self::SessionLocked => "Paused (Locked)",
            Self::DisplayOff => "Paused (Display Off)",
            Self::Battery => "Paused (Battery)",
            Self::Fullscreen => "Paused (Fullscreen)",
            Self::Maximized => "Paused (Maximized)",
        }
    }
}

/// Evaluates whether video rendering should automatically pause to keep GPU/CPU usage at ~0%.
pub fn detect_auto_pause(
    cfg: &Config,
    session_locked: bool,
    display_off: bool,
) -> Option<PauseReason> {
    if session_locked {
        return Some(PauseReason::SessionLocked);
    }
    if display_off {
        return Some(PauseReason::DisplayOff);
    }
    if cfg.pause_on_battery && is_on_battery() {
        return Some(PauseReason::Battery);
    }
    if !cfg.pause_on_fullscreen && !cfg.pause_on_maximized {
        return None;
    }

    // Fast shell check for exclusive D3D fullscreen games / presentations.
    if cfg.pause_on_fullscreen {
        if let Ok(state) = unsafe { SHQueryUserNotificationState() } {
            if state == QUNS_RUNNING_D3D_FULL_SCREEN || state == QUNS_BUSY {
                return Some(PauseReason::Fullscreen);
            }
        }
    }

    let fg = unsafe { GetForegroundWindow() };
    if fg.is_invalid() {
        return None;
    }

    unsafe {
        if !IsWindowVisible(fg).as_bool() || IsIconic(fg).as_bool() {
            return None;
        }
        // Ignore our own daemon windows.
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(fg, Some(&mut pid));
        if pid == GetCurrentProcessId() {
            return None;
        }
        // Ignore cloaked UWP background windows.
        let mut cloaked: u32 = 0;
        let _ = DwmGetWindowAttribute(
            fg,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast(),
            size_of::<u32>() as u32,
        );
        if cloaked != 0 {
            return None;
        }
    }

    let class_name = window_class_name(fg);
    if is_ignored_shell_class(&class_name) {
        return None;
    }

    // Borderless fullscreen check (covers entire monitor bounds).
    if cfg.pause_on_fullscreen && covers_monitor(fg) {
        return Some(PauseReason::Fullscreen);
    }

    // Maximized window check.
    if cfg.pause_on_maximized && unsafe { IsZoomed(fg) }.as_bool() {
        return Some(PauseReason::Maximized);
    }

    None
}

fn is_on_battery() -> bool {
    let mut status = SYSTEM_POWER_STATUS::default();
    if unsafe { GetSystemPowerStatus(&mut status) }.is_ok() {
        // ACLineStatus == 0 means Offline (running on battery); 1 = AC; 255 = Unknown.
        status.ACLineStatus == 0
    } else {
        false
    }
}

fn covers_monitor(hwnd: HWND) -> bool {
    let mut rect = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
        return false;
    }
    let mon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    if mon.is_invalid() {
        return false;
    }
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(mon, &mut mi) }.as_bool() {
        return false;
    }
    let m = mi.rcMonitor;
    // Allow 1-pixel tolerance for DWM borders.
    rect.left <= m.left + 1
        && rect.top <= m.top + 1
        && rect.right >= m.right - 1
        && rect.bottom >= m.bottom - 1
}

fn window_class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    if len <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..len as usize])
}

pub fn is_ignored_shell_class(class: &str) -> bool {
    matches!(
        class,
        "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "NotifyIconOverflowWindow"
            | "Windows.UI.Core.CoreWindow"
            | "MultitaskingViewFrame"
            | "TopLevelWindowForOverflowXamlIsland"
            | "Xaml_WindowedPopupClass"
            | "LiveWallpaperDaemonHost"
            | "LiveWallpaperDaemonIpc"
            | "LiveWallpaperSettingsWindow"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_classes_never_trigger_false_pause() {
        assert!(is_ignored_shell_class("Progman"));
        assert!(is_ignored_shell_class("WorkerW"));
        assert!(is_ignored_shell_class("Shell_TrayWnd"));
        assert!(is_ignored_shell_class("LiveWallpaperSettingsWindow"));
        assert!(!is_ignored_shell_class("Chrome_WidgetWin_1"));
        assert!(!is_ignored_shell_class("UnrealWindow"));
    }

    #[test]
    fn locked_or_display_off_pauses_immediately() {
        let cfg = Config::default();
        assert_eq!(detect_auto_pause(&cfg, true, false), Some(PauseReason::SessionLocked));
        assert_eq!(detect_auto_pause(&cfg, false, true), Some(PauseReason::DisplayOff));
    }
}
