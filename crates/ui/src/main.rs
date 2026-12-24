#![windows_subsystem = "windows"]

use std::mem::size_of;
use std::path::PathBuf;
use std::process::Command;
use wallpaper_common::config::{load_config_from, save_config_to, Config, ScaleMode};
use wallpaper_common::ipc::{send_command, IpcCommand};
use wallpaper_common::startup::{is_autostart_enabled, set_autostart};
use windows::core::{w, PCWSTR, Result};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateFontIndirectW, DeleteObject, COLOR_WINDOW, HBRUSH, HFONT,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{
    InitCommonControlsEx, ICC_BAR_CLASSES, ICC_STANDARD_CLASSES, INITCOMMONCONTROLSEX,
    TBM_SETPOS, TBM_SETRANGE, TBM_SETTICFREQ, TBS_AUTOTICKS, TBS_HORZ,
};
use windows::Win32::UI::HiDpi::{
    GetDpiForSystem, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FileOpenDialog, IFileOpenDialog, FOS_FILEMUSTEXIST, FOS_PATHMUSTEXIST, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetSystemMetrics, GetWindowLongPtrW, GetWindowTextLengthW, GetWindowTextW, KillTimer,
    LoadCursorW, LoadIconW, MessageBoxW, PostQuitMessage, RegisterClassExW, SendMessageW, SetTimer,
    SetWindowLongPtrW, SetWindowTextW, ShowWindow, SystemParametersInfoW, TranslateMessage,
    BM_GETCHECK, BM_SETCHECK, BS_AUTOCHECKBOX, BS_DEFPUSHBUTTON, BS_PUSHBUTTON, CBS_DROPDOWNLIST,
    CB_ADDSTRING, CB_GETCURSEL, CB_SETCURSEL, ES_AUTOHSCROLL, ES_READONLY, GWLP_USERDATA,
    IDC_ARROW, MB_ICONERROR, MB_OK, MSG, NONCLIENTMETRICSW, SM_CXSCREEN, SM_CYSCREEN,
    SPI_GETNONCLIENTMETRICS, SW_SHOW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLOSE, WM_COMMAND,
    WM_DESTROY, WM_HSCROLL, WM_SETFONT, WM_TIMER, WM_USER, WNDCLASSEXW, WS_BORDER, WS_CAPTION,
    WS_CHILD, WS_EX_CLIENTEDGE, WS_MINIMIZEBOX, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
};

const TBM_GETPOS: u32 = WM_USER;

const UI_WINDOW_CLASS: PCWSTR = w!("LiveWallpaperSettingsWindow");
const UI_WINDOW_TITLE: PCWSTR = w!("Live Wallpaper Settings");

const ID_EDIT_PATH: usize = 101;
const ID_BTN_BROWSE: usize = 102;
const ID_BTN_CLEAR: usize = 103;
const ID_CHK_MUTE: usize = 104;
const ID_SLIDER_VOL: usize = 105;
const ID_LBL_VOL: usize = 106;
const ID_CMB_FPS: usize = 107;
const ID_CMB_SCALE: usize = 108;
const ID_CHK_PAUSE_FS: usize = 109;
const ID_CHK_PAUSE_MAX: usize = 110;
const ID_CHK_PAUSE_BAT: usize = 111;
const ID_CHK_AUTOSTART: usize = 112;
const ID_BTN_APPLY: usize = 113;
const ID_BTN_CANCEL: usize = 114;

const TIMER_SMOKE_EXIT: usize = 99;
const BST_CHECKED_VAL: usize = 1;
const BST_UNCHECKED_VAL: usize = 0;

const FPS_OPTIONS: &[(u32, &str)] = &[
    (60, "60 FPS (Smooth)"),
    (30, "30 FPS (Balanced / Low Power)"),
    (24, "24 FPS (Ultra Light)"),
    (0, "Auto (60 FPS)"),
];

