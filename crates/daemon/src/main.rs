#![windows_subsystem = "windows"]

mod desktop;
mod pause;
mod player;
mod tray;

use std::fs;
use std::mem::size_of;
use std::path::PathBuf;
use std::process::Command;
use wallpaper_common::config::{load_config_from, save_config_to, Config};
use wallpaper_common::ipc::{decode_copydata, send_command, IpcCommand, DAEMON_MUTEX_NAME, IPC_WINDOW_CLASS};
use wallpaper_common::startup::{is_autostart_enabled, set_autostart};
use windows::core::{w, PCWSTR, Result};
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::ProcessStatus::{
    EmptyWorkingSet, GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
};
use windows::Win32::System::RemoteDesktop::{
    WTSRegisterSessionNotification, WTSUnRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION,
};
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcess};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetWindowLongPtrW, KillTimer, LoadCursorW, PostQuitMessage, RegisterClassExW,
    RegisterWindowMessageW, SetTimer, SetWindowLongPtrW, ShowWindow, TranslateMessage, CS_HREDRAW,
    CS_VREDRAW, GWLP_USERDATA, IDC_ARROW, MSG, PBT_APMRESUMEAUTOMATIC, PBT_APMSUSPEND, SW_HIDE,
    SW_SHOWNOACTIVATE, WM_CLOSE, WM_COMMAND, WM_COPYDATA, WM_DESTROY, WM_DISPLAYCHANGE,
    WM_ERASEBKGND, WM_LBUTTONDBLCLK, WM_MOUSEACTIVATE, WM_NCHITTEST, WM_POWERBROADCAST,
    WM_RBUTTONUP, WM_TIMER, WM_WTSSESSION_CHANGE, WNDCLASSEXW, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP, WTS_SESSION_LOCK,
    WTS_SESSION_UNLOCK,
};

const HOST_WINDOW_CLASS: PCWSTR = w!("LiveWallpaperDaemonHost");
const HOST_WINDOW_TITLE: PCWSTR = w!("Live Wallpaper Host");

const TIMER_RENDER: usize = 1;
const TIMER_PAUSE_CHECK: usize = 2;
const TIMER_AUTO_EXIT: usize = 3;
const TIMER_DEEP_SLEEP: usize = 4;

const PAUSE_CHECK_INTERVAL_MS: u32 = 500;
const DEEP_SLEEP_DELAY_MS: u32 = 2500;
const HTTRANSPARENT: isize = -1;
const MA_NOACTIVATE: isize = 3;

struct CliOptions {
    config_path: PathBuf,
    video_override: Option<String>,
    duration_secs: Option<u32>,
    report_path: Option<PathBuf>,
    ipc_cmd: Option<IpcCommand>,
    no_pause: bool,
    isolated: bool,
}

fn parse_args() -> CliOptions {
    let mut opts = CliOptions {
        config_path: wallpaper_common::config::config_path(),
        video_override: None,
        duration_secs: None,
        report_path: None,
        ipc_cmd: None,
        no_pause: false,
        isolated: false,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--config" => {
                if let Some(p) = args.next() {
                    opts.config_path = PathBuf::from(p);
                }
            }
            "--video" => {
                if let Some(p) = args.next() {
                    opts.video_override = Some(p);
                }
            }
            "--duration" => {
                if let Some(v) = args.next().and_then(|s| s.parse::<u32>().ok()) {
                    opts.duration_secs = Some(v);
                }
            }
            "--report" => {
                if let Some(p) = args.next() {
                    opts.report_path = Some(PathBuf::from(p));
                }
            }
            "--reload" => opts.ipc_cmd = Some(IpcCommand::ReloadConfig),
            "--toggle-pause" => opts.ipc_cmd = Some(IpcCommand::TogglePause),
            "--toggle-mute" => opts.ipc_cmd = Some(IpcCommand::ToggleMute),
            "--quit" => opts.ipc_cmd = Some(IpcCommand::Quit),
            "--no-pause" => opts.no_pause = true,
            "--isolated" => opts.isolated = true,
            _ => {}
        }
    }
    opts
}

