//! Privacy mode ("Oscura lo schermo" in the viewer's toolbar): whoever sits at
//! the host sees a black screen while the viewer keeps seeing the desktop.
//!
//! Windows: a black topmost window over every monitor, excluded from capture
//! (`WDA_EXCLUDEFROMCAPTURE`, Windows 10 2004+), so DXGI and GDI grab the
//! desktop beneath it. It lets clicks through (the viewer's input reaches the
//! windows under it) and goes away with the session, also on a crash.
//!
//! Elsewhere it is not available yet: on Linux a window above everything would
//! be captured too.

/// Black screen in place; dropping it shows the desktop again.
pub struct PrivacyScreen {
    #[cfg(windows)]
    thread_id: u32,
    #[cfg(windows)]
    thread: Option<std::thread::JoinHandle<()>>,
}

#[cfg(not(windows))]
impl PrivacyScreen {
    pub fn start() -> Result<Self, String> {
        Err("L'oscuramento dello schermo per ora funziona solo con il PC remoto Windows".into())
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, CreateFontW, CreateSolidBrush, DT_CENTER, DT_SINGLELINE, DT_VCENTER, DeleteObject, DrawTextW,
        EndPaint, FW_NORMAL, FillRect, HFONT, PAINTSTRUCT, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::HiDpi::GetDpiForSystem;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW, GetSystemMetrics,
        HWND_TOPMOST, MSG, PostThreadMessageW, RegisterClassW, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
        SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        SetWindowDisplayAffinity, SetWindowPos, ShowWindow, TranslateMessage, WDA_EXCLUDEFROMCAPTURE, WM_PAINT,
        WM_QUIT, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_EX_LAYERED,
        WS_POPUP, SetLayeredWindowAttributes, LWA_ALPHA, SetTimer, WM_TIMER, KillTimer,
    };
    use windows::core::w;

    /// One black screen at a time: it covers the whole desktop.
    static RUNNING: AtomicBool = AtomicBool::new(false);
    /// How often the window is put back on top (other topmost windows may cover it).
    const RAISE_MS: u32 = 1000;
    const NOTICE: &str = "Questo PC è controllato da remoto con NovaDesk";

    impl PrivacyScreen {
        pub fn start() -> Result<Self, String> {
            if RUNNING.swap(true, Ordering::AcqRel) {
                return Err("Lo schermo è già oscurato da un'altra sessione".into());
            }
            let (ready_tx, ready_rx) = std::sync::mpsc::channel();
            let thread = std::thread::spawn(move || {
                run(ready_tx);
                RUNNING.store(false, Ordering::Release);
            });
            match ready_rx.recv() {
                Ok(Ok(thread_id)) => Ok(Self { thread_id, thread: Some(thread) }),
                Ok(Err(e)) => {
                    let _ = thread.join();
                    Err(e)
                }
                Err(_) => Err("Oscuramento non disponibile".into()),
            }
        }
    }

    impl Drop for PrivacyScreen {
        fn drop(&mut self) {
            unsafe {
                let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
            }
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    fn run(ready: std::sync::mpsc::Sender<Result<u32, String>>) {
        unsafe {
            let instance = match GetModuleHandleW(None) {
                Ok(m) => m.into(),
                Err(e) => {
                    let _ = ready.send(Err(e.to_string()));
                    return;
                }
            };
            let class = WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: instance,
                lpszClassName: w!("NovaDeskPrivacy"),
                ..Default::default()
            };
            // Fails if already registered by an earlier session: that is fine
            RegisterClassW(&class);
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT,
                w!("NovaDeskPrivacy"),
                w!("NovaDesk"),
                WS_POPUP,
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN),
                GetSystemMetrics(SM_CYVIRTUALSCREEN),
                None,
                None,
                Some(instance),
                None,
            );
            let Ok(hwnd) = hwnd else {
                let _ = ready.send(Err("Impossibile oscurare lo schermo".into()));
                return;
            };
            // Without the exclusion the viewer would see black too: then do not show it at all
            if SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE).is_err() {
                let _ = DestroyWindow(hwnd);
                let _ = ready.send(Err("Oscuramento non supportato da questa versione di Windows (serve Windows 10 2004 o successivo)".into()));
                return;
            }
            // Layered + fully opaque: required for WS_EX_TRANSPARENT to let clicks through
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let timer = SetTimer(Some(hwnd), 1, RAISE_MS, None);
            let _ = ready.send(Ok(GetCurrentThreadId()));
            println!("🕶️ [NovaDesk] Schermo del PC oscurato");

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                if msg.message == WM_TIMER {
                    let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let _ = KillTimer(Some(hwnd), timer);
            let _ = DestroyWindow(hwnd);
            println!("🕶️ [NovaDesk] Schermo del PC di nuovo visibile");
        }
    }

    unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        unsafe {
            if msg != WM_PAINT {
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            }
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut rect = RECT::default();
            let _ = GetClientRect(hwnd, &mut rect);
            let black = CreateSolidBrush(COLORREF(0));
            FillRect(hdc, &rect, black);
            let _ = DeleteObject(black.into());

            let scale = GetDpiForSystem() as i32;
            let font: HFONT = CreateFontW(
                -18 * scale / 96, 0, 0, 0, FW_NORMAL.0 as i32, 0, 0, 0,
                Default::default(), Default::default(), Default::default(), Default::default(), 0,
                w!("Segoe UI"),
            );
            let previous = SelectObject(hdc, font.into());
            SetBkMode(hdc, TRANSPARENT);
            // COLORREF is 0x00BBGGRR
            SetTextColor(hdc, COLORREF(0x0080_8080));
            let mut text: Vec<u16> = NOTICE.encode_utf16().collect();
            // On the primary monitor, which starts at (0, 0) of the desktop
            let left = -GetSystemMetrics(SM_XVIRTUALSCREEN);
            let top = -GetSystemMetrics(SM_YVIRTUALSCREEN);
            let mut primary = RECT {
                left,
                top,
                right: left + GetSystemMetrics(windows::Win32::UI::WindowsAndMessaging::SM_CXSCREEN),
                bottom: top + GetSystemMetrics(windows::Win32::UI::WindowsAndMessaging::SM_CYSCREEN),
            };
            DrawTextW(hdc, &mut text, &mut primary, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            SelectObject(hdc, previous);
            let _ = DeleteObject(font.into());
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
    }
}