const SCALE_OPTIONS: &[(ScaleMode, &str)] = &[
    (ScaleMode::Fill, "Fill (Cover screen, crop overflow)"),
    (ScaleMode::Fit, "Fit (Keep full video, letterbox)"),
    (ScaleMode::Stretch, "Stretch (Ignore aspect ratio)"),
];

struct UiState {
    config_path: PathBuf,
    font: HFONT,
    edit_path: HWND,
    chk_mute: HWND,
    slider_vol: HWND,
    lbl_vol: HWND,
    cmb_fps: HWND,
    cmb_scale: HWND,
    chk_pause_fs: HWND,
    chk_pause_max: HWND,
    chk_pause_bat: HWND,
    chk_autostart: HWND,
}

struct UiCli {
    config_path: PathBuf,
    smoke_exit_ms: Option<u32>,
}

fn parse_cli() -> UiCli {
    let mut cli = UiCli {
        config_path: wallpaper_common::config::config_path(),
        smoke_exit_ms: None,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--config" => {
                if let Some(p) = args.next() {
                    cli.config_path = PathBuf::from(p);
                }
            }
            "--smoke-exit" => {
                if let Some(ms) = args.next().and_then(|s| s.parse::<u32>().ok()) {
                    cli.smoke_exit_ms = Some(ms);
                }
            }
            _ => {}
        }
    }
    cli
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn create_ui_font() -> HFONT {
    let mut ncm = NONCLIENTMETRICSW {
        cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
        ..Default::default()
    };
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETNONCLIENTMETRICS,
            ncm.cbSize,
            Some((&mut ncm as *mut NONCLIENTMETRICSW).cast()),
            Default::default(),
        )
    };
    if ok.is_ok() {
        unsafe { CreateFontIndirectW(&ncm.lfMessageFont) }
    } else {
        HFONT::default()
    }
}

fn scale(v: i32, dpi: u32) -> i32 {
    (v * dpi as i32 + 48) / 96
}

fn set_font(hwnd: HWND, font: HFONT) {
    if !font.is_invalid() {
        unsafe {
            SendMessageW(hwnd, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
        }
    }
}

fn set_checked(hwnd: HWND, checked: bool) {
    unsafe {
        SendMessageW(
            hwnd,
            BM_SETCHECK,
            Some(WPARAM(if checked { BST_CHECKED_VAL } else { BST_UNCHECKED_VAL })),
            Some(LPARAM(0)),
        );
    }
}

fn is_checked(hwnd: HWND) -> bool {
    let r = unsafe { SendMessageW(hwnd, BM_GETCHECK, Some(WPARAM(0)), Some(LPARAM(0))) };
    r.0 as usize == BST_CHECKED_VAL
}

fn get_text(hwnd: HWND) -> String {
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    if len <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; (len + 1) as usize];
    let copied = unsafe { GetWindowTextW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..copied.max(0) as usize])
}

fn pick_video_file(owner: HWND) -> Option<String> {
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let filters = [
            COMDLG_FILTERSPEC {
                pszName: w!("Video Files (*.mp4, *.mkv, *.webm, *.mov, *.wmv)"),
                pszSpec: w!("*.mp4;*.m4v;*.mkv;*.webm;*.mov;*.wmv;*.avi"),
            },
            COMDLG_FILTERSPEC {
                pszName: w!("All Files (*.*)"),
                pszSpec: w!("*.*"),
            },
        ];
        let _ = dialog.SetFileTypes(&filters);
        let _ = dialog.SetTitle(w!("Select Live Wallpaper Video"));
        if let Ok(opts) = dialog.GetOptions() {
            let _ = dialog.SetOptions(opts | FOS_FILEMUSTEXIST | FOS_PATHMUSTEXIST);
        }
        if dialog.Show(Some(owner)).is_err() {
            return None;
        }
        let item = dialog.GetResult().ok()?;
        let pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = pwstr.to_string().ok();
        CoTaskMemFree(Some(pwstr.0.cast()));
        path
    }
}

