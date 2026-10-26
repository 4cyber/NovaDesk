//! Windows screen capture through DXGI Desktop Duplication.
//!
//! GDI (`BitBlt`, what xcap uses) copies the whole desktop through the CPU on
//! every grab and caps the host at roughly 20-30 fps at 1080p. Desktop
//! Duplication hands over the frame DWM already composed on the GPU and only
//! when something changed, so a grab is a GPU copy plus one readback.

use std::sync::Arc;

use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_MODE_ROTATION_IDENTITY, DXGI_MODE_ROTATION_UNSPECIFIED,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO, IDXGIAdapter1,
    IDXGIFactory1, IDXGIOutput1, IDXGIOutputDuplication, IDXGIResource,
};
use windows::core::Interface;

pub type CaptureError = Box<dyn std::error::Error + Send + Sync>;

/// Duplication of one monitor, plus the last desktop image it delivered (BGRA).
pub struct DxgiCapture {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    duplication: IDXGIOutputDuplication,
    staging: Option<ID3D11Texture2D>,
    frame: Arc<Vec<u8>>,
    width: u32,
    height: u32,
}

// The device is created without D3D11_CREATE_DEVICE_SINGLETHREADED (so it is
// thread-safe) and the capture is only ever used by one thread at a time: it is
// moved into each blocking task and back.
unsafe impl Send for DxgiCapture {}

impl DxgiCapture {
    /// Duplicates the monitor whose desktop origin is (`x`, `y`), on whichever
    /// adapter drives it (laptops with two GPUs often use the non-default one).
    pub fn new(x: i32, y: i32) -> Result<Self, CaptureError> {
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
            let (adapter, output) = find_output(&factory, x, y)?;

            let desc = output.GetDesc()?;
            if desc.Rotation != DXGI_MODE_ROTATION_IDENTITY && desc.Rotation != DXGI_MODE_ROTATION_UNSPECIFIED {
                return Err("schermo ruotato: Desktop Duplication non usata".into());
            }

            let mut device = None;
            let mut context = None;
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            let device = device.ok_or("D3D11CreateDevice senza device")?;
            let context = context.ok_or("D3D11CreateDevice senza context")?;

            let duplication = output.cast::<IDXGIOutput1>()?.DuplicateOutput(&device)?;
            let dupl_desc = duplication.GetDesc();
            if dupl_desc.ModeDesc.Format != DXGI_FORMAT_B8G8R8A8_UNORM {
                return Err(format!("formato desktop non supportato ({:?})", dupl_desc.ModeDesc.Format).into());
            }

            Ok(Self {
                device,
                context,
                duplication,
                staging: None,
                frame: Arc::default(),
                width: 0,
                height: 0,
            })
        }
    }

    /// Fetches the latest desktop image if it changed. Returns `Ok(true)` when
    /// `frame()` was updated, `Ok(false)` when nothing new was presented within
    /// `timeout_ms`. An error (e.g. `DXGI_ERROR_ACCESS_LOST` on a mode change,
    /// UAC prompt or fullscreen app) means the duplication must be recreated.
    pub fn poll(&mut self, timeout_ms: u32) -> Result<bool, CaptureError> {
        unsafe {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut resource: Option<IDXGIResource> = None;
            if let Err(e) = self.duplication.AcquireNextFrame(timeout_ms, &mut info, &mut resource) {
                if e.code() == DXGI_ERROR_WAIT_TIMEOUT {
                    return Ok(false);
                }
                return Err(e.into());
            }

            // Pointer-only updates have LastPresentTime == 0: the image is unchanged
            let result = match resource {
                Some(resource) if info.LastPresentTime != 0 => self.copy_frame(&resource).map(|_| true),
                _ => Ok(false),
            };
            self.duplication.ReleaseFrame()?;
            result
        }
    }

    /// Last delivered desktop image: tightly packed BGRA, width, height.
    /// Empty until the first successful `poll`.
    pub fn frame(&self) -> (Arc<Vec<u8>>, u32, u32) {
        (self.frame.clone(), self.width, self.height)
    }

    unsafe fn copy_frame(&mut self, resource: &IDXGIResource) -> Result<(), CaptureError> {
        unsafe {
            let texture: ID3D11Texture2D = resource.cast()?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            texture.GetDesc(&mut desc);

            if self.staging.is_none() || desc.Width != self.width || desc.Height != self.height {
                let mut staging_desc = desc;
                staging_desc.MipLevels = 1;
                staging_desc.ArraySize = 1;
                staging_desc.SampleDesc.Count = 1;
                staging_desc.SampleDesc.Quality = 0;
                staging_desc.Usage = D3D11_USAGE_STAGING;
                staging_desc.BindFlags = 0;
                staging_desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
                staging_desc.MiscFlags = 0;
                let mut staging = None;
                self.device.CreateTexture2D(&staging_desc, None, Some(&mut staging))?;
                self.staging = Some(staging.ok_or("CreateTexture2D fallita")?);
                self.width = desc.Width;
                self.height = desc.Height;
            }
            let staging = self.staging.as_ref().unwrap();

            self.context.CopyResource(staging, &texture);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.context.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;

            // A new buffer each time: earlier frames may still be encoding
            let row = self.width as usize * 4;
            let pitch = mapped.RowPitch as usize;
            let src = std::slice::from_raw_parts(mapped.pData as *const u8, pitch * (self.height as usize - 1) + row);
            let mut frame = Vec::with_capacity(row * self.height as usize);
            for line in src.chunks(pitch) {
                frame.extend_from_slice(&line[..row]);
            }
            self.frame = Arc::new(frame);

            self.context.Unmap(staging, 0);
            Ok(())
        }
    }
}

/// Finds the adapter output whose desktop rectangle starts at (`x`, `y`),
/// falling back to the first output attached to the desktop.
unsafe fn find_output(factory: &IDXGIFactory1, x: i32, y: i32) -> Result<(IDXGIAdapter1, windows::Win32::Graphics::Dxgi::IDXGIOutput), CaptureError> {
    unsafe {
        let mut fallback = None;
        let mut a = 0;
        while let Ok(adapter) = factory.EnumAdapters1(a) {
            a += 1;
            let mut o = 0;
            while let Ok(output) = adapter.EnumOutputs(o) {
                o += 1;
                let desc = output.GetDesc()?;
                if !desc.AttachedToDesktop.as_bool() {
                    continue;
                }
                let r = desc.DesktopCoordinates;
                if r.left == x && r.top == y {
                    return Ok((adapter, output));
                }
                if fallback.is_none() {
                    fallback = Some((adapter.clone(), output));
                }
            }
        }
        fallback.ok_or_else(|| "nessun output DXGI collegato al desktop".into())
    }
}
