use std::mem::size_of;
use windows::core::{w, PCWSTR, Result};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HBITMAP,
};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos,
    LoadIconW, PostMessageW, SetForegroundWindow, TrackPopupMenu, HICON, ICONINFO, IDI_APPLICATION,
    MF_CHECKED, MF_GRAYED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, TPM_BOTTOMALIGN, TPM_LEFTALIGN,
    TPM_RIGHTBUTTON, WM_APP, WM_NULL,
};

pub const WM_APP_TRAY: u32 = WM_APP + 10;
const TRAY_ICON_ID: u32 = 1;

pub const CMD_TOGGLE_PAUSE: usize = 1001;
pub const CMD_TOGGLE_MUTE: usize = 1002;
pub const CMD_OPEN_SETTINGS: usize = 1003;
pub const CMD_TOGGLE_AUTOSTART: usize = 1004;
pub const CMD_EXIT: usize = 1005;

pub struct TrayIcon {
    hwnd: HWND,
    icon: HICON,
    owns_icon: bool,
    last_tip: String,
}

impl TrayIcon {
    pub fn new(hwnd: HWND, initial_tip: &str) -> Result<Self> {
        let (icon, owns_icon) = match create_custom_tray_icon() {
            Some(ic) => (ic, true),
            None => (unsafe { LoadIconW(None, IDI_APPLICATION)? }, false),
        };
        let tray = Self {
            hwnd,
            icon,
            owns_icon,
            last_tip: initial_tip.to_string(),
        };
        tray.add_to_shell(initial_tip);
        Ok(tray)
    }

    fn build_nid(&self, tip: &str) -> NOTIFYICONDATAW {
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ICON_ID,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_APP_TRAY,
            hIcon: self.icon,
            ..Default::default()
        };
        let wide: Vec<u16> = tip.encode_utf16().take(127).collect();
        nid.szTip[..wide.len()].copy_from_slice(&wide);
        nid
    }

    fn add_to_shell(&self, tip: &str) {
        let nid = self.build_nid(tip);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_ADD, &nid);
        }
    }

    pub fn recreate(&self) {
        self.add_to_shell(&self.last_tip);
    }

    pub fn set_tooltip(&mut self, tip: &str) {
        if self.last_tip == tip {
            return;
        }
        self.last_tip = tip.to_string();
        let nid = self.build_nid(tip);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        let nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ICON_ID,
            ..Default::default()
        };
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            if self.owns_icon && !self.icon.is_invalid() {
                let _ = DestroyIcon(self.icon);
            }
        }
    }
}

pub fn show_context_menu(
    hwnd: HWND,
    status_label: &str,
    is_paused: bool,
    is_muted: bool,
    autostart_on: bool,
) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        let status_wide: Vec<u16> = format!("Live Wallpaper — {status_label}")
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let _ = AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, PCWSTR(status_wide.as_ptr()));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());

        let pause_text = if is_paused { w!("Resume") } else { w!("Pause") };
        let _ = AppendMenuW(menu, MF_STRING, CMD_TOGGLE_PAUSE, pause_text);

        let mute_flag = if is_muted { MF_CHECKED } else { MF_UNCHECKED };
        let _ = AppendMenuW(menu, MF_STRING | mute_flag, CMD_TOGGLE_MUTE, w!("Mute Audio"));

        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_SETTINGS, w!("Open Settings..."));

        let auto_flag = if autostart_on { MF_CHECKED } else { MF_UNCHECKED };
        let _ = AppendMenuW(
            menu,
            MF_STRING | auto_flag,
            CMD_TOGGLE_AUTOSTART,
            w!("Start with Windows"),
        );

        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, CMD_EXIT, w!("Exit"));

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let _ = TrackPopupMenu(
            menu,
            TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            Some(0),
            hwnd,
            None,
        );
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
    }
}

/// Programmatically draws a crisp 32x32 rounded tile with a white play triangle (zero external asset files).
fn create_custom_tray_icon() -> Option<HICON> {
    const SIZE: i32 = 32;
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: SIZE,
            biHeight: -SIZE, // top-down DIB
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut bits_ptr: *mut core::ffi::c_void = std::ptr::null_mut();
    let color_bmp: HBITMAP =
        unsafe { CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0) }.ok()?;
    if bits_ptr.is_null() {
        unsafe {
            let _ = DeleteObject(color_bmp.into());
        }
        return None;
    }

    let pixels = unsafe { std::slice::from_raw_parts_mut(bits_ptr as *mut u32, (SIZE * SIZE) as usize) };
    for y in 0..SIZE {
        for x in 0..SIZE {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;
            // Rounded square badge (margin 2px, corner radius 7px)
            let dx = (fx - 16.0).abs() - 7.0;
            let dy = (fy - 16.0).abs() - 7.0;
            let dist = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt() - 7.0;
            if dist > 0.5 {
                pixels[(y * SIZE + x) as usize] = 0x0000_0000;
                continue;
            }
            // Play triangle inside x in [12..23], symmetric around y = 16
            let in_play = fx >= 12.0 && fx <= 23.0 && (fy - 16.0).abs() <= (23.0 - fx) * 0.62;
            let argb = if in_play {
                0xFFFF_FFFF // crisp white play icon
            } else {
                // Smooth cyan-to-indigo gradient (BGRA in memory => 0xAARRGGBB as u32 LE)
                let t = ((fx + fy) / 64.0).clamp(0.0, 1.0);
                let r = (22.0 + t * 24.0) as u32;
                let g = (110.0 + (1.0 - t) * 75.0) as u32;
                let b = (210.0 + t * 35.0) as u32;
                (0xFF << 24) | (r << 16) | (g << 8) | b
            };
            pixels[(y * SIZE + x) as usize] = argb;
        }
    }

    let mask_bmp = unsafe { CreateBitmap(SIZE, SIZE, 1, 1, None) };
    let info = ICONINFO {
        fIcon: true.into(),
        xHotspot: 0,
        yHotspot: 0,
        hbmMask: mask_bmp,
        hbmColor: color_bmp,
    };
    let hicon = unsafe { CreateIconIndirect(&info) }.ok();
    unsafe {
        let _ = DeleteObject(color_bmp.into());
        let _ = DeleteObject(mask_bmp.into());
    }
    hicon
}