fn daemon_exe_path() -> Option<PathBuf> {
    let ui_exe = std::env::current_exe().ok()?;
    let candidate = ui_exe.parent()?.join("wallpaper_daemon.exe");
    if candidate.exists() {
        Some(candidate)
    } else {
        None
    }
}

fn update_volume_label(state: &UiState) {
    let pos = unsafe { SendMessageW(state.slider_vol, TBM_GETPOS, Some(WPARAM(0)), Some(LPARAM(0))) }.0;
    let pct = pos.clamp(0, 100);
    let txt = to_wide(&format!("{pct}%"));
    unsafe {
        let _ = SetWindowTextW(state.lbl_vol, PCWSTR(txt.as_ptr()));
    }
}

fn apply_and_close(hwnd: HWND, state: &UiState) {
    let path_str = get_text(state.edit_path).trim().to_string();
    let vol_pos = unsafe { SendMessageW(state.slider_vol, TBM_GETPOS, Some(WPARAM(0)), Some(LPARAM(0))) }.0;
    let fps_idx = unsafe { SendMessageW(state.cmb_fps, CB_GETCURSEL, Some(WPARAM(0)), Some(LPARAM(0))) }.0 as usize;
    let scale_idx = unsafe { SendMessageW(state.cmb_scale, CB_GETCURSEL, Some(WPARAM(0)), Some(LPARAM(0))) }.0 as usize;

    let cfg = Config {
        video_path: if path_str.is_empty() { None } else { Some(path_str) },
        muted: is_checked(state.chk_mute),
        volume: (vol_pos.clamp(0, 100) as f32) / 100.0,
        fps_limit: FPS_OPTIONS.get(fps_idx).map(|(v, _)| *v).unwrap_or(60),
        scale_mode: SCALE_OPTIONS.get(scale_idx).map(|(m, _)| *m).unwrap_or(ScaleMode::Fill),
        pause_on_fullscreen: is_checked(state.chk_pause_fs),
        pause_on_maximized: is_checked(state.chk_pause_max),
        pause_on_battery: is_checked(state.chk_pause_bat),
    };

    if let Err(err) = save_config_to(&state.config_path, &cfg) {
        let msg = to_wide(&format!("Failed to save config.json:\n{err}"));
        unsafe {
            MessageBoxW(Some(hwnd), PCWSTR(msg.as_ptr()), UI_WINDOW_TITLE, MB_OK | MB_ICONERROR);
        }
        return;
    }

    if let Some(daemon_exe) = daemon_exe_path() {
        let _ = set_autostart(is_checked(state.chk_autostart), &daemon_exe);
        // Signal the running daemon via WM_COPYDATA, or start it if not running yet.
        if !send_command(IpcCommand::ReloadConfig) {
            let _ = Command::new(daemon_exe).spawn();
        }
    } else {
        let _ = send_command(IpcCommand::ReloadConfig);
    }

    // Exit immediately so UI consumes 0 MB RAM in the background.
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}

fn create_child(
    hinst: HINSTANCE,
    parent: HWND,
    class: PCWSTR,
    text: &str,
    style: WINDOW_STYLE,
    ex_style: WINDOW_EX_STYLE,
    x: i32,
    y: i32,
    w_px: i32,
    h_px: i32,
    id: usize,
    font: HFONT,
) -> Result<HWND> {
    let wide = to_wide(text);
    let hwnd = unsafe {
        CreateWindowExW(
            ex_style,
            class,
            PCWSTR(wide.as_ptr()),
            WS_CHILD | WS_VISIBLE | style,
            x,
            y,
            w_px,
            h_px,
            Some(parent),
            Some(windows::Win32::UI::WindowsAndMessaging::HMENU(id as *mut core::ffi::c_void)),
            Some(hinst),
            None,
        )?
    };
    set_font(hwnd, font);
    Ok(hwnd)
}

