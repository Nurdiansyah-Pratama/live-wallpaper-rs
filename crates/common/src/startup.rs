use std::path::Path;
use windows::core::{w, PCWSTR, Result};
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ,
};

const RUN_SUBKEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const VALUE_NAME: PCWSTR = w!("LiveWallpaper");

pub fn is_autostart_enabled() -> bool {
    let mut key = HKEY::default();
    let opened = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, RUN_SUBKEY, Some(0), KEY_QUERY_VALUE, &mut key) };
    if opened.is_err() {
        return false;
    }
    let mut size: u32 = 0;
    let exists = unsafe { RegQueryValueExW(key, VALUE_NAME, None, None, None, Some(&mut size)) }.is_ok();
    unsafe {
        let _ = RegCloseKey(key);
    }
    exists && size > 2
}

pub fn set_autostart(enabled: bool, daemon_exe: &Path) -> Result<()> {
    let mut key = HKEY::default();
    unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, RUN_SUBKEY, Some(0), KEY_SET_VALUE, &mut key) }.ok()?;
    let res = if enabled {
        let cmd = format!("\"{}\"", daemon_exe.display());
        let wide: Vec<u16> = cmd.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = unsafe {
            std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * std::mem::size_of::<u16>())
        };
        unsafe { RegSetValueExW(key, VALUE_NAME, Some(0), REG_SZ, Some(bytes)) }.ok()
    } else {
        // Deleting a missing value is not an error.
        let _ = unsafe { RegDeleteValueW(key, VALUE_NAME) };
        Ok(())
    };
    unsafe {
        let _ = RegCloseKey(key);
    }
    res
}
