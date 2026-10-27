//! Blocks the physical mouse and keyboard of the host while a viewer controls
//! it ("Blocca mouse e tastiera" in the viewer's toolbar).
//!
//! Windows: low-level hooks drop every event without the "injected" flag, so
//! the viewer's input (SendInput) still goes through. No admin rights needed.
//! A banner at the top of the screen, excluded from capture, tells whoever
//! sits at the PC. The block ends with the session, when the hook thread
//! exits (also on a crash), and on Ctrl+Alt+Del: Windows never lets hooks
//! see it, and the protected desktop it opens releases the block.
//!
//! Elsewhere it is not available yet (Linux would need `EVIOCGRAB` on the
//! input devices, which needs the `input` group).

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

/// An active block; dropping it gives mouse and keyboard back.
pub struct InputBlock {
    #[cfg(windows)]
    thread_id: u32,
    #[cfg(windows)]
    thread: Option<std::thread::JoinHandle<()>>,
}

#[cfg(not(windows))]
impl InputBlock {
    pub fn start(_active: Arc<AtomicBool>) -> Result<Self, String> {
        Err("Il blocco di mouse e tastiera per ora funziona solo con il PC remoto Windows".into())
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::sync::atomic::Ordering;

    use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint, FillRect, SelectObject, SetBkMode,
        SetTextColor, DT_CENTER, DT_SINGLELINE, DT_VCENTER, FW_SEMIBOLD, PAINTSTRUCT, TRANSPARENT, HFONT,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::HiDpi::GetDpiForSystem;
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW,
        GetSystemMetrics, KillTimer, PostThreadMessageW, RegisterClassW, SetLayeredWindowAttributes, SetTimer,
        SetWindowDisplayAffinity, SetWindowsHookExW, ShowWindow, TranslateMessage, UnhookWindowsHookEx, HC_ACTION,
        KBDLLHOOKSTRUCT, LLKHF_INJECTED, LLMHF_INJECTED, LWA_ALPHA, MSG, MSLLHOOKSTRUCT, SM_CXSCREEN, SW_SHOWNOACTIVATE,
        WDA_EXCLUDEFROMCAPTURE, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_PAINT, WM_QUIT, WM_TIMER, WNDCLASSW, WS_EX_LAYERED,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };
    use windows::core::w;

    /// One block at a time: the hooks are global to the desktop.
    static RUNNING: AtomicBool = AtomicBool::new(false);
    /// How often the hook thread checks for the protected desktop (Ctrl+Alt+Del).
    const CHECK_MS: u32 = 500;
    const NOTICE: &str = "Mouse e tastiera bloccati da NovaDesk  ·  Ctrl+Alt+Canc per sbloccare";

    impl InputBlock {
        /// Blocks until dropped. `active` stays true while the block holds:
        /// Ctrl+Alt+Del can end it before the viewer asks.
        pub fn start(active: Arc<AtomicBool>) -> Result<Self, String> {
            if RUNNING.swap(true, Ordering::AcqRel) {
                return Err("Mouse e tastiera sono già bloccati da un'altra sessione".into());
            }
            let (ready_tx, ready_rx) = std::sync::mpsc::channel();
            let thread = std::thread::spawn(move || {
                run(&active, ready_tx);
                active.store(false, Ordering::Release);
                RUNNING.store(false, Ordering::Release);
            });
            match ready_rx.recv() {
                Ok(Ok(thread_id)) => Ok(Self { thread_id, thread: Some(thread) }),
                Ok(Err(e)) => {
                    let _ = thread.join();
                    Err(e)
                }
                Err(_) => Err("Blocco non disponibile".into()),
            }
        }
    }

