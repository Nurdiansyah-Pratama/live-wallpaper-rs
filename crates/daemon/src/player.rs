use wallpaper_common::config::{path_to_file_uri, Config, ScaleMode};
use windows::core::{implement, BSTR, Interface, Result};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0,
    D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D10::ID3D10Multithread;
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11RenderTargetView, ID3D11Texture2D,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    IDXGIDevice, IDXGIDevice3, IDXGIFactory2, IDXGISwapChain1, DXGI_PRESENT, DXGI_SCALING_STRETCH,
    DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_EFFECT_FLIP_DISCARD,
    DXGI_USAGE_RENDER_TARGET_OUTPUT,
};
use windows::Win32::Media::MediaFoundation::{
    CLSID_MFMediaEngineClassFactory, IMFDXGIDeviceManager, IMFMediaEngine,
    IMFMediaEngineClassFactory, IMFMediaEngineNotify, IMFMediaEngineNotify_Impl, MFARGB,
    MFCreateAttributes, MFCreateDXGIDeviceManager, MFShutdown, MFStartup, MFVideoNormalizedRect,
    MFSTARTUP_NOSOCKET, MF_MEDIA_ENGINE_CALLBACK, MF_MEDIA_ENGINE_DXGI_MANAGER,
    MF_MEDIA_ENGINE_EVENT_CANPLAY, MF_MEDIA_ENGINE_EVENT_ENDED, MF_MEDIA_ENGINE_EVENT_ERROR,
    MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA, MF_MEDIA_ENGINE_EVENT_PLAYING,
    MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT, MF_VERSION,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

/// Posted to the daemon control window whenever `IMFMediaEngine` emits a lifecycle event.
pub const WM_APP_MEDIA_EVENT: u32 = WM_APP + 20;

#[implement(IMFMediaEngineNotify)]
struct MediaEngineNotify {
    notify_hwnd: HWND,
}

impl IMFMediaEngineNotify_Impl for MediaEngineNotify_Impl {
    fn EventNotify(&self, event: u32, param1: usize, param2: u32) -> Result<()> {
        unsafe {
            let _ = PostMessageW(
                Some(self.notify_hwnd),
                WM_APP_MEDIA_EVENT,
                WPARAM(event as usize),
                LPARAM(((param1 as u64 & 0xFFFF_FFFF) | ((param2 as u64) << 32)) as isize),
            );
        }
        Ok(())
    }
}

/// RAII guard ensuring `MFShutdown()` executes strictly AFTER all Media Foundation COM objects drop.
struct MfSession;

impl MfSession {
    fn start() -> Result<Self> {
        unsafe {
            MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET)?;
        }
        Ok(Self)
    }
}

impl Drop for MfSession {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
        }
    }
}

pub struct VideoPlayer {
    engine: IMFMediaEngine,
    _dxgi_manager: IMFDXGIDeviceManager,
    _dcomp_visual: IDCompositionVisual,
    _dcomp_target: IDCompositionTarget,
    dcomp_device: IDCompositionDevice,
    swap_chain: IDXGISwapChain1,
    context: ID3D11DeviceContext,
    device: ID3D11Device,
    _mf_session: MfSession,
    width: u32,
    height: u32,
    video_width: u32,
    video_height: u32,
    scale_mode: ScaleMode,
    current_source: Option<String>,
    pending_seek: Option<f64>,
    has_video: bool,
    paused: bool,
    frames_rendered: u64,
    last_error: Option<String>,
}

impl VideoPlayer {
    pub fn new(host_hwnd: HWND, notify_hwnd: HWND, width: u32, height: u32) -> Result<Self> {
        let width = width.max(1);
        let height = height.max(1);

        let mf_session = MfSession::start()?;

        let (device, context) = create_d3d11_device()?;

        // Required for sharing the D3D11 device across Media Foundation's background decoder threads.
        let mt: ID3D10Multithread = device.cast()?;
        unsafe {
            let _ = mt.SetMultithreadProtected(true);
        }

        let dxgi_device: IDXGIDevice = device.cast()?;
        let adapter = unsafe { dxgi_device.GetAdapter()? };
        let factory: IDXGIFactory2 = unsafe { adapter.GetParent()? };

        let swap_desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: width,
            Height: height,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            Stereo: false.into(),
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            AlphaMode: DXGI_ALPHA_MODE_IGNORE,
            Flags: 0,
        };
        let swap_chain = unsafe { factory.CreateSwapChainForComposition(&device, &swap_desc, None)? };