struct DaemonState {
    config_path: PathBuf,
    config: Config,
    desktop_host: desktop::DesktopHost,
    host_hwnd: HWND,
    control_hwnd: HWND,
    host_width: u32,
    host_height: u32,
    host_visible: bool,
    player: Option<player::VideoPlayer>,
    tray: tray::TrayIcon,
    taskbar_created_msg: u32,
    manual_pause: bool,
    auto_pause: Option<pause::PauseReason>,
    session_locked: bool,
    display_off: bool,
    render_timer_active: bool,
    deep_sleep_timer_active: bool,
    resume_position_secs: f64,
    total_frames_rendered: u64,
    last_error: Option<String>,
    no_pause: bool,
    ipc_events_received: u32,
}

impl DaemonState {
    fn has_configured_video(&self) -> bool {
        self.config
            .video_path
            .as_deref()
            .map(str::trim)
            .is_some_and(|s| !s.is_empty())
    }

    fn is_effectively_paused(&self) -> bool {
        self.manual_pause || self.auto_pause.is_some()
    }

    fn total_frames(&self) -> u64 {
        self.total_frames_rendered
            + self.player.as_ref().map(|p| p.frames_rendered()).unwrap_or(0)
    }

    fn current_error(&self) -> Option<&str> {
        self.player
            .as_ref()
            .and_then(|p| p.last_error())
            .or(self.last_error.as_deref())
    }

