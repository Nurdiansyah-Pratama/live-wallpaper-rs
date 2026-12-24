# Live Wallpaper (`live-wallpaper-rs`)

Ultra-lightweight native Windows Live Wallpaper engine written in **Rust** using **Win32 API**, **DirectX 11**, **DirectComposition**, and **Windows Media Foundation** — zero external runtimes (no .NET, no Chromium/WebView2, no Electron, no FFmpeg, no LibVLC).

## Highlights

- **Tiny Native Binaries (< 0.6 MB combined):**
  - `wallpaper_daemon.exe` — **~288 KB** (background tray daemon + GPU video engine)
  - `wallpaper_ui.exe` — **~266 KB** (native Windows 11 Settings GUI, exits immediately on Apply so UI RAM returns to 0 MB)
- **Zero-Copy Hardware Video Decoding:**
  - Uses `IMFMediaEngine` + `IMFDXGIDeviceManager` + `D3D11` (`TransferVideoFrame`) directly into a `DirectComposition` DXGI flip-discard swap chain (`WS_EX_NOREDIRECTIONBITMAP`).
- **Windows 10 & Windows 11 24H2+ Compatible (`WorkerW`):**
  - Automatically detects both **Windows 11 24H2 Raised Desktop** (`Progman` with `WS_EX_NOREDIRECTIONBITMAP` owning `SHELLDLL_DefView` + `WorkerW`) and **Classic `WorkerW`** hierarchy, keeping desktop icons 100% clickable and draggable (`WS_EX_TRANSPARENT | WS_EX_NOACTIVATE`).
  - Handles multi-monitor virtual screens (`SM_XVIRTUALSCREEN`..`SM_CYVIRTUALSCREEN`), display changes (`WM_DISPLAYCHANGE`), and Explorer restarts (`TaskbarCreated`).
- **Smart Auto-Pause + Deep Sleep (~0% GPU/CPU, < 3 MB Idle RAM):**
  - Automatically pauses on fullscreen games/apps (`SHQueryUserNotificationState` + borderless fullscreen detection), maximized windows, Lock Screen (`WTSRegisterSessionNotification`), Display Off / Sleep (`WM_POWERBROADCAST`), and optionally on battery power.
  - Kills the render timer (`KillTimer`) and calls `IDXGIDevice3::Trim()` immediately on pause, then enters **Deep Sleep** after 2.5 seconds of obscured desktop — unloading the Media Foundation & D3D11 pipeline and trimming the working set while remembering the playback timestamp.
- **System Tray & Native IPC:**
  - Single-instance mutex guard, `Shell_NotifyIconW` tray menu (Status, Pause/Resume, Mute, Open Settings, Start with Windows, Exit), and zero-overhead `WM_COPYDATA` IPC.

## Measured Performance (Windows 11 24H2, Intel Iris Xe)

| Metric | Measured Result |
| :--- | :--- |
| `wallpaper_daemon.exe` (release) | **288 KB** |
| `wallpaper_ui.exe` (release) | **266 KB** |
| Idle / Smart-Paused on Startup (RAM) | **0.7 MB Working Set** / **2.6 MB Private** |
| Active → Deep Sleep (after 2.5s auto-pause) | **0.2 MB Working Set** (reclaims >125 MB GPU/decode buffers) |
| Manual Pause (frozen frame on desktop) | **0.3 MB Working Set**, **0% GPU**, **0% CPU** |
| UI Memory after Apply & Close | **0 MB** (process exits immediately) |

## Architecture

```text
live-wallpaper/
├── Cargo.toml                 # Workspace + opt-level="z", LTO, strip, panic="abort"
├── crates/
│   ├── common/                # Shared config.json (UTF-8 BOM safe), WM_COPYDATA IPC, HKCU Run autostart
│   ├── daemon/                # wallpaper_daemon.exe: WorkerW, D3D11/DComp/WMF player, Tray, Smart Pause
│   └── ui/                    # wallpaper_ui.exe: Native Win32 Common Controls v6 Settings dialog
└── scripts/
    ├── install.ps1            # Builds (if needed) & installs to %LOCALAPPDATA%\Programs\LiveWallpaper
    └── uninstall.ps1          # Gracefully stops daemon & removes binaries, shortcuts, and autostart
```

## Build & Install

### Requirements
- Windows 10 / Windows 11 (x64)
- Rust toolchain (`x86_64-pc-windows-msvc`) + Visual Studio C++ Build Tools

### Build from Source

```powershell
cargo test --workspace
cargo build --release --workspace
```

### Install to Windows

```powershell
# Install to %LOCALAPPDATA%\Programs\LiveWallpaper + Windows Search / Start Menu / Installed Apps registration
powershell -ExecutionPolicy Bypass -File .\scripts\install.ps1

# Optional flags:
#   -Rebuild    Force fresh release build
#   -Autostart  Register HKCU\...\Run\LiveWallpaper
#   -Launch     Start wallpaper_daemon.exe immediately after install
powershell -ExecutionPolicy Bypass -File .\scripts\install.ps1 -Autostart -Launch
```

After installation, you can launch **Live Wallpaper** directly from **Windows Search** (`Win` -> type `Live Wallpaper`), **Start Menu**, or **`Win+R`** -> `livewallpaper`.

### Uninstall

```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\uninstall.ps1
# Add -PurgeConfig to also delete %APPDATA%\LiveWallpaper\config.json
```

## CLI Control (`wallpaper_daemon.exe`)

You can also control a running daemon from scripts or shortcuts via native `WM_COPYDATA` IPC:

```powershell
wallpaper_daemon.exe --reload         # Reload config.json live
wallpaper_daemon.exe --toggle-pause   # Pause / resume wallpaper
wallpaper_daemon.exe --toggle-mute    # Mute / unmute audio
wallpaper_daemon.exe --quit           # Gracefully stop daemon & repaint desktop
```

## Configuration

Stored at `%APPDATA%\LiveWallpaper\config.json`:

```json
{
  "video_path": "C:\\Videos\\wallpaper.mp4",
  "muted": true,
  "volume": 0.5,
  "fps_limit": 60,
  "scale_mode": "fill",
  "pause_on_fullscreen": true,
  "pause_on_maximized": true,
  "pause_on_battery": false
}
```

## License

MIT — see [LICENSE](LICENSE).
