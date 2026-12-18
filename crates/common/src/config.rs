use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScaleMode {
    /// Covers the entire screen while preserving aspect ratio (crops overflow).
    Fill,
    /// Fits the entire video inside the screen while preserving aspect ratio (letterbox).
    Fit,
    /// Stretches the video to fill the screen regardless of aspect ratio.
    Stretch,
}

impl Default for ScaleMode {
    fn default() -> Self {
        Self::Fill
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub video_path: Option<String>,
    pub muted: bool,
    pub volume: f32,
    /// Target max render FPS (e.g. 24, 30, 60; 0 = Auto/60).
    pub fps_limit: u32,
    pub scale_mode: ScaleMode,
    pub pause_on_fullscreen: bool,
    pub pause_on_maximized: bool,
    pub pause_on_battery: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            video_path: None,
            muted: true,
            volume: 0.5,
            fps_limit: 60,
            scale_mode: ScaleMode::Fill,
            pause_on_fullscreen: true,
            pause_on_maximized: true,
            pause_on_battery: false,
        }
    }
}

impl Config {
    pub fn sanitized(mut self) -> Self {
        self.volume = self.volume.clamp(0.0, 1.0);
        if self.fps_limit > 0 {
            self.fps_limit = self.fps_limit.clamp(10, 144);
        }
        if let Some(ref p) = self.video_path {
            if p.trim().is_empty() {
                self.video_path = None;
            }
        }
        self
    }

    /// Milliseconds per render timer tick matching `fps_limit`.
    pub fn frame_interval_ms(&self) -> u32 {
        let fps = if self.fps_limit == 0 { 60 } else { self.fps_limit.clamp(10, 144) };
        (1000 / fps).max(7)
    }
}

pub fn config_dir() -> PathBuf {
    if let Ok(appdata) = std::env::var("APPDATA") {
        if !appdata.trim().is_empty() {
            return PathBuf::from(appdata).join("LiveWallpaper");
        }
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        if !local.trim().is_empty() {
            return PathBuf::from(local).join("LiveWallpaper");
        }
    }
    PathBuf::from(".")
}

pub fn config_path() -> PathBuf {
    config_dir().join("config.json")
}

pub fn load_config() -> Config {
    load_config_from(&config_path())
}

pub fn load_config_from(path: &Path) -> Config {
    match fs::read_to_string(path) {
        Ok(raw) => serde_json::from_str::<Config>(raw.trim_start_matches('\u{FEFF}'))
            .unwrap_or_default()
            .sanitized(),
        Err(_) => Config::default(),
    }
}

pub fn save_config(cfg: &Config) -> std::io::Result<()> {
    save_config_to(&config_path(), cfg)
}

pub fn save_config_to(path: &Path, cfg: &Config) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let clean = cfg.clone().sanitized();
    let json = serde_json::to_string_pretty(&clean)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, json)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

/// Converts a local Windows path into a percent-encoded `file:///` URI suitable for `IMFMediaEngine::SetSource`.
pub fn path_to_file_uri(raw_path: &str) -> String {
    let trimmed = raw_path.trim();
    if trimmed.starts_with("file://") || trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        return trimmed.to_string();
    }
    let normalized = trimmed.replace('\\', "/");
    let stripped = normalized.trim_start_matches('/');
    let mut out = String::with_capacity(stripped.len() + 16);
    out.push_str("file:///");
    for byte in stripped.as_bytes() {
        let b = *byte;
        let safe = b.is_ascii_alphanumeric() || matches!(b, b'/' | b':' | b'-' | b'_' | b'.' | b'~');
        if safe {
            out.push(b as char);
        } else {
            out.push('%');
            let hi = b >> 4;
            let lo = b & 0x0F;
            out.push(hex_digit(hi));
            out.push(hex_digit(lo));
        }
    }
    out
}

fn hex_digit(v: u8) -> char {
    match v {
        0..=9 => (b'0' + v) as char,
        _ => (b'A' + (v - 10)) as char,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_config_sanitizes_values() {
        let dir = std::env::temp_dir().join("live_wallpaper_cfg_test");
        let _ = fs::remove_dir_all(&dir);
        let file = dir.join("config.json");

        let cfg = Config {
            video_path: Some(r"C:\Videos\My Clip #1.mp4".into()),
            muted: false,
            volume: 1.5,
            fps_limit: 30,
            scale_mode: ScaleMode::Fit,
            pause_on_fullscreen: true,
            pause_on_maximized: false,
            pause_on_battery: true,
        };
        save_config_to(&file, &cfg).unwrap();
        let loaded = load_config_from(&file);
        assert_eq!(loaded.volume, 1.0);
        assert_eq!(loaded.fps_limit, 30);
        assert_eq!(loaded.scale_mode, ScaleMode::Fit);
        assert!(!loaded.muted);
        assert!(loaded.pause_on_battery);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn loads_config_with_utf8_bom() {
        let dir = std::env::temp_dir().join("live_wallpaper_bom_test");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("config.json");
        fs::write(&file, "\u{FEFF}{\"video_path\":\"C:\\\\demo.mp4\",\"muted\":false}").unwrap();
        let loaded = load_config_from(&file);
        assert_eq!(loaded.video_path.as_deref(), Some(r"C:\demo.mp4"));
        assert!(!loaded.muted);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn encodes_windows_path_to_file_uri() {
        assert_eq!(
            path_to_file_uri(r"C:\Users\My User\clip #1 (4K).mp4"),
            "file:///C:/Users/My%20User/clip%20%231%20%284K%29.mp4"
        );
    }
}
