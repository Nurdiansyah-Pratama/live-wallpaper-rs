use windows::core::{w, Error, Result};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    MapWindowPoints, RedrawWindow, RDW_ALLCHILDREN, RDW_ERASE, RDW_INVALIDATE, RDW_UPDATENOW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, FindWindowW, GetParent, GetSystemMetrics, GetWindow,
    GetWindowLongW, SetParent, SetWindowLongW, SetWindowPos, SendMessageTimeoutW, ShowWindow,
    GWL_EXSTYLE, GWL_STYLE, GW_HWNDNEXT, GW_HWNDPREV, HWND_BOTTOM, SMTO_NORMAL,
    SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_SHOWNOACTIVATE, WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS,
    WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP,
    WS_VISIBLE,
};

const WM_SPAWN_WORKERW: u32 = 0x052C;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopMode {
    /// Windows 11 24H2+ (Build 26100+): SHELLDLL_DefView and WorkerW are direct children of Progman.
    Win11RaisedDesktop,
    /// Windows 10 & Windows 11 <= 23H2: WorkerW is a top-level sibling behind the WorkerW holding SHELLDLL_DefView.
    ClassicWorkerW,
}

#[derive(Debug, Clone, Copy)]
pub struct DesktopHost {
    pub mode: DesktopMode,
    pub progman: HWND,
    pub defview: HWND,
    pub workerw: HWND,
    /// The window that becomes the Win32 parent of our wallpaper host window.
    pub parent: HWND,
    /// For Raised Desktop: insert our window immediately after this sibling (strictly below SHELLDLL_DefView, above WorkerW).
    pub insert_after: Option<HWND>,
    /// True when Progman uses WS_EX_NOREDIRECTIONBITMAP (Windows 11 24H2+).
    pub raised_compositor: bool,
}

/// Resolves the Windows desktop hierarchy and spawns `WorkerW` via `0x052C`,
/// supporting both Windows 11 24H2+ Raised Desktop and Classic Windows 10/11 <= 23H2.
pub fn resolve_desktop_host() -> Result<DesktopHost> {
    let progman = unsafe { FindWindowW(w!("Progman"), None)? };

    // Trigger Explorer to ensure the desktop WorkerW layer exists.
    let mut _result: usize = 0;
    unsafe {
        let _ = SendMessageTimeoutW(
            progman,
            WM_SPAWN_WORKERW,
            WPARAM(0x000D),
            LPARAM(1),
            SMTO_NORMAL,
            1000,
            Some(&mut _result),
        );
    }

    // Path 1: Windows 11 24H2+ Raised Desktop — SHELLDLL_DefView and WorkerW are direct children of Progman.
    let direct_defview = unsafe { FindWindowExW(Some(progman), None, w!("SHELLDLL_DefView"), None) }.ok();
    let direct_workerw = unsafe { FindWindowExW(Some(progman), None, w!("WorkerW"), None) }.ok();

    if let (Some(defview), Some(workerw)) = (direct_defview, direct_workerw) {
        let progman_ex = unsafe { GetWindowLongW(progman, GWL_EXSTYLE) } as u32;
        let raised_compositor = (progman_ex & WS_EX_NOREDIRECTIONBITMAP.0) != 0;

        // Place strictly behind SHELLDLL_DefView (and any overlays above WorkerW) while staying above WorkerW itself.
        let prev_of_workerw = unsafe { GetWindow(workerw, GW_HWNDPREV) }.ok();
        let insert_after = prev_of_workerw
            .filter(|&h| !h.is_invalid() && h != workerw)
            .or(Some(defview));

        return Ok(DesktopHost {
            mode: DesktopMode::Win11RaisedDesktop,
            progman,
            defview,
            workerw,
            parent: progman,
            insert_after,
            raised_compositor,
        });
    }

    // Fallback trigger for older Windows builds that expect wParam=0, lParam=0.
    unsafe {
        let _ = SendMessageTimeoutW(
            progman,
            WM_SPAWN_WORKERW,
            WPARAM(0),
            LPARAM(0),
            SMTO_NORMAL,
            1000,
            Some(&mut _result),
        );
    }

    // Path 2: Classic Windows 10 / Windows 11 <= 23H2 — enumerate top-level windows to locate SHELLDLL_DefView
    // and grab the WorkerW sibling immediately after it.
    let mut found = ClassicSearch::default();
    unsafe {
        let _ = EnumWindows(
            Some(enum_classic_workerw),
            LPARAM(&mut found as *mut ClassicSearch as isize),
        );
    }

    if !found.workerw.is_invalid() {
        return Ok(DesktopHost {
            mode: DesktopMode::ClassicWorkerW,
            progman,
            defview: found.defview,
            workerw: found.workerw,
            parent: found.workerw,
            insert_after: Some(HWND_BOTTOM),
            raised_compositor: false,
        });
    }

    Err(Error::from_win32())
}

#[derive(Default)]
struct ClassicSearch {
    defview: HWND,
    workerw: HWND,
}