    fn status_label(&self) -> &'static str {
        if !self.has_configured_video() {
            return "No video selected";
        }
        if self.current_error().is_some() {
            return "Playback error";
        }
        if self.manual_pause {
            return pause::PauseReason::Manual.label();
        }
        if let Some(reason) = self.auto_pause {
            return reason.label();
        }
        "Playing"
    }

    fn set_host_visible(&mut self, visible: bool) {
        if self.host_visible == visible {
            return;
        }
        self.host_visible = visible;
        unsafe {
            let _ = ShowWindow(
                self.host_hwnd,
                if visible { SW_SHOWNOACTIVATE } else { SW_HIDE },
            );
        }
        if visible {
            let _ = desktop::position_to_virtual_desktop(self.host_hwnd, &self.desktop_host);
        } else {
            desktop::refresh_desktop(&self.desktop_host);
        }
    }

    fn cancel_deep_sleep_timer(&mut self) {
        if self.deep_sleep_timer_active {
            unsafe {
                let _ = KillTimer(Some(self.control_hwnd), TIMER_DEEP_SLEEP);
            }
            self.deep_sleep_timer_active = false;
        }
    }

    fn stop_render_timer(&mut self) {
        if self.render_timer_active {
            unsafe {
                let _ = KillTimer(Some(self.control_hwnd), TIMER_RENDER);
            }
            self.render_timer_active = false;
        }
    }

    /// Drops the D3D11 + Media Foundation pipeline completely while desktop is obscured,
    /// freeing decode buffers and driver memory so RAM stays minimal (~5-15 MB).
    fn enter_deep_sleep(&mut self) {
        self.cancel_deep_sleep_timer();
        self.stop_render_timer();
        if let Some(player) = self.player.take() {
            self.resume_position_secs = player.current_time();
            self.total_frames_rendered += player.frames_rendered();
            if let Some(err) = player.last_error() {
                self.last_error = Some(err.to_string());
            }
            drop(player);
        }
        self.set_host_visible(false);
        trim_process_working_set();
    }

    fn ensure_player_active(&mut self) {
        if !self.has_configured_video() {
            return;
        }
        if self.player.is_none() {
            match player::VideoPlayer::new(
                self.host_hwnd,
                self.control_hwnd,
                self.host_width,
                self.host_height,
            ) {
                Ok(mut p) => {
                    self.last_error = None;
                    let seek = if self.resume_position_secs > 0.25 {
                        Some(self.resume_position_secs)
                    } else {
                        None
                    };
                    if let Err(err) = p.apply_config(&self.config, seek) {
                        self.last_error = Some(format!("Failed to load video: {err}"));
                    }
                    self.player = Some(p);
                    self.set_host_visible(true);
                }
                Err(err) => {
                    self.last_error = Some(format!("Video engine init failed: {err}"));
                }
            }
        }
    }

    fn sync_playback_state(&mut self) {
        if !self.has_configured_video() {
            self.resume_position_secs = 0.0;
            self.last_error = None;
            self.enter_deep_sleep();
        } else if self.auto_pause.is_some() {
            // Desktop is covered (fullscreen/maximized/locked/display off) or on battery:
            // pause GPU immediately, then release the media pipeline after a short debounce.
            self.stop_render_timer();
            if let Some(ref mut p) = self.player {
                p.set_paused(true);
                trim_process_working_set();
                if !self.deep_sleep_timer_active {
                    unsafe {
                        let _ = SetTimer(
                            Some(self.control_hwnd),
                            TIMER_DEEP_SLEEP,
                            DEEP_SLEEP_DELAY_MS,
                            None,
                        );
                    }
                    self.deep_sleep_timer_active = true;
                }
            } else {
                trim_process_working_set();
            }
        } else if self.manual_pause {
            // User manually paused while viewing desktop: keep frozen frame visible, 0% GPU/CPU.
            self.cancel_deep_sleep_timer();
            self.stop_render_timer();
            if let Some(ref mut p) = self.player {
                p.set_paused(true);
            }
            trim_process_working_set();
        } else {
            // Active playback.
            self.cancel_deep_sleep_timer();
            self.ensure_player_active();
            if let Some(ref mut p) = self.player {
                p.set_paused(false);
                if !self.render_timer_active {
                    let interval = self.config.frame_interval_ms();
                    unsafe {
                        let _ = SetTimer(Some(self.control_hwnd), TIMER_RENDER, interval, None);
                    }
                    self.render_timer_active = true;
                }
            }
        }

        let tip = format!("Live Wallpaper — {}", self.status_label());
        self.tray.set_tooltip(&tip);
    }

    fn restart_render_timer(&mut self) {
        self.stop_render_timer();
        self.sync_playback_state();
    }

    fn reload_config(&mut self) {
        let prev_video = self.config.video_path.clone();
        self.config = load_config_from(&self.config_path);
        if self.config.video_path != prev_video {
            self.resume_position_secs = 0.0;
            self.last_error = None;
        }
        if let Some(ref mut p) = self.player {
            let _ = p.apply_config(&self.config, None);
        }
        self.refresh_auto_pause();
        self.restart_render_timer();
    }

    fn refresh_auto_pause(&mut self) {
        if self.no_pause {
            self.auto_pause = None;
        } else {
            self.auto_pause = pause::detect_auto_pause(&self.config, self.session_locked, self.display_off);
        }
        self.sync_playback_state();
    }

    fn toggle_manual_pause(&mut self) {
        self.manual_pause = !self.manual_pause;
        self.sync_playback_state();
    }

    fn toggle_mute(&mut self) {
        self.config.muted = !self.config.muted;
        if let Some(ref mut p) = self.player {
            p.set_muted(self.config.muted);
        }
        let _ = save_config_to(&self.config_path, &self.config);
    }

    fn toggle_autostart(&self) {
        if let Ok(exe) = std::env::current_exe() {
            let next = !is_autostart_enabled();
            let _ = set_autostart(next, &exe);
        }
    }

    fn open_settings_ui(&self) {
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                let ui_exe = dir.join("wallpaper_ui.exe");
                if ui_exe.exists() {
                    let _ = Command::new(ui_exe)
                        .arg("--config")
                        .arg(&self.config_path)
                        .spawn();
                }
            }
        }
    }

    fn handle_display_change(&mut self) {
        if let Ok(local) = desktop::position_to_virtual_desktop(self.host_hwnd, &self.desktop_host) {
            self.host_width = (local.right - local.left).max(1) as u32;
            self.host_height = (local.bottom - local.top).max(1) as u32;
            if let Some(ref mut p) = self.player {
                let _ = p.resize(self.host_width, self.host_height);
            }
        }
    }

    fn handle_explorer_restart(&mut self) {
        self.tray.recreate();
        if let Ok(new_host) = desktop::resolve_desktop_host() {
            self.desktop_host = new_host;
            if let Ok(local) = desktop::attach_to_desktop(self.host_hwnd, &self.desktop_host) {
                self.host_width = (local.right - local.left).max(1) as u32;
                self.host_height = (local.bottom - local.top).max(1) as u32;
                if let Some(ref mut p) = self.player {
                    let _ = p.resize(self.host_width, self.host_height);
                }
                if !self.host_visible {
                    unsafe {
                        let _ = ShowWindow(self.host_hwnd, SW_HIDE);
                    }
                }
            }
        }
    }
}

