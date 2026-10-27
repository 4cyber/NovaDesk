//! Detects when Windows moves input to a protected desktop: the UAC consent
//! prompt (secure desktop), the lock screen or Ctrl+Alt+Del. Only a SYSTEM
//! process can capture or control those; a normal one sees a frozen screen
//! and its injected input goes nowhere until the user's desktop comes back.

use windows::Win32::System::StationsAndDesktops::{CloseDesktop, DESKTOP_CONTROL_FLAGS, DESKTOP_READOBJECTS, OpenInputDesktop};

/// True while the desktop receiving input cannot be opened by this process.
pub fn protected_desktop_active() -> bool {
    unsafe {
        match OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS) {
            Ok(desktop) => {
                let _ = CloseDesktop(desktop);
                false
            }
            Err(_) => true,
        }
    }
}