unsafe extern "system" fn enum_classic_workerw(top_hwnd: HWND, lparam: LPARAM) -> windows::core::BOOL {
    let state = &mut *(lparam.0 as *mut ClassicSearch);
    if let Ok(defview) = FindWindowExW(Some(top_hwnd), None, w!("SHELLDLL_DefView"), None) {
        if !defview.is_invalid() {
            state.defview = defview;
            if let Ok(workerw) = FindWindowExW(None, Some(top_hwnd), w!("WorkerW"), None) {
                if !workerw.is_invalid() {
                    state.workerw = workerw;
                    return false.into();
                }
            }
        }
    }
    true.into()
}

/// Returns the full virtual desktop rectangle in physical screen coordinates (supports multi-monitor).
pub fn virtual_screen_rect() -> RECT {
    unsafe {
        let left = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let top = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let width = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let height = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        RECT {
            left,
            top,
            right: left + width,
            bottom: top + height,
        }
    }
}

/// Maps the full virtual desktop rect into `parent`'s client coordinates.
pub fn rect_in_parent_client(parent: HWND, screen_rect: RECT) -> RECT {
    let mut pts = [
        POINT {
            x: screen_rect.left,
            y: screen_rect.top,
        },
        POINT {
            x: screen_rect.right,
            y: screen_rect.bottom,
        },
    ];
    unsafe {
        let _ = MapWindowPoints(None, Some(parent), &mut pts);
    }
    RECT {
        left: pts[0].x,
        top: pts[0].y,
        right: pts[1].x,
        bottom: pts[1].y,
    }
}

/// Attaches `hwnd` behind desktop icons while preserving full icon click/drag interactivity.
pub fn attach_to_desktop(hwnd: HWND, host: &DesktopHost) -> Result<RECT> {
    unsafe {
        // Update styles to a non-activating, click-through child window.
        let mut style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        style &= !WS_POPUP.0;
        style |= WS_CHILD.0 | WS_VISIBLE.0 | WS_CLIPSIBLINGS.0 | WS_CLIPCHILDREN.0;
        SetWindowLongW(hwnd, GWL_STYLE, style as i32);

        let mut ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        ex_style |= WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0 | WS_EX_TRANSPARENT.0;
        if host.raised_compositor {
            // DirectComposition child window inside Progman (24H2+): use WS_EX_NOREDIRECTIONBITMAP
            // so DWM composes the DXGI swap chain directly with zero GDI bitmap overhead.
            ex_style |= WS_EX_NOREDIRECTIONBITMAP.0;
        }
        SetWindowLongW(hwnd, GWL_EXSTYLE, ex_style as i32);

        let _ = SetParent(hwnd, Some(host.parent))?;
        let client_rect = position_to_virtual_desktop(hwnd, host)?;
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        Ok(client_rect)
    }
}

/// Resizes and places `hwnd` to cover the entire virtual desktop at the exact Z-order behind desktop icons.
pub fn position_to_virtual_desktop(hwnd: HWND, host: &DesktopHost) -> Result<RECT> {
    let screen = virtual_screen_rect();
    let local = rect_in_parent_client(host.parent, screen);
    let width = local.right - local.left;
    let height = local.bottom - local.top;

    // On Raised Desktop, recalculate the sibling directly above WorkerW (skipping ourselves if already placed).
    let insert_after = match host.mode {
        DesktopMode::Win11RaisedDesktop => {
            let mut prev = unsafe { GetWindow(host.workerw, GW_HWNDPREV) }.ok();
            if prev == Some(hwnd) {
                prev = unsafe { GetWindow(hwnd, GW_HWNDPREV) }.ok();
            }
            prev.filter(|&h| !h.is_invalid() && h != hwnd && h != host.workerw)
                .or(host.insert_after)
                .unwrap_or(host.defview)
        }
        DesktopMode::ClassicWorkerW => HWND_BOTTOM,
    };

    unsafe {
        SetWindowPos(
            hwnd,
            Some(insert_after),
            local.left,
            local.top,
            width,
            height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_FRAMECHANGED,
        )?;
    }
    Ok(local)
}

/// Verifies at runtime that `hwnd` is parented correctly and sits strictly behind `SHELLDLL_DefView`.
pub fn is_behind_desktop_icons(hwnd: HWND, host: &DesktopHost) -> bool {
    let current_parent = unsafe { GetParent(hwnd) }.unwrap_or_default();
    if current_parent != host.parent {
        return false;
    }
    match host.mode {
        DesktopMode::ClassicWorkerW => true,
        DesktopMode::Win11RaisedDesktop => {
            // Walk Z-order downward from SHELLDLL_DefView; our window must appear below it.
            let mut cursor = unsafe { GetWindow(host.defview, GW_HWNDNEXT) }.ok();
            while let Some(h) = cursor {
                if h.is_invalid() {
                    break;
                }
                if h == hwnd {
                    return true;
                }
                cursor = unsafe { GetWindow(h, GW_HWNDNEXT) }.ok();
            }
            false
        }
    }
}

/// Forces Explorer to repaint the static wallpaper after our host window closes.
pub fn refresh_desktop(host: &DesktopHost) {
    unsafe {
        let flags = RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_UPDATENOW;
        let _ = RedrawWindow(Some(host.workerw), None, None, flags);
        let _ = RedrawWindow(Some(host.progman), None, None, flags);
    }
}