struct SingleInstanceGuard(HANDLE);

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

fn acquire_single_instance() -> Option<SingleInstanceGuard> {
    let handle = unsafe { CreateMutexW(None, false, DAEMON_MUTEX_NAME) }.ok()?;
    let err = unsafe { GetLastError() };
    if err == ERROR_ALREADY_EXISTS {
        unsafe {
            let _ = CloseHandle(handle);
        }
        return None;
    }
    Some(SingleInstanceGuard(handle))
}

fn trim_process_working_set() {
    unsafe {
        let _ = EmptyWorkingSet(GetCurrentProcess());
    }
}

fn current_memory_kb() -> (usize, usize) {
    let mut pmc = PROCESS_MEMORY_COUNTERS {
        cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    let ok = unsafe {
        GetProcessMemoryInfo(
            GetCurrentProcess(),
            &mut pmc,
            size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        )
    };
    if ok.is_ok() {
        (pmc.WorkingSetSize / 1024, pmc.PagefileUsage / 1024)
    } else {
        (0, 0)
    }
}

fn run() -> Result<()> {
    let opts = parse_args();

    // Fast CLI IPC control path (--reload / --toggle-pause / --toggle-mute / --quit).
    if let Some(cmd) = opts.ipc_cmd {
        let _ = send_command(cmd);
        return Ok(());
    }

    // Prevent duplicate daemons; if one is already running, ask it to reload config and exit.
    let _instance_guard = if opts.isolated {
        None
    } else {
        match acquire_single_instance() {
            Some(guard) => Some(guard),
            None => {
                let _ = send_command(IpcCommand::ReloadConfig);
                return Ok(());
            }
        }
    };

    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }

    let result = run_inner(&opts);

    unsafe {
        CoUninitialize();
    }
    result
}