        let dcomp_device: IDCompositionDevice = unsafe { DCompositionCreateDevice(&dxgi_device)? };
        let dcomp_target = unsafe { dcomp_device.CreateTargetForHwnd(host_hwnd, true)? };
        let dcomp_visual = unsafe { dcomp_device.CreateVisual()? };
        unsafe {
            dcomp_visual.SetContent(&swap_chain)?;
            dcomp_target.SetRoot(&dcomp_visual)?;
            dcomp_device.Commit()?;
        }

        // Bind D3D11 device to Media Foundation for GPU hardware decoding + zero-copy TransferVideoFrame.
        let mut reset_token: u32 = 0;
        let mut dxgi_manager_opt: Option<IMFDXGIDeviceManager> = None;
        unsafe {
            MFCreateDXGIDeviceManager(&mut reset_token, &mut dxgi_manager_opt)?;
        }
        let dxgi_manager = dxgi_manager_opt.expect("MFCreateDXGIDeviceManager returned None");
        unsafe {
            dxgi_manager.ResetDevice(&device, reset_token)?;
        }

        let notify: IMFMediaEngineNotify = MediaEngineNotify { notify_hwnd }.into();
        let mut attrs_opt = None;
        unsafe {
            MFCreateAttributes(&mut attrs_opt, 3)?;
        }
        let attrs = attrs_opt.expect("MFCreateAttributes returned None");
        unsafe {
            attrs.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &notify)?;
            attrs.SetUnknown(&MF_MEDIA_ENGINE_DXGI_MANAGER, &dxgi_manager)?;
            attrs.SetUINT32(&MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM.0 as u32)?;
        }

        let class_factory: IMFMediaEngineClassFactory = unsafe {
            CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)?
        };
        let engine = unsafe { class_factory.CreateInstance(0, &attrs)? };
        unsafe {
            engine.SetLoop(true)?;
            engine.SetAutoPlay(false)?;
        }

        let mut player = Self {
            engine,
            _dxgi_manager: dxgi_manager,
            _dcomp_visual: dcomp_visual,
            _dcomp_target: dcomp_target,
            dcomp_device,
            swap_chain,
            context,
            device,
            _mf_session: mf_session,
            width,
            height,
            video_width: 0,
            video_height: 0,
            scale_mode: ScaleMode::Fill,
            current_source: None,
            pending_seek: None,
            has_video: false,
            paused: false,
            frames_rendered: 0,
            last_error: None,
        };
        let _ = player.present_idle_color();
        Ok(player)
    }

    pub fn apply_config(&mut self, cfg: &Config, seek_secs: Option<f64>) -> Result<()> {
        self.scale_mode = cfg.scale_mode;
        unsafe {
            let _ = self.engine.SetMuted(cfg.muted);
            let _ = self.engine.SetVolume(cfg.volume.clamp(0.0, 1.0) as f64);
            let _ = self.engine.SetLoop(true);
        }

        let desired = cfg.video_path.as_deref().map(str::trim).filter(|s| !s.is_empty());
        if desired != self.current_source.as_deref() {
            self.last_error = None;
            self.has_video = false;
            self.video_width = 0;
            self.video_height = 0;
            self.current_source = desired.map(str::to_string);
            self.pending_seek = seek_secs.filter(|t| t.is_finite() && *t > 0.25);

            if let Some(path) = desired {
                if !std::path::Path::new(path).exists() {
                    self.last_error = Some(format!("Video file not found: {path}"));
                    let _ = self.present_idle_color();
                    return Ok(());
                }
                let uri = path_to_file_uri(path);
                let bstr = BSTR::from(uri.as_str());
                unsafe {
                    self.engine.SetSource(&bstr)?;
                    self.engine.Load()?;
                    if !self.paused {
                        let _ = self.engine.Play();
                    }
                }
            } else {
                unsafe {
                    let _ = self.engine.Pause();
                    let empty = BSTR::new();
                    let _ = self.engine.SetSource(&empty);
                }
                let _ = self.present_idle_color();
            }
        }
        Ok(())
    }

    pub fn set_muted(&mut self, muted: bool) {
        unsafe {
            let _ = self.engine.SetMuted(muted);
        }
    }

    pub fn set_paused(&mut self, paused: bool) {
        if self.paused == paused {
            return;
        }
        self.paused = paused;
        if self.current_source.is_none() {
            return;
        }
        unsafe {
            if paused {
                let _ = self.engine.Pause();
                self.trim_gpu_memory();
            } else {
                let _ = self.engine.Play();
            }
        }
    }

    pub fn current_time(&self) -> f64 {
        let t = unsafe { self.engine.GetCurrentTime() };
        if t.is_finite() && t >= 0.0 {
            t
        } else {
            0.0
        }
    }

    pub fn trim_gpu_memory(&self) {
        unsafe {
            self.context.ClearState();
            self.context.Flush();
        }
        if let Ok(dxgi3) = self.device.cast::<IDXGIDevice3>() {
            unsafe {
                dxgi3.Trim();
            }
        }
    }

    pub fn frames_rendered(&self) -> u64 {
        self.frames_rendered
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    pub fn handle_media_event(&mut self, event: u32, param1: u32) {
        match event {
            e if e == MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA.0 as u32 => {
                self.refresh_video_dimensions();
                if let Some(pos) = self.pending_seek.take() {
                    let dur = unsafe { self.engine.GetDuration() };
                    if dur.is_finite() && dur > 1.0 {
                        let clamped = pos % dur;
                        unsafe {
                            let _ = self.engine.SetCurrentTime(clamped);
                        }
                    }
                }
                if !self.paused {
                    unsafe {
                        let _ = self.engine.Play();
                    }
                }
            }
            e if e == MF_MEDIA_ENGINE_EVENT_CANPLAY.0 as u32
                || e == MF_MEDIA_ENGINE_EVENT_PLAYING.0 as u32 =>
            {
                self.refresh_video_dimensions();
                if !self.paused {
                    unsafe {
                        let _ = self.engine.Play();
                    }
                }
                let _ = self.tick();
            }
            e if e == MF_MEDIA_ENGINE_EVENT_ENDED.0 as u32 => {
                // Belt-and-suspenders looping safeguard in case a container skips SetLoop.
                if !self.paused {
                    unsafe {
                        let _ = self.engine.SetCurrentTime(0.0);
                        let _ = self.engine.Play();
                    }
                }
            }
            e if e == MF_MEDIA_ENGINE_EVENT_ERROR.0 as u32 => {
                self.last_error = Some(format!("Media Foundation playback error (code {param1})"));
            }
            _ => {}
        }
    }

    fn refresh_video_dimensions(&mut self) {
        let mut vw: u32 = 0;
        let mut vh: u32 = 0;
        if unsafe { self.engine.GetNativeVideoSize(Some(&mut vw), Some(&mut vh)) }.is_ok()
            && vw > 0
            && vh > 0
        {
            self.video_width = vw;
            self.video_height = vh;
            self.has_video = true;
        } else {
            self.has_video = unsafe { self.engine.HasVideo() }.as_bool();
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) -> Result<()> {
        let width = width.max(1);
        let height = height.max(1);
        if width == self.width && height == self.height {
            return Ok(());
        }
        self.width = width;
        self.height = height;
        unsafe {
            self.swap_chain
                .ResizeBuffers(0, width, height, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))?;
            self.dcomp_device.Commit()?;
        }
        if !self.has_video {
            let _ = self.present_idle_color();
        }
        Ok(())
    }

    /// Checks whether Media Foundation has a new decoded GPU frame and blits it zero-copy to the swap chain.
    /// Returns `Ok(true)` if a new frame was presented, `Ok(false)` if nothing needed rendering.
    pub fn tick(&mut self) -> Result<bool> {
        if self.paused || self.current_source.is_none() {
            return Ok(false);
        }
        let has_frame = matches!(unsafe { self.engine.OnVideoStreamTick() }, Ok(pts) if pts >= 0);
        if !has_frame {
            return Ok(false);
        }
        if self.video_width == 0 || self.video_height == 0 {
            self.refresh_video_dimensions();
        }

        let back_buffer: ID3D11Texture2D = unsafe { self.swap_chain.GetBuffer(0)? };
        let (src_norm, dst_rect) = compute_video_rects(
            self.video_width,
            self.video_height,
            self.width,
            self.height,
            self.scale_mode,
        );
        let border = MFARGB {
            rgbBlue: 0,
            rgbGreen: 0,
            rgbRed: 0,
            rgbAlpha: 255,
        };

        unsafe {
            self.engine
                .TransferVideoFrame(&back_buffer, Some(&src_norm), &dst_rect, Some(&border))?;
            let _ = self.swap_chain.Present(1, DXGI_PRESENT(0)).ok();
        }
        self.frames_rendered += 1;
        Ok(true)
    }

    /// Renders a clean midnight-blue frame when no video is configured yet.
    pub fn present_idle_color(&mut self) -> Result<()> {
        let back_buffer: ID3D11Texture2D = unsafe { self.swap_chain.GetBuffer(0)? };
        let mut rtv_opt: Option<ID3D11RenderTargetView> = None;
        unsafe {
            self.device
                .CreateRenderTargetView(&back_buffer, None, Some(&mut rtv_opt))?;
        }
        if let Some(rtv) = rtv_opt {
            // Deep midnight blue (#162447) in normalized RGBA float
            let color = [22.0 / 255.0, 36.0 / 255.0, 71.0 / 255.0, 1.0];
            unsafe {
                self.context.ClearRenderTargetView(&rtv, &color);
                let _ = self.swap_chain.Present(1, DXGI_PRESENT(0)).ok();
            }
        }
        Ok(())
    }
}

