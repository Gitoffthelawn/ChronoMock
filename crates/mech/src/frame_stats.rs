//! Where this machine's DXGI keeps `IDXGISwapChain::GetFrameStatistics`, for the hook to find it in the
//! application (ADR-34).
//!
//! The function is a COM method and no export, so its address is read off a swap chain of this process's own.
//! That one is drawn by the software renderer of Windows and belongs to no window: it touches no graphics card
//! and shows nothing. Every way a program comes by a swap chain leads to the one function (measured 2026-12-23
//! on both bitnesses with `tools/probes/pdxgi`: Direct3D 11 and 12, a graphics card and the software renderer,
//! both presentation models, a window and none).

use std::ffi::c_void;
use std::sync::mpsc;
use std::time::Duration;

use chrono_ctl::frame_stats::{FrameStatsSite, ImageBuild};
use windows::core::{s, w, Interface, IUnknown, GUID, HRESULT, PCSTR, PCWSTR};
use windows::Win32::Foundation::{FARPROC, HMODULE};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    IDXGIFactory2, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};

/// How long a session waits for the answer. It takes 30 to 80 ms (measured 2026-12-23). A machine that cannot
/// give one in this time starts its session without it, and the report then lists the stamp as not covered.
const TIME_LIMIT: Duration = Duration::from_secs(2);

/// The first page of an image, which holds its headers and is mapped wherever the image is.
const HEADERS: usize = 4096;

type CreateFactoryFn = unsafe extern "system" fn(*const GUID, *mut *mut c_void) -> HRESULT;

/// `D3D11CreateDevice`, with the interfaces it takes and gives as plain pointers.
type CreateDeviceFn = unsafe extern "system" fn(
    *mut c_void,
    i32,
    HMODULE,
    u32,
    *const i32,
    u32,
    u32,
    *mut *mut c_void,
    *mut i32,
    *mut *mut c_void,
) -> HRESULT;

/// `D3D_DRIVER_TYPE_WARP`: the software renderer that comes with Windows.
const SOFTWARE_RENDERER: i32 = 5;
/// `D3D11_CREATE_DEVICE_BGRA_SUPPORT`, which a swap chain for composition asks of its device.
const BGRA_SUPPORT: u32 = 0x20;
const D3D11_SDK_VERSION: u32 = 7;

/// Where the function lies, or all zeros when this machine does not say. On a thread of its own, because it
/// runs through the graphics libraries of the system and a session must not hang on one of them.
pub(crate) fn frame_stats_site() -> FrameStatsSite {
    let (tell, told) = mpsc::channel();
    let looking = std::thread::Builder::new().name("frame-stats".into()).spawn(move || {
        // SAFETY: only the system's own libraries are loaded and called, each function as its header declares it.
        let _ = tell.send(unsafe { look() });
    });
    looking.ok().and_then(|_| told.recv_timeout(TIME_LIMIT).ok()).flatten().unwrap_or_default()
}

/// # Safety
/// Loads and calls the graphics libraries of the system.
unsafe fn look() -> Option<FrameStatsSite> { unsafe {
    let (dxgi, create_factory) = system_function(w!("dxgi.dll"), s!("CreateDXGIFactory1"))?;
    // SAFETY: the export of that name has this signature (dxgi.h).
    let create_factory: CreateFactoryFn = core::mem::transmute(create_factory);
    let mut factory = core::ptr::null_mut();
    create_factory(&IDXGIFactory2::IID, &mut factory).ok().ok()?;
    let factory = IDXGIFactory2::from_raw(factory);
    let description = DXGI_SWAP_CHAIN_DESC1 {
        Width: 1,
        Height: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        BufferCount: 2,
        SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
        AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
        ..Default::default()
    };
    let chain = factory.CreateSwapChainForComposition(&software_device()?, &description, None).ok()?;
    let function = chain.vtable().base__.GetFrameStatistics as *const () as usize;
    let build = ImageBuild::of(core::slice::from_raw_parts(dxgi.0 as *const u8, HEADERS))?;
    // An address outside the library is somebody's replacement for the method, and says nothing of where the
    // method lies in another process.
    let offset = function.checked_sub(dxgi.0 as usize).and_then(|offset| u32::try_from(offset).ok())?;
    (offset < build.size).then_some(FrameStatsSite { offset, build })
}}

/// # Safety
/// Loads and calls the graphics libraries of the system.
unsafe fn software_device() -> Option<IUnknown> { unsafe {
    let (_, create_device) = system_function(w!("d3d11.dll"), s!("D3D11CreateDevice"))?;
    // SAFETY: the export of that name has this signature (d3d11.h).
    let create_device: CreateDeviceFn = core::mem::transmute(create_device);
    let mut device = core::ptr::null_mut();
    let none = core::ptr::null_mut;
    create_device(
        none(),
        SOFTWARE_RENDERER,
        HMODULE::default(),
        BGRA_SUPPORT,
        core::ptr::null(),
        0,
        D3D11_SDK_VERSION,
        &mut device,
        core::ptr::null_mut(),
        core::ptr::null_mut(),
    )
    .ok()
    .ok()?;
    Some(IUnknown::from_raw(device))
}}

/// A function of a library in the system folder, and nowhere else. The library is loaded here and not linked,
/// so a session that does not scale the counter never loads it, and it stays loaded once it is.
///
/// # Safety
/// `name` must be one of the system's own libraries.
unsafe fn system_function(library: PCWSTR, name: PCSTR) -> Option<(HMODULE, unsafe extern "system" fn() -> isize)> { unsafe {
    let module = LoadLibraryExW(library, None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
    let function: FARPROC = GetProcAddress(module, name);
    Some((module, function?))
}}

#[cfg(test)]
mod tests {
    use super::*;

    /// The function lies in this machine's library, at one place however often it is asked for, and at the
    /// place a swap chain of a real program leads to - which the hook asks of the image it finds loaded.
    #[test]
    fn this_machine_says_where_its_frame_statistics_are_read() {
        let site = frame_stats_site();
        assert_ne!(site, FrameStatsSite::default(), "this machine has no software renderer or no swap chain");
        assert_eq!(frame_stats_site(), site);
        // SAFETY: the library stays loaded once looked into, and its first page is mapped.
        unsafe {
            let (dxgi, _) = system_function(w!("dxgi.dll"), s!("CreateDXGIFactory1")).expect("dxgi.dll is loaded");
            let base = dxgi.0 as usize;
            let headers = core::slice::from_raw_parts(base as *const u8, HEADERS);
            assert_eq!(site.address_in(base, headers), Some(base + site.offset as usize));
        }
    }
}