fn run_inner(opts: &CliOptions) -> Result<()> {
    let mut config = load_config_from(&opts.config_path);
    if let Some(ref video) = opts.video_override {
        config.video_path = Some(video.clone());
    }

    let desktop_host = desktop::resolve_desktop_host()?;
    let hinstance = unsafe { GetModuleHandleW(None)? };

    // 1. Register hidden control/IPC/tray window class (top-level so it receives TaskbarCreated & power broadcasts).
    let ctrl_wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(control_wnd_proc),
        hInstance: hinstance.into(),
        lpszClassName: IPC_WINDOW_CLASS,
        ..Default::default()
    };
    unsafe {
        RegisterClassExW(&ctrl_wc);
    }

    let control_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            IPC_WINDOW_CLASS,
            w!("Live Wallpaper Control"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinstance.into()),
            None,
        )?
    };

    // 2. Register desktop host window class (attached behind desktop icons).
    let host_wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(host_wnd_proc),
        hInstance: hinstance.into(),
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW)? },
        lpszClassName: HOST_WINDOW_CLASS,
        ..Default::default()
    };
    unsafe {
        RegisterClassExW(&host_wc);
    }

    let screen = desktop::virtual_screen_rect();
    // WS_EX_NOREDIRECTIONBITMAP must be passed at window creation time so DWM composes
    // DirectComposition directly with zero GDI redirection bitmap overhead.
    let host_ex_style = WS_EX_TOOLWINDOW
        | WS_EX_NOACTIVATE
        | WS_EX_TRANSPARENT
        | WS_EX_NOREDIRECTIONBITMAP;
    let host_hwnd = unsafe {
        CreateWindowExW(
            host_ex_style,
            HOST_WINDOW_CLASS,
            HOST_WINDOW_TITLE,
            WS_POPUP,
            screen.left,
            screen.top,
            screen.right - screen.left,
            screen.bottom - screen.top,
            None,
            None,
            Some(hinstance.into()),
            None,
        )?
    };

    let client_rect = desktop::attach_to_desktop(host_hwnd, &desktop_host)?;
    let width = (client_rect.right - client_rect.left).max(1) as u32;
    let height = (client_rect.bottom - client_rect.top).max(1) as u32;

    let tray_icon = tray::TrayIcon::new(control_hwnd, "Live Wallpaper — Starting...")?;
    let taskbar_created_msg = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };

    let mut state = Box::new(DaemonState {
        config_path: opts.config_path.clone(),
        config,
        desktop_host,
        host_hwnd,
        control_hwnd,
        host_width: width,
        host_height: height,
        host_visible: true,
        player: None,
        tray: tray_icon,
        taskbar_created_msg,
        manual_pause: false,
        auto_pause: None,
        session_locked: false,
        display_off: false,
        render_timer_active: false,
        deep_sleep_timer_active: false,
        resume_position_secs: 0.0,
        total_frames_rendered: 0,
        last_error: None,
        no_pause: opts.no_pause,
        ipc_events_received: 0,
    });

    let state_ptr = (&mut *state as *mut DaemonState) as isize;
    unsafe {
        SetWindowLongPtrW(control_hwnd, GWLP_USERDATA, state_ptr);
        SetWindowLongPtrW(host_hwnd, GWLP_USERDATA, state_ptr);
        let _ = WTSRegisterSessionNotification(control_hwnd, NOTIFY_FOR_THIS_SESSION);
        let _ = SetTimer(Some(control_hwnd), TIMER_PAUSE_CHECK, PAUSE_CHECK_INTERVAL_MS, None);
    }

    state.refresh_auto_pause();

    if let Some(secs) = opts.duration_secs {
        let ms = secs.saturating_mul(1000).max(200);
        unsafe {
            let _ = SetTimer(Some(control_hwnd), TIMER_AUTO_EXIT, ms, None);
        }
    }

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    if let Some(ref report_path) = opts.report_path {
        let behind = desktop::is_behind_desktop_icons(state.host_hwnd, &state.desktop_host);
        let (ws_kb, priv_kb) = current_memory_kb();
        let summary = format!(
            "mode={:?}\nbehind_icons={}\nframes_rendered={}\npaused={}\ndeep_sleep={}\nstatus={}\nipc_events={}\nram_ws_kb={}\nram_private_kb={}\nerror={}\n",
            state.desktop_host.mode,
            behind,
            state.total_frames(),
            state.is_effectively_paused() || !state.has_configured_video(),
            state.player.is_none(),
            state.status_label(),
            state.ipc_events_received,
            ws_kb,
            priv_kb,
            state.current_error().unwrap_or("none"),
        );
        let _ = fs::write(report_path, summary);
    }

    unsafe {
        let _ = WTSUnRegisterSessionNotification(control_hwnd);
        let _ = KillTimer(Some(control_hwnd), TIMER_RENDER);
        let _ = KillTimer(Some(control_hwnd), TIMER_PAUSE_CHECK);
        let _ = KillTimer(Some(control_hwnd), TIMER_AUTO_EXIT);
        let _ = KillTimer(Some(control_hwnd), TIMER_DEEP_SLEEP);
        SetWindowLongPtrW(control_hwnd, GWLP_USERDATA, 0);
        SetWindowLongPtrW(host_hwnd, GWLP_USERDATA, 0);
        let _ = DestroyWindow(host_hwnd);
    }
    let host_copy = state.desktop_host;
    drop(state);
    desktop::refresh_desktop(&host_copy);
    Ok(())
}