fn run() -> Result<()> {
    let cli = parse_cli();

    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let icc = INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_STANDARD_CLASSES | ICC_BAR_CLASSES,
        };
        let _ = InitCommonControlsEx(&icc);
    }

    let res = run_ui(&cli);

    unsafe {
        CoUninitialize();
    }
    res
}

fn run_ui(cli: &UiCli) -> Result<()> {
    let cfg = load_config_from(&cli.config_path);
    let hmod = unsafe { GetModuleHandleW(None)? };
    let hinst: HINSTANCE = hmod.into();
    let dpi = unsafe { GetDpiForSystem() }.max(96);
    let s = |v: i32| scale(v, dpi);

    let app_icon = unsafe { LoadIconW(Some(hinst), PCWSTR(1 as *const u16)) }.unwrap_or_default();
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinst,
        hIcon: app_icon,
        hIconSm: app_icon,
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW)? },
        hbrBackground: HBRUSH((COLOR_WINDOW.0 + 1) as *mut core::ffi::c_void),
        lpszClassName: UI_WINDOW_CLASS,
        ..Default::default()
    };
    unsafe {
        RegisterClassExW(&wc);
    }

    let win_w = s(520);
    let win_h = s(400);
    let screen_w = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let screen_h = unsafe { GetSystemMetrics(SM_CYSCREEN) };
    let pos_x = ((screen_w - win_w) / 2).max(0);
    let pos_y = ((screen_h - win_h) / 2).max(0);

    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            UI_WINDOW_CLASS,
            UI_WINDOW_TITLE,
            WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
            pos_x,
            pos_y,
            win_w,
            win_h,
            None,
            None,
            Some(hinst),
            None,
        )?
    };

    let font = create_ui_font();
    let mut y = s(18);
    let pad = s(18);

    // Video file picker row
    let _ = create_child(hinst, hwnd, w!("STATIC"), "Video File (.mp4 / .mkv / .webm):", WINDOW_STYLE(0), WINDOW_EX_STYLE(0), pad, y, s(460), s(20), 0, font)?;
    y += s(24);
    let edit_path = create_child(
        hinst,
        hwnd,
        w!("EDIT"),
        cfg.video_path.as_deref().unwrap_or(""),
        WINDOW_STYLE(ES_AUTOHSCROLL as u32 | ES_READONLY as u32) | WS_BORDER | WS_TABSTOP,
        WS_EX_CLIENTEDGE,
        pad,
        y,
        s(312),
        s(26),
        ID_EDIT_PATH,
        font,
    )?;
    let _ = create_child(hinst, hwnd, w!("BUTTON"), "Browse...", WINDOW_STYLE(BS_PUSHBUTTON as u32) | WS_TABSTOP, WINDOW_EX_STYLE(0), pad + s(320), y, s(82), s(26), ID_BTN_BROWSE, font)?;
    let _ = create_child(hinst, hwnd, w!("BUTTON"), "Clear", WINDOW_STYLE(BS_PUSHBUTTON as u32) | WS_TABSTOP, WINDOW_EX_STYLE(0), pad + s(408), y, s(60), s(26), ID_BTN_CLEAR, font)?;

    // Audio controls
    y += s(40);
    let chk_mute = create_child(hinst, hwnd, w!("BUTTON"), "Mute video audio", WINDOW_STYLE(BS_AUTOCHECKBOX as u32) | WS_TABSTOP, WINDOW_EX_STYLE(0), pad, y, s(170), s(22), ID_CHK_MUTE, font)?;
    set_checked(chk_mute, cfg.muted);

    let _ = create_child(hinst, hwnd, w!("STATIC"), "Volume:", WINDOW_STYLE(0), WINDOW_EX_STYLE(0), pad + s(185), y + s(2), s(52), s(20), 0, font)?;
    let slider_vol = create_child(
        hinst,
        hwnd,
        w!("msctls_trackbar32"),
        "",
        WINDOW_STYLE(TBS_HORZ | TBS_AUTOTICKS) | WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        pad + s(240),
        y - s(2),
        s(182),
        s(28),
        ID_SLIDER_VOL,
        font,
    )?;
    let vol_pct = (cfg.volume.clamp(0.0, 1.0) * 100.0).round() as isize;
    unsafe {
        SendMessageW(slider_vol, TBM_SETRANGE, Some(WPARAM(1)), Some(LPARAM(100 << 16)));
        SendMessageW(slider_vol, TBM_SETTICFREQ, Some(WPARAM(10)), Some(LPARAM(0)));
        SendMessageW(slider_vol, TBM_SETPOS, Some(WPARAM(1)), Some(LPARAM(vol_pct)));
    }
    let lbl_vol = create_child(hinst, hwnd, w!("STATIC"), &format!("{vol_pct}%"), WINDOW_STYLE(0), WINDOW_EX_STYLE(0), pad + s(428), y + s(2), s(42), s(20), ID_LBL_VOL, font)?;

    // FPS Limit + Scale Mode
    y += s(40);
    let _ = create_child(hinst, hwnd, w!("STATIC"), "FPS Limit:", WINDOW_STYLE(0), WINDOW_EX_STYLE(0), pad, y + s(3), s(90), s(20), 0, font)?;
    let cmb_fps = create_child(hinst, hwnd, w!("COMBOBOX"), "", WINDOW_STYLE(CBS_DROPDOWNLIST as u32) | WS_TABSTOP, WINDOW_EX_STYLE(0), pad + s(96), y, s(170), s(160), ID_CMB_FPS, font)?;
    for (_, label) in FPS_OPTIONS {
        let wlbl = to_wide(label);
        unsafe {
            SendMessageW(cmb_fps, CB_ADDSTRING, Some(WPARAM(0)), Some(LPARAM(wlbl.as_ptr() as isize)));
        }
    }
    let fps_sel = FPS_OPTIONS.iter().position(|(v, _)| *v == cfg.fps_limit).unwrap_or(0);
    unsafe {
        SendMessageW(cmb_fps, CB_SETCURSEL, Some(WPARAM(fps_sel)), Some(LPARAM(0)));
    }

    y += s(34);
    let _ = create_child(hinst, hwnd, w!("STATIC"), "Scale Mode:", WINDOW_STYLE(0), WINDOW_EX_STYLE(0), pad, y + s(3), s(90), s(20), 0, font)?;
    let cmb_scale = create_child(hinst, hwnd, w!("COMBOBOX"), "", WINDOW_STYLE(CBS_DROPDOWNLIST as u32) | WS_TABSTOP, WINDOW_EX_STYLE(0), pad + s(96), y, s(372), s(160), ID_CMB_SCALE, font)?;
    for (_, label) in SCALE_OPTIONS {
        let wlbl = to_wide(label);
        unsafe {
            SendMessageW(cmb_scale, CB_ADDSTRING, Some(WPARAM(0)), Some(LPARAM(wlbl.as_ptr() as isize)));
        }
    }
    let scale_sel = SCALE_OPTIONS.iter().position(|(m, _)| *m == cfg.scale_mode).unwrap_or(0);
    unsafe {
        SendMessageW(cmb_scale, CB_SETCURSEL, Some(WPARAM(scale_sel)), Some(LPARAM(0)));
    }

    // Smart Auto-Pause options
    y += s(42);
    let chk_pause_fs = create_child(hinst, hwnd, w!("BUTTON"), "Smart Pause on fullscreen apps and games (~0% GPU)", WINDOW_STYLE(BS_AUTOCHECKBOX as u32) | WS_TABSTOP, WINDOW_EX_STYLE(0), pad, y, s(460), s(22), ID_CHK_PAUSE_FS, font)?;
    set_checked(chk_pause_fs, cfg.pause_on_fullscreen);

    y += s(26);
    let chk_pause_max = create_child(hinst, hwnd, w!("BUTTON"), "Smart Pause when a window is maximized", WINDOW_STYLE(BS_AUTOCHECKBOX as u32) | WS_TABSTOP, WINDOW_EX_STYLE(0), pad, y, s(460), s(22), ID_CHK_PAUSE_MAX, font)?;
    set_checked(chk_pause_max, cfg.pause_on_maximized);

    y += s(26);
    let chk_pause_bat = create_child(hinst, hwnd, w!("BUTTON"), "Pause automatically when running on battery", WINDOW_STYLE(BS_AUTOCHECKBOX as u32) | WS_TABSTOP, WINDOW_EX_STYLE(0), pad, y, s(460), s(22), ID_CHK_PAUSE_BAT, font)?;
    set_checked(chk_pause_bat, cfg.pause_on_battery);

    y += s(30);
    let chk_autostart = create_child(hinst, hwnd, w!("BUTTON"), "Start Live Wallpaper with Windows", WINDOW_STYLE(BS_AUTOCHECKBOX as u32) | WS_TABSTOP, WINDOW_EX_STYLE(0), pad, y, s(460), s(22), ID_CHK_AUTOSTART, font)?;
    set_checked(chk_autostart, is_autostart_enabled());

    // Bottom buttons
    y += s(38);
    let _ = create_child(hinst, hwnd, w!("BUTTON"), "Apply && Close", WINDOW_STYLE(BS_DEFPUSHBUTTON as u32) | WS_TABSTOP, WINDOW_EX_STYLE(0), pad + s(258), y, s(116), s(30), ID_BTN_APPLY, font)?;
    let _ = create_child(hinst, hwnd, w!("BUTTON"), "Cancel", WINDOW_STYLE(BS_PUSHBUTTON as u32) | WS_TABSTOP, WINDOW_EX_STYLE(0), pad + s(382), y, s(86), s(30), ID_BTN_CANCEL, font)?;

    let mut state = Box::new(UiState {
        config_path: cli.config_path.clone(),
        font,
        edit_path,
        chk_mute,
        slider_vol,
        lbl_vol,
        cmb_fps,
        cmb_scale,
        chk_pause_fs,
        chk_pause_max,
        chk_pause_bat,
        chk_autostart,
    });

    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&mut *state as *mut UiState) as isize);
        if let Some(ms) = cli.smoke_exit_ms {
            let _ = SetTimer(Some(hwnd), TIMER_SMOKE_EXIT, ms.max(50), None);
        } else {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
    }

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        if !state.font.is_invalid() {
            let _ = DeleteObject(state.font.into());
        }
    }
    Ok(())
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let state_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut UiState;
    match msg {
        WM_COMMAND if !state_ptr.is_null() => {
            let state = &*state_ptr;
            let id = wparam.0 & 0xFFFF;
            match id {
                ID_BTN_BROWSE => {
                    if let Some(picked) = pick_video_file(hwnd) {
                        let wpath = to_wide(&picked);
                        let _ = SetWindowTextW(state.edit_path, PCWSTR(wpath.as_ptr()));
                    }
                }
                ID_BTN_CLEAR => {
                    let _ = SetWindowTextW(state.edit_path, w!(""));
                }
                ID_BTN_APPLY => apply_and_close(hwnd, state),
                ID_BTN_CANCEL => {
                    let _ = DestroyWindow(hwnd);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_HSCROLL if !state_ptr.is_null() => {
            update_volume_label(&*state_ptr);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_SMOKE_EXIT => {
            let _ = KillTimer(Some(hwnd), TIMER_SMOKE_EXIT);
            let _ = DestroyWindow(hwnd);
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
        let msg = to_wide(&format!("Live Wallpaper UI failed to start:\n{err}"));
        unsafe {
            MessageBoxW(None, PCWSTR(msg.as_ptr()), UI_WINDOW_TITLE, MB_OK | MB_ICONERROR);
        }
        std::process::exit(1);
    }
}