    impl Drop for InputBlock {
        fn drop(&mut self) {
            unsafe {
                // Fails harmlessly if the thread already ended (Ctrl+Alt+Del)
                let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
            }
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    /// Hook thread: installs the hooks and the banner, then pumps messages until told to stop.
    fn run(active: &AtomicBool, ready: std::sync::mpsc::Sender<Result<u32, String>>) {
        unsafe {
            let module = match GetModuleHandleW(None) {
                Ok(m) => m,
                Err(e) => {
                    let _ = ready.send(Err(e.to_string()));
                    return;
                }
            };
            let keyboard = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook), Some(module.into()), 0);
            let mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook), Some(module.into()), 0);
            let (keyboard, mouse) = match (keyboard, mouse) {
                (Ok(k), Ok(m)) => (k, m),
                (k, m) => {
                    if let Ok(k) = k {
                        let _ = UnhookWindowsHookEx(k);
                    }
                    if let Ok(m) = m {
                        let _ = UnhookWindowsHookEx(m);
                    }
                    let _ = ready.send(Err("Impossibile bloccare mouse e tastiera su questo PC".into()));
                    return;
                }
            };
            let notice = create_notice(module.into());
            let timer = SetTimer(None, 0, CHECK_MS, None);
            active.store(true, Ordering::Release);
            let _ = ready.send(Ok(GetCurrentThreadId()));
            println!("🔒 [NovaDesk] Mouse e tastiera del PC bloccati");

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                if msg.message == WM_TIMER && crate::securedesk::protected_desktop_active() {
                    println!("🔓 [NovaDesk] Ctrl+Alt+Canc o schermata protetta: blocco tolto");
                    break;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            let _ = KillTimer(None, timer);
            if let Some(hwnd) = notice {
                let _ = DestroyWindow(hwnd);
            }
            let _ = UnhookWindowsHookEx(keyboard);
            let _ = UnhookWindowsHookEx(mouse);
            println!("🔓 [NovaDesk] Mouse e tastiera del PC sbloccati");
        }
    }

    /// Drops physical key presses; injected ones (the viewer's) go on.
    unsafe extern "system" fn keyboard_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        unsafe {
            if code == HC_ACTION as i32 {
                let info = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
                if (info.flags & LLKHF_INJECTED).0 == 0 {
                    return LRESULT(1);
                }
            }
            CallNextHookEx(None, code, wparam, lparam)
        }
    }

    unsafe extern "system" fn mouse_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        unsafe {
            if code == HC_ACTION as i32 {
                let info = &*(lparam.0 as *const MSLLHOOKSTRUCT);
                if info.flags & LLMHF_INJECTED == 0 {
                    return LRESULT(1);
                }
            }
            CallNextHookEx(None, code, wparam, lparam)
        }
    }

    /// Banner at the top of the primary screen; never takes focus or clicks.
    unsafe fn create_notice(instance: windows::Win32::Foundation::HINSTANCE) -> Option<HWND> {
        unsafe {
            let class = WNDCLASSW {
                lpfnWndProc: Some(notice_proc),
                hInstance: instance,
                lpszClassName: w!("NovaDeskInputBlock"),
                ..Default::default()
            };
            // Fails if already registered by an earlier block: that is fine
            RegisterClassW(&class);
            let scale = GetDpiForSystem() as i32;
            let (width, height) = (620 * scale / 96, 44 * scale / 96);
            let x = (GetSystemMetrics(SM_CXSCREEN) - width) / 2;
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT,
                w!("NovaDeskInputBlock"),
                w!("NovaDesk"),
                WS_POPUP,
                x,
                12 * scale / 96,
                width,
                height,
                None,
                None,
                Some(instance),
                None,
            )
            .ok()?;
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 235, LWA_ALPHA);
            // The viewer has its own indicator: keep the banner off the stream (Windows 10 2004+)
            let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            Some(hwnd)
        }
    }

    unsafe extern "system" fn notice_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        unsafe {
            if msg != WM_PAINT {
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            }
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut rect = RECT::default();
            let _ = GetClientRect(hwnd, &mut rect);
            // COLORREF is 0x00BBGGRR
            let background = CreateSolidBrush(COLORREF(0x0020_1916));
            FillRect(hdc, &rect, background);
            let _ = DeleteObject(background.into());

            let scale = GetDpiForSystem() as i32;
            let font: HFONT = CreateFontW(
                -15 * scale / 96, 0, 0, 0, FW_SEMIBOLD.0 as i32, 0, 0, 0,
                Default::default(), Default::default(), Default::default(), Default::default(), 0,
                w!("Segoe UI"),
            );
            let previous = SelectObject(hdc, font.into());
            SetBkMode(hdc, TRANSPARENT);
            SetTextColor(hdc, COLORREF(0x003C_B4F5));
            let mut text: Vec<u16> = NOTICE.encode_utf16().collect();
            DrawTextW(hdc, &mut text, &mut rect, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            SelectObject(hdc, previous);
            let _ = DeleteObject(font.into());
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
    }
}