unsafe extern "system" fn host_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let state_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut DaemonState;
    match msg {
        WM_NCHITTEST => LRESULT(HTTRANSPARENT),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE),
        WM_ERASEBKGND => LRESULT(1),
        WM_DISPLAYCHANGE => {
            if !state_ptr.is_null() {
                (*state_ptr).handle_display_change();
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe extern "system" fn control_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let state_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut DaemonState;

    if !state_ptr.is_null() {
        let state = &mut *state_ptr;
        if state.taskbar_created_msg != 0 && msg == state.taskbar_created_msg {
            state.handle_explorer_restart();
            return LRESULT(0);
        }
    }

    match msg {
        WM_TIMER if !state_ptr.is_null() => {
            let state = &mut *state_ptr;
            match wparam.0 {
                TIMER_RENDER => {
                    if let Some(ref mut p) = state.player {
                        let _ = p.tick();
                    }
                }
                TIMER_PAUSE_CHECK => {
                    state.refresh_auto_pause();
                }
                TIMER_DEEP_SLEEP => {
                    if state.auto_pause.is_some() {
                        state.enter_deep_sleep();
                    } else {
                        state.cancel_deep_sleep_timer();
                    }
                }
                TIMER_AUTO_EXIT => {
                    let _ = KillTimer(Some(hwnd), TIMER_AUTO_EXIT);
                    let _ = DestroyWindow(hwnd);
                }
                _ => {}
            }
            LRESULT(0)
        }
        player::WM_APP_MEDIA_EVENT if !state_ptr.is_null() => {
            let state = &mut *state_ptr;
            let event = wparam.0 as u32;
            let param1 = (lparam.0 as u64 & 0xFFFF_FFFF) as u32;
            if let Some(ref mut p) = state.player {
                p.handle_media_event(event, param1);
            }
            state.sync_playback_state();
            LRESULT(0)
        }
        tray::WM_APP_TRAY if !state_ptr.is_null() => {
            let state = &mut *state_ptr;
            let event = (lparam.0 as u32) & 0xFFFF;
            if event == WM_RBUTTONUP {
                tray::show_context_menu(
                    hwnd,
                    state.status_label(),
                    state.manual_pause,
                    state.config.muted,
                    is_autostart_enabled(),
                );
            } else if event == WM_LBUTTONDBLCLK {
                state.open_settings_ui();
            }
            LRESULT(0)
        }
        WM_COMMAND if !state_ptr.is_null() => {
            let state = &mut *state_ptr;
            let cmd = wparam.0 & 0xFFFF;
            match cmd {
                tray::CMD_TOGGLE_PAUSE => state.toggle_manual_pause(),
                tray::CMD_TOGGLE_MUTE => state.toggle_mute(),
                tray::CMD_OPEN_SETTINGS => state.open_settings_ui(),
                tray::CMD_TOGGLE_AUTOSTART => state.toggle_autostart(),
                tray::CMD_EXIT => {
                    let _ = DestroyWindow(hwnd);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_COPYDATA if !state_ptr.is_null() => {
            let state = &mut *state_ptr;
            if let Some(cmd) = decode_copydata(lparam) {
                state.ipc_events_received += 1;
                match cmd {
                    IpcCommand::ReloadConfig => state.reload_config(),
                    IpcCommand::TogglePause => state.toggle_manual_pause(),
                    IpcCommand::ToggleMute => state.toggle_mute(),
                    IpcCommand::Quit => {
                        let _ = DestroyWindow(hwnd);
                    }
                }
                return LRESULT(1);
            }
            LRESULT(0)
        }
        WM_WTSSESSION_CHANGE if !state_ptr.is_null() => {
            let state = &mut *state_ptr;
            match wparam.0 as u32 {
                WTS_SESSION_LOCK => {
                    state.session_locked = true;
                    state.refresh_auto_pause();
                }
                WTS_SESSION_UNLOCK => {
                    state.session_locked = false;
                    state.refresh_auto_pause();
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_POWERBROADCAST if !state_ptr.is_null() => {
            let state = &mut *state_ptr;
            match wparam.0 as u32 {
                PBT_APMSUSPEND => {
                    state.display_off = true;
                    state.refresh_auto_pause();
                }
                PBT_APMRESUMEAUTOMATIC => {
                    state.display_off = false;
                    state.refresh_auto_pause();
                }
                _ => {}
            }
            LRESULT(1)
        }
        WM_DISPLAYCHANGE if !state_ptr.is_null() => {
            (*state_ptr).handle_display_change();
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn main() {
    if let Err(err) = run() {
        eprintln!("wallpaper_daemon error: {err}");
        std::process::exit(1);
    }
}