impl Drop for VideoPlayer {
    fn drop(&mut self) {
        self.trim_gpu_memory();
        unsafe {
            let _ = self.engine.Shutdown();
        }
    }
}

fn create_d3d11_device() -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let levels = [
        D3D_FEATURE_LEVEL_11_1,
        D3D_FEATURE_LEVEL_11_0,
        D3D_FEATURE_LEVEL_10_1,
    ];
    let mut device = None;
    let mut context = None;
    let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
    let res = unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            windows::Win32::Foundation::HMODULE::default(),
            flags,
            Some(&levels),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )
    };
    if res.is_err() {
        // Fallback without VIDEO_SUPPORT flag on minimal adapters.
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                windows::Win32::Foundation::HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
        }
    }
    Ok((device.unwrap(), context.unwrap()))
}

pub fn compute_video_rects(
    video_w: u32,
    video_h: u32,
    target_w: u32,
    target_h: u32,
    mode: ScaleMode,
) -> (MFVideoNormalizedRect, RECT) {
    let full_src = MFVideoNormalizedRect {
        left: 0.0,
        top: 0.0,
        right: 1.0,
        bottom: 1.0,
    };
    let full_dst = RECT {
        left: 0,
        top: 0,
        right: target_w as i32,
        bottom: target_h as i32,
    };
    if video_w == 0 || video_h == 0 || target_w == 0 || target_h == 0 || mode == ScaleMode::Stretch {
        return (full_src, full_dst);
    }

    let video_ar = video_w as f32 / video_h as f32;
    let target_ar = target_w as f32 / target_h as f32;

    match mode {
        ScaleMode::Stretch => (full_src, full_dst),
        ScaleMode::Fill => {
            if (video_ar - target_ar).abs() < 1e-4 {
                (full_src, full_dst)
            } else if video_ar > target_ar {
                // Video is wider than screen: crop left/right symmetrically.
                let keep = (target_ar / video_ar).clamp(0.05, 1.0);
                let margin = (1.0 - keep) * 0.5;
                (
                    MFVideoNormalizedRect {
                        left: margin,
                        top: 0.0,
                        right: 1.0 - margin,
                        bottom: 1.0,
                    },
                    full_dst,
                )
            } else {
                // Video is taller than screen: crop top/bottom symmetrically.
                let keep = (video_ar / target_ar).clamp(0.05, 1.0);
                let margin = (1.0 - keep) * 0.5;
                (
                    MFVideoNormalizedRect {
                        left: 0.0,
                        top: margin,
                        right: 1.0,
                        bottom: 1.0 - margin,
                    },
                    full_dst,
                )
            }
        }
        ScaleMode::Fit => {
            if video_ar > target_ar {
                let scaled_h = ((target_w as f32 / video_ar).round() as i32).clamp(1, target_h as i32);
                let top = (target_h as i32 - scaled_h) / 2;
                (
                    full_src,
                    RECT {
                        left: 0,
                        top,
                        right: target_w as i32,
                        bottom: top + scaled_h,
                    },
                )
            } else {
                let scaled_w = ((target_h as f32 * video_ar).round() as i32).clamp(1, target_w as i32);
                let left = (target_w as i32 - scaled_w) / 2;
                (
                    full_src,
                    RECT {
                        left,
                        top: 0,
                        right: left + scaled_w,
                        bottom: target_h as i32,
                    },
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_mode_crops_wide_video_symmetrically() {
        // 16:9 video on 16:10 display (1440x900)
        let (src, dst) = compute_video_rects(1920, 1080, 1440, 900, ScaleMode::Fill);
        assert_eq!(dst.right, 1440);
        assert_eq!(dst.bottom, 900);
        assert!(src.left > 0.04 && src.left < 0.06);
        assert!((src.left + src.right - 1.0).abs() < 1e-5);
        assert_eq!(src.top, 0.0);
        assert_eq!(src.bottom, 1.0);
    }

    #[test]
    fn fit_mode_letterboxes_cleanly() {
        // 16:9 video on 1440x900 display => 1440x810 centered at top=45
        let (src, dst) = compute_video_rects(1920, 1080, 1440, 900, ScaleMode::Fit);
        assert_eq!(src.left, 0.0);
        assert_eq!(dst.left, 0);
        assert_eq!(dst.right, 1440);
        assert_eq!(dst.top, 45);
        assert_eq!(dst.bottom, 855);
    }
}
