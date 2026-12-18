use std::mem::size_of;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, FindWindowW, SendMessageTimeoutW, HWND_MESSAGE, SMTO_ABORTIFHUNG, WM_COPYDATA,
};

/// Dedicated message-only window class owned by `wallpaper_daemon.exe` for zero-overhead IPC.
pub const IPC_WINDOW_CLASS: PCWSTR = w!("LiveWallpaperDaemonIpc");
/// Magic tag (`"LWP1"`) identifying our `WM_COPYDATA` frames.
pub const IPC_MAGIC: usize = 0x4C57_5031;
/// Single-instance named mutex for `wallpaper_daemon.exe`.
pub const DAEMON_MUTEX_NAME: PCWSTR = w!("Local\\LiveWallpaperDaemonSingleInstanceV1");

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IpcCommand {
    ReloadConfig = 1,
    TogglePause = 2,
    ToggleMute = 3,
    Quit = 4,
}

impl IpcCommand {
    pub fn from_u32(v: u32) -> Option<Self> {
        match v {
            1 => Some(Self::ReloadConfig),
            2 => Some(Self::TogglePause),
            3 => Some(Self::ToggleMute),
            4 => Some(Self::Quit),
            _ => None,
        }
    }
}

pub fn find_daemon_ipc_window() -> Option<HWND> {
    if let Ok(hwnd) = unsafe { FindWindowW(IPC_WINDOW_CLASS, None) } {
        if !hwnd.is_invalid() {
            return Some(hwnd);
        }
    }
    let hwnd = unsafe { FindWindowExW(Some(HWND_MESSAGE), None, IPC_WINDOW_CLASS, None) }.ok()?;
    if hwnd.is_invalid() {
        None
    } else {
        Some(hwnd)
    }
}

/// Sends a synchronous `WM_COPYDATA` command to the running daemon (2s timeout, never hangs UI).
pub fn send_command(cmd: IpcCommand) -> bool {
    let Some(target) = find_daemon_ipc_window() else {
        return false;
    };
    let mut payload: u32 = cmd as u32;
    let cds = COPYDATASTRUCT {
        dwData: IPC_MAGIC,
        cbData: size_of::<u32>() as u32,
        lpData: (&mut payload as *mut u32).cast(),
    };
    let mut result: usize = 0;
    let sent = unsafe {
        SendMessageTimeoutW(
            target,
            WM_COPYDATA,
            WPARAM(0),
            LPARAM(&cds as *const COPYDATASTRUCT as isize),
            SMTO_ABORTIFHUNG,
            2000,
            Some(&mut result),
        )
    };
    sent.0 != 0
}

/// Safely decodes a `WM_COPYDATA` payload received in the daemon's window procedure.
pub unsafe fn decode_copydata(lparam: LPARAM) -> Option<IpcCommand> {
    if lparam.0 == 0 {
        return None;
    }
    let cds = &*(lparam.0 as *const COPYDATASTRUCT);
    if cds.dwData != IPC_MAGIC || cds.cbData < size_of::<u32>() as u32 || cds.lpData.is_null() {
        return None;
    }
    let raw = *(cds.lpData as *const u32);
    IpcCommand::from_u32(raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_copydata_decode() {
        let mut val: u32 = IpcCommand::ReloadConfig as u32;
        let cds = COPYDATASTRUCT {
            dwData: IPC_MAGIC,
            cbData: size_of::<u32>() as u32,
            lpData: (&mut val as *mut u32).cast(),
        };
        let decoded = unsafe { decode_copydata(LPARAM(&cds as *const COPYDATASTRUCT as isize)) };
        assert_eq!(decoded, Some(IpcCommand::ReloadConfig));
    }
}
