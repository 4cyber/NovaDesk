use std::sync::Mutex;
use std::time::{Duration, Instant};
use enigo::{Button, Coordinate, Direction, Enigo, Key, Keyboard, Mouse, Settings, Axis};

#[cfg(target_os = "linux")]
use evdev::{
    uinput::VirtualDevice,
    AbsInfo, AbsoluteAxisCode, AttributeSet, EventType, InputEvent, KeyCode,
    RelativeAxisCode, UinputAbsSetup,
};

#[cfg(target_os = "linux")]
use zbus::blocking::{Connection as ZbusConnection, Proxy as ZbusProxy};
#[cfg(target_os = "linux")]
use zbus::zvariant::OwnedObjectPath;

/// GNOME/Mutter RemoteDesktop session. When linked to a screen cast stream it
/// supports absolute pointer motion in stream coordinates.
#[cfg(target_os = "linux")]
pub struct MutterSession {
    conn: ZbusConnection,
    session_path: OwnedObjectPath,
    stream: Option<(String, u32, u32)>,
}

#[cfg(target_os = "linux")]
impl MutterSession {
    fn new() -> Option<Self> {
        let conn = ZbusConnection::session().ok()?;
        let proxy = ZbusProxy::new(
            &conn,
            "org.gnome.Mutter.RemoteDesktop",
            "/org/gnome/Mutter/RemoteDesktop",
            "org.gnome.Mutter.RemoteDesktop",
        ).ok()?;
        let session_path: OwnedObjectPath = proxy.call("CreateSession", &()).ok()?;
        let () = {
            let session_proxy = ZbusProxy::new(
                &conn,
                "org.gnome.Mutter.RemoteDesktop",
                &session_path,
                "org.gnome.Mutter.RemoteDesktop.Session",
            ).ok()?;
            session_proxy.call("Start", &()).ok()?
        };
        println!("✅ [NovaDesk Input] Controllo nativo Wayland attivo tramite org.gnome.Mutter.RemoteDesktop (Zero popup, zero root)!");
        Some(Self { conn, session_path, stream: None })
    }

    pub fn stream_path(&self) -> Option<&str> {
        self.stream.as_ref().map(|(path, _, _)| path.as_str())
    }

    pub fn linked(conn: ZbusConnection, session_path: OwnedObjectPath, stream_path: String, width: u32, height: u32) -> Self {
        Self { conn, session_path, stream: Some((stream_path, width, height)) }
    }

    fn proxy(&self) -> Option<ZbusProxy<'_>> {
        ZbusProxy::new(
            &self.conn,
            "org.gnome.Mutter.RemoteDesktop",
            &self.session_path,
            "org.gnome.Mutter.RemoteDesktop.Session",
        ).ok()
    }

    fn move_mouse_absolute(&self, norm_x: f64, norm_y: f64) -> bool {
        let Some((ref stream, w, h)) = self.stream else { return false };
        if let Some(p) = self.proxy() {
            let x = norm_x.clamp(0.0, 1.0) * (w.saturating_sub(1)) as f64;
            let y = norm_y.clamp(0.0, 1.0) * (h.saturating_sub(1)) as f64;
            // No reply awaited: moves come up to 125 a second, and waiting for the
            // compositor's main loop to answer each one held the next ones back
            let _ = p.call_noreply("NotifyPointerMotionAbsolute", &(stream.as_str(), x, y));
        }
        true
    }

    fn move_mouse_relative(&self, dx: f64, dy: f64) {
        if let Some(p) = self.proxy() {
            let _ = p.call_noreply("NotifyPointerMotionRelative", &(dx, dy));
        }
    }

    fn mouse_button(&self, button: i32, pressed: bool) {
        if let Some(p) = self.proxy() {
            let _ = p.call::<_, _, ()>("NotifyPointerButton", &(button, pressed));
        }
    }

    /// Discrete wheel clicks (`axis`: 0 = vertical with positive down, 1 = horizontal with positive right).
    fn mouse_wheel_axis(&self, axis: u32, steps: i32) {
        if let Some(p) = self.proxy() {
            let _ = p.call::<_, _, ()>("NotifyPointerAxisDiscrete", &(axis, steps));
        }
    }

    fn keysym(&self, keysym: u32, pressed: bool) {
        if let Some(p) = self.proxy() {
            let _ = p.call::<_, _, ()>("NotifyKeyboardKeysym", &(keysym, pressed));
        }
    }
}

/// Keys remembered as held down: more than any hand presses at once.
const MAX_HELD_KEYS: usize = 32;

/// How long after a viewer's move the reported pointer may still lag behind it.
const POINTER_SETTLE: Duration = Duration::from_millis(150);

/// Trackpad pixels corresponding to one discrete mouse-wheel notch (~3 lines).
const WHEEL_STEP_PX: f64 = 120.0;
/// Idle gap after which sub-step scroll remainders are cleared.
const WHEEL_RESET_IDLE: Duration = Duration::from_millis(500);

#[derive(Default)]
struct WheelAccumulator {
    rem_x: f64,
    rem_y: f64,
    last_at: Option<Instant>,
}

impl WheelAccumulator {
    fn push(&mut self, px_x: f64, px_y: f64, now: Instant) -> (i64, i64) {
        if self.last_at.is_some_and(|t| now.saturating_duration_since(t) > WHEEL_RESET_IDLE) {
            self.rem_x = 0.0;
            self.rem_y = 0.0;
        }
        if px_x != 0.0 || px_y != 0.0 {
            self.last_at = Some(now);
        }
        (Self::step(&mut self.rem_x, px_x), Self::step(&mut self.rem_y, px_y))
    }

    fn step(rem: &mut f64, delta: f64) -> i64 {
        if !delta.is_finite() || delta == 0.0 {
            return 0;
        }
        // Reversing scroll direction starts fresh instead of cancelling leftover pixels
        if *rem != 0.0 && delta.signum() != rem.signum() {
            *rem = 0.0;
        }
        let total = *rem + delta;
        let steps = ((total + total.signum() * 1e-6) / WHEEL_STEP_PX).trunc() as i64;
        *rem = total - (steps as f64) * WHEEL_STEP_PX;
        if rem.abs() < 1e-6 {
            *rem = 0.0;
        }
        steps
    }
}

pub struct InputController {
    #[cfg(target_os = "linux")]
    mutter: Mutex<Option<MutterSession>>,
    /// Session bound to the active screen cast stream; takes precedence over `mutter`.
    #[cfg(target_os = "linux")]
    linked: Mutex<Option<MutterSession>>,
    #[cfg(target_os = "linux")]
    uinput: Mutex<Option<VirtualDevice>>,
    enigo: Mutex<Option<Enigo>>,
    /// Keys the viewers hold down (`code`, `key`): released when a viewer leaves or
    /// loses the focus, or a modifier whose release got lost would stay pressed here.
    held_keys: Mutex<Vec<(String, String)>>,
    /// Mouse buttons pressed by the viewers and not released yet.
    held_buttons: Mutex<Vec<i64>>,
    last_abs_pos: Mutex<(i32, i32)>,
    /// Where the viewer last put the pointer, and when (`None`: moved by deltas).
    viewer_pointer: Mutex<Option<((i32, i32), Instant)>>,
    /// Sub-step pixel remainders from smooth trackpad / wheel scrolling.
    wheel_accum: Mutex<WheelAccumulator>,
    /// Desktop agent of the system service: when it runs, input goes through
    /// it and also reaches the UAC prompt, the lock screen and admin windows.
    #[cfg(windows)]
    agent: crate::agent::AgentLink,
    /// Modifiers held by the viewer (`MOD_*`): they decide whether a printable key is
    /// typed as text or pressed as a shortcut key.
    #[cfg(windows)]
    held_mods: Mutex<u8>,
    /// Virtual keys of printable keys pressed as shortcuts and not yet released.
    #[cfg(windows)]
    shortcut_keys: Mutex<Vec<u32>>,
}

#[cfg(windows)]
const MOD_CTRL: u8 = 1;
#[cfg(windows)]
const MOD_ALT: u8 = 2;
#[cfg(windows)]
const MOD_META: u8 = 4;
#[cfg(windows)]
const MOD_ALTGR: u8 = 8;

impl InputController {
    pub fn new() -> Self {
        #[cfg(target_os = "linux")]
        let mutter = MutterSession::new();

        #[cfg(target_os = "linux")]
        let uinput = if mutter.is_none() {
            Self::init_uinput()
        } else {
            None
        };

        let enigo = match Enigo::new(&Settings::default()) {
            Ok(e) => Some(e),
            Err(err) => {
                eprintln!("⚠️ [NovaDesk Input] Errore inizializzazione Enigo: {:?}", err);
                None
            }
        };

        Self {
            #[cfg(target_os = "linux")]
            mutter: Mutex::new(mutter),
            #[cfg(target_os = "linux")]
            linked: Mutex::new(None),
            #[cfg(target_os = "linux")]
            uinput: Mutex::new(uinput),
            enigo: Mutex::new(enigo),
            held_keys: Mutex::new(Vec::new()),
            held_buttons: Mutex::new(Vec::new()),
            last_abs_pos: Mutex::new((960, 540)),
            viewer_pointer: Mutex::new(None),
            wheel_accum: Mutex::new(WheelAccumulator::default()),
            #[cfg(windows)]
            agent: crate::agent::AgentLink::new(),
            #[cfg(windows)]
            held_mods: Mutex::new(0),
            #[cfg(windows)]
            shortcut_keys: Mutex::new(Vec::new()),
        }
    }

    #[cfg(target_os = "linux")]
    pub fn set_linked_session(&self, session: MutterSession) {
        *self.linked.lock().unwrap() = Some(session);
    }

    /// Detaches the linked session, unless another viewer has replaced it meanwhile.
    #[cfg(target_os = "linux")]
    pub fn clear_linked_session(&self, stream_path: &str) {
        let mut guard = self.linked.lock().unwrap();
        let is_ours = guard
            .as_ref()
            .and_then(|m| m.stream.as_ref())
            .is_some_and(|(path, _, _)| path == stream_path);
        if is_ours {
            *guard = None;
        }
    }

    /// Runs `f` on the linked Mutter session if present, otherwise on the global one.
    #[cfg(target_os = "linux")]
    fn with_mutter<R>(&self, f: impl FnOnce(&MutterSession) -> R) -> Option<R> {
        if let Some(ref m) = *self.linked.lock().unwrap() {
            return Some(f(m));
        }
        self.mutter.lock().unwrap().as_ref().map(f)
    }

    #[cfg(target_os = "linux")]
    fn init_uinput() -> Option<VirtualDevice> {
        let mut keys = AttributeSet::<KeyCode>::new();
        keys.insert(KeyCode::BTN_LEFT);
        keys.insert(KeyCode::BTN_RIGHT);
        keys.insert(KeyCode::BTN_MIDDLE);
        keys.insert(KeyCode::BTN_SIDE);
        keys.insert(KeyCode::BTN_EXTRA);
        keys.insert(KeyCode::BTN_TOUCH);
        for code in 1..255 {
            keys.insert(KeyCode(code));
        }

        let mut rel_axes = AttributeSet::<RelativeAxisCode>::new();
        rel_axes.insert(RelativeAxisCode::REL_X);
        rel_axes.insert(RelativeAxisCode::REL_Y);
        rel_axes.insert(RelativeAxisCode::REL_WHEEL);
        rel_axes.insert(RelativeAxisCode::REL_HWHEEL);

        let abs_x = UinputAbsSetup::new(
            AbsoluteAxisCode::ABS_X,
            AbsInfo::new(0, 0, 32767, 0, 0, 0),
        );
        let abs_y = UinputAbsSetup::new(
            AbsoluteAxisCode::ABS_Y,
            AbsInfo::new(0, 0, 32767, 0, 0, 0),
        );

        let dev_result = VirtualDevice::builder()
            .and_then(|b| b.name("NovaDesk Virtual Input").with_keys(&keys))
            .and_then(|b| b.with_relative_axes(&rel_axes))
            .and_then(|b| b.with_absolute_axis(&abs_x))
            .and_then(|b| b.with_absolute_axis(&abs_y))
            .and_then(|b| b.build());

        match dev_result {
            Ok(dev) => {
                println!("✅ [NovaDesk Input] Dispositivo virtuale uinput attivo!");
                Some(dev)
            }
            Err(e) => {
                eprintln!("ℹ️ [NovaDesk Input] /dev/uinput non disponibile ({:?})", e);
                None
            }
        }
    }

    #[cfg(target_os = "linux")]
    fn emit_uinput(&self, events: &[InputEvent]) -> bool {
        let mut u_guard = self.uinput.lock().unwrap();
        if let Some(ref mut dev) = *u_guard {
            let _ = dev.emit(events);
            return true;
        }
        false
    }

    fn with_enigo<F, R>(&self, f: F) -> Option<R>
    where
        F: FnOnce(&mut Enigo) -> R,
    {
        let mut guard = self.enigo.lock().unwrap();
        if let Some(ref mut enigo) = *guard {
            Some(f(enigo))
        } else {
            if let Ok(mut new_enigo) = Enigo::new(&Settings::default()) {
                let res = f(&mut new_enigo);
                *guard = Some(new_enigo);
                Some(res)
            } else {
                None
            }
        }
    }

    /// Sends `op` through the system service's agent; false if it is not running.
    #[cfg(windows)]
    fn via_agent(&self, op: crate::agent::InputOp) -> bool {
        self.agent.input(op)
    }

    /// True if the system service's agent is running for this session.
    #[cfg(windows)]
    pub fn system_agent_available(&self) -> bool {
        self.agent.available()
    }

    /// Current pointer position in desktop coordinates (used to draw the cursor
    /// on captured frames, since screen grabs do not include it).
    pub fn cursor_position(&self) -> Option<(i32, i32)> {
        self.with_enigo(|e| e.location().ok()).flatten()
    }

    /// Moves the pointer to a normalized (0..1) position of the captured monitor,
    /// given its desktop origin and size.
    pub fn move_mouse_normalized(&self, norm_x: f64, norm_y: f64, origin: (i32, i32), size: (u32, u32)) {
        #[cfg(target_os = "linux")]
        if self.with_mutter(|m| m.move_mouse_absolute(norm_x, norm_y)) == Some(true) {
            return;
        }
        let x = origin.0 + (norm_x.clamp(0.0, 1.0) * size.0 as f64) as i32;
        let y = origin.1 + (norm_y.clamp(0.0, 1.0) * size.1 as f64) as i32;
        *self.viewer_pointer.lock().unwrap() = Some(((x, y), Instant::now()));
        self.move_mouse(x, y);
    }

    pub fn move_mouse(&self, x: i32, y: i32) {
        #[cfg(target_os = "linux")]
        {
            // X11 session: XTest puts the pointer exactly there. The relative motion below
            // goes through pointer acceleration and from a guessed start: with GNOME on
            // Xorg the pointer landed far from the viewer's (asked 540,360, got 1114,1233)
            if std::env::var("XDG_SESSION_TYPE").is_ok_and(|v| v == "x11")
                && self.with_enigo(|e| e.move_mouse(x, y, Coordinate::Abs).is_ok()) == Some(true)
            {
                *self.last_abs_pos.lock().unwrap() = (x, y);
                return;
            }
            // Without an absolute-capable backend, emulate absolute motion with deltas
            let (dx, dy) = {
                let mut pos_guard = self.last_abs_pos.lock().unwrap();
                let d = ((x - pos_guard.0) as f64, (y - pos_guard.1) as f64);
                *pos_guard = (x, y);
                d
            };

            if self.with_mutter(|m| m.move_mouse_relative(dx, dy)).is_some() {
                return;
            }

            let ev_x = InputEvent::new(EventType::RELATIVE.0, RelativeAxisCode::REL_X.0, dx as i32);
            let ev_y = InputEvent::new(EventType::RELATIVE.0, RelativeAxisCode::REL_Y.0, dy as i32);
            if self.emit_uinput(&[ev_x, ev_y]) {
                return;
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            *self.last_abs_pos.lock().unwrap() = (x, y);
        }
        #[cfg(windows)]
        if self.via_agent(crate::agent::InputOp::MoveAbs { x, y }) {
            return;
        }

        self.with_enigo(|e| {
            let _ = e.move_mouse(x, y, Coordinate::Abs);
        });
    }

    /// The pointer at `pos` was moved by someone at this computer, not by the
    /// viewer: then the frames show it even when the viewer hides it.
    pub fn moved_on_host(&self, pos: (i32, i32)) -> bool {
        match *self.viewer_pointer.lock().unwrap() {
            // Right after a move the system may still report the old position
            Some(((x, y), at)) => {
                at.elapsed() > POINTER_SETTLE && ((pos.0 - x).abs() > 2 || (pos.1 - y).abs() > 2)
            }
            None => true,
        }
    }

    pub fn move_mouse_relative(&self, dx: i32, dy: i32) {
        *self.viewer_pointer.lock().unwrap() = None;
        #[cfg(target_os = "linux")]
        {
            if self.with_mutter(|m| m.move_mouse_relative(dx as f64, dy as f64)).is_some() {
                return;
            }

            let ev_x = InputEvent::new(EventType::RELATIVE.0, RelativeAxisCode::REL_X.0, dx);
            let ev_y = InputEvent::new(EventType::RELATIVE.0, RelativeAxisCode::REL_Y.0, dy);
            if self.emit_uinput(&[ev_x, ev_y]) {
                return;
            }
        }

        #[cfg(windows)]
        if self.via_agent(crate::agent::InputOp::MoveRel { dx, dy }) {
            return;
        }

        self.with_enigo(|e| {
            let _ = e.move_mouse(dx, dy, Coordinate::Rel);
        });
    }

    #[cfg(target_os = "linux")]
    fn evdev_button(button: i64) -> KeyCode {
        match button {
            2 => KeyCode::BTN_RIGHT,
            1 => KeyCode::BTN_MIDDLE,
            _ => KeyCode::BTN_LEFT,
        }
    }

    fn button_event(&self, button: i64, direction: Direction) {
        {
            let mut held = self.held_buttons.lock().unwrap();
            held.retain(|&b| b != button);
            if direction == Direction::Press && (0..=4).contains(&button) {
                held.push(button);
            }
        }
        #[cfg(target_os = "linux")]
        {
            let key = Self::evdev_button(button);
            let handled = self.with_mutter(|m| match direction {
                Direction::Press => m.mouse_button(key.0 as i32, true),
                Direction::Release => m.mouse_button(key.0 as i32, false),
                Direction::Click => {
                    m.mouse_button(key.0 as i32, true);
                    std::thread::sleep(std::time::Duration::from_millis(15));
                    m.mouse_button(key.0 as i32, false);
                }
            });
            if handled.is_some() {
                return;
            }

            let events: Vec<InputEvent> = match direction {
                Direction::Press => vec![InputEvent::new(EventType::KEY.0, key.0, 1)],
                Direction::Release => vec![InputEvent::new(EventType::KEY.0, key.0, 0)],
                Direction::Click => vec![
                    InputEvent::new(EventType::KEY.0, key.0, 1),
                    InputEvent::new(EventType::KEY.0, key.0, 0),
                ],
            };
            if self.emit_uinput(&events) {
                return;
            }
        }

        let btn = Self::map_mouse_button(button);
        #[cfg(windows)]
        if self.via_agent(crate::agent::InputOp::Button { button: btn, direction }) {
            return;
        }
        self.with_enigo(|e| {
            let _ = e.button(btn, direction);
        });
    }

    pub fn mouse_down(&self, button: i64) {
        self.button_event(button, Direction::Press);
    }

    pub fn mouse_up(&self, button: i64) {
        self.button_event(button, Direction::Release);
    }

    pub fn mouse_click(&self, button: i64) {
        self.button_event(button, Direction::Click);
    }

    pub fn mouse_wheel(&self, delta_y: i64) {
        if delta_y == 0 {
            return;
        }
        #[cfg(target_os = "linux")]
        {
            if self.with_mutter(|m| m.mouse_wheel_axis(0, -delta_y as i32)).is_some() {
                return;
            }

            let ev = InputEvent::new(EventType::RELATIVE.0, RelativeAxisCode::REL_WHEEL.0, delta_y as i32);
            if self.emit_uinput(&[ev]) {
                return;
            }
        }

        // Positive delta_y means "scroll up" on the wire; enigo uses positive = down
        #[cfg(windows)]
        if self.via_agent(crate::agent::InputOp::Scroll { amount: -delta_y as i32 }) {
            return;
        }
        self.with_enigo(|e| {
            let _ = e.scroll(-delta_y as i32, Axis::Vertical);
        });
    }

    pub fn mouse_wheel_horizontal(&self, delta_x: i64) {
        if delta_x == 0 {
            return;
        }
        #[cfg(target_os = "linux")]
        {
            if self.with_mutter(|m| m.mouse_wheel_axis(1, delta_x as i32)).is_some() {
                return;
            }

            let ev = InputEvent::new(EventType::RELATIVE.0, RelativeAxisCode::REL_HWHEEL.0, delta_x as i32);
            if self.emit_uinput(&[ev]) {
                return;
            }
        }

        // Positive delta_x scrolls right on both the wire and enigo's Horizontal axis
        self.with_enigo(|e| {
            let _ = e.scroll(delta_x as i32, Axis::Horizontal);
        });
    }

    /// Accumulates smooth wheel/trackpad pixel deltas (120 px per step) and injects discrete steps.
    pub fn mouse_wheel_pixels(&self, px_x: f64, px_y: f64) {
        let (steps_x, steps_y) = self.wheel_accum.lock().unwrap().push(px_x, px_y, Instant::now());
        if steps_y != 0 {
            self.mouse_wheel(steps_y);
        }
        if steps_x != 0 {
            self.mouse_wheel_horizontal(steps_x);
        }
    }

    pub fn text_input(&self, text: &str) {
        #[cfg(target_os = "linux")]
        {
            let handled = self.with_mutter(|m| {
                for ch in text.chars() {
                    let sym = Self::char_keysym(ch);
                    m.keysym(sym, true);
                    m.keysym(sym, false);
                }
            });
            if handled.is_some() {
                return;
            }
        }

        #[cfg(windows)]
        if self.via_agent(crate::agent::InputOp::Text { text: text.to_string() }) {
            return;
        }
        self.with_enigo(|e| {
            let _ = e.text(text);
        });
    }

    fn key_event(&self, code: &str, key: &str, pressed: bool) {
        // Released as it was pressed: letting Shift go first turns `/` into `7`, and
        // releasing `7` would leave `/` down
        let mut pressed_as = None;
        {
            // Same key: same `code`, or same `key` on keyboards that send no code
            let same = |held: &(String, String)| if code.is_empty() { held.1 == key } else { held.0 == code };
            let mut held = self.held_keys.lock().unwrap();
            let at = held.iter().position(same);
            match (pressed, at) {
                (true, None) if held.len() < MAX_HELD_KEYS => held.push((code.to_string(), key.to_string())),
                (false, Some(i)) => {
                    pressed_as = Some(held.swap_remove(i));
                }
                _ => {}
            }
        }
        let (code, key) = pressed_as.as_ref().map_or((code, key), |(c, k)| (c.as_str(), k.as_str()));
        self.inject_key(code, key, pressed);
    }

    /// Releases every key and mouse button the viewers still hold down.
    pub fn release_all(&self) {
        let buttons = std::mem::take(&mut *self.held_buttons.lock().unwrap());
        for button in buttons {
            self.mouse_up(button);
        }
        let held = std::mem::take(&mut *self.held_keys.lock().unwrap());
        for (code, key) in held.iter().rev() {
            self.inject_key(code, key, false);
        }
        #[cfg(windows)]
        {
            *self.held_mods.lock().unwrap() = 0;
            let shortcuts = std::mem::take(&mut *self.shortcut_keys.lock().unwrap());
            for vk in shortcuts {
                self.press_key(Key::Other(vk), false);
            }
        }
    }

    fn inject_key(&self, code: &str, key: &str, pressed: bool) {
        #[cfg(target_os = "linux")]
        if let Some(sym) = Self::map_keysym(code, key)
            && self.with_mutter(|m| m.keysym(sym, pressed)).is_some()
        {
            return;
        }

        #[cfg(windows)]
        if self.windows_char_key(key, pressed) {
            return;
        }

        if let Some(k) = Self::map_key(code, key) {
            self.press_key(k, pressed);
        }
    }

    fn press_key(&self, k: Key, pressed: bool) {
        let direction = if pressed { Direction::Press } else { Direction::Release };
        #[cfg(windows)]
        if self.via_agent(crate::agent::InputOp::Key { key: k, direction }) {
            return;
        }
        self.with_enigo(|e| {
            let _ = e.key(k, direction);
        });
    }

    /// Windows: a key that produces a character. Without Ctrl/Alt/Win it is typed as
    /// text, so Shift, Caps Lock and AltGr give exactly what the viewer's keyboard
    /// wrote, whatever the layout of this PC. With them it is a shortcut (Ctrl+C) and
    /// goes as the virtual key of this PC's layout. enigo's own Key::Unicode keeps
    /// VkKeyScan's shift-state byte in the virtual key, so 'A', '!' or '@' came out
    /// as an invalid key and nothing was typed.
    #[cfg(windows)]
    fn windows_char_key(&self, key: &str, pressed: bool) -> bool {
        let mut chars = key.chars();
        let c = match (chars.next(), chars.next()) {
            (Some(c), None) if c != ' ' && !c.is_control() => c,
            _ => {
                let bit = match key {
                    "Control" => MOD_CTRL,
                    "Alt" => MOD_ALT,
                    "Meta" | "OS" => MOD_META,
                    "AltGraph" => MOD_ALTGR,
                    _ => return false,
                };
                let mut mods = self.held_mods.lock().unwrap();
                if pressed { *mods |= bit } else { *mods &= !bit }
                // AltGr has no enigo key: right Alt is AltGr on the layouts that have it
                if bit == MOD_ALTGR {
                    drop(mods);
                    self.press_key(Key::Other(0xA5), pressed); // VK_RMENU
                    return true;
                }
                return false;
            }
        };
        let mods = *self.held_mods.lock().unwrap();
        if pressed && (mods & MOD_ALTGR != 0 || mods & (MOD_CTRL | MOD_ALT | MOD_META) == 0) {
            self.text_input(&c.to_string());
            return true;
        }
        let Some(vk) = Self::layout_vk(c) else { return true };
        // Released only if it went down as a shortcut key: Ctrl may be let go first
        let mut down = self.shortcut_keys.lock().unwrap();
        if pressed {
            if !down.contains(&vk) {
                down.push(vk);
            }
        } else if let Some(i) = down.iter().position(|&k| k == vk) {
            down.swap_remove(i);
        } else {
            return true;
        }
        drop(down);
        self.press_key(Key::Other(vk), pressed);
        true
    }

    /// Virtual key of this PC's layout for a character, without the modifiers it needs
    /// (the viewer sends its own Shift).
    #[cfg(windows)]
    fn layout_vk(c: char) -> Option<u32> {
        use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyboardLayout, VkKeyScanExW};
        use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
        let mut buf = [0u16; 2];
        let utf16 = c.encode_utf16(&mut buf);
        if utf16.len() != 1 {
            return None;
        }
        // Low byte: virtual key; high byte: Shift/Ctrl/Alt needed. -1 when there is no key.
        let scan = unsafe {
            let thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
            VkKeyScanExW(utf16[0], GetKeyboardLayout(thread))
        };
        (scan != -1).then_some((scan as u16 & 0xff) as u32)
    }

    pub fn key_down(&self, code: &str, key: &str) {
        self.key_event(code, key, true);
    }

    pub fn key_up(&self, code: &str, key: &str) {
        self.key_event(code, key, false);
    }

    fn tap_combo(&self, keys: &[(&str, &str)]) {
        for (code, key) in keys {
            self.key_event(code, key, true);
        }
        for (code, key) in keys.iter().rev() {
            self.key_event(code, key, false);
        }
    }

    pub fn special_key(&self, key: &str) {
        let normalized: String = key
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase();
        match normalized.as_str() {
            "meta" | "win" | "windows" | "super" => self.tap_combo(&[("MetaLeft", "Meta")]),
            "escape" | "esc" => self.tap_combo(&[("Escape", "Escape")]),
            "tab" => self.tap_combo(&[("Tab", "Tab")]),
            // Windows ignores an injected Ctrl+Alt+Del (Secure Attention Sequence):
            // only the system service can send it. On GNOME it opens the log-out dialog.
            #[cfg(windows)]
            "ctrlaltdel" | "ctrlaltcanc" if self.via_agent(crate::agent::InputOp::CtrlAltDel) => {}
            "ctrlaltdel" | "ctrlaltcanc" => self.tap_combo(&[
                ("ControlLeft", "Control"),
                ("AltLeft", "Alt"),
                ("Delete", "Delete"),
            ]),
            _ => {}
        }
    }

    fn map_mouse_button(button: i64) -> Button {
        match button {
            1 => Button::Middle,
            2 => Button::Right,
            _ => Button::Left,
        }
    }

    /// X11 keysym for a Unicode character.
    #[cfg(target_os = "linux")]
    fn char_keysym(ch: char) -> u32 {
        match ch {
            '\n' | '\r' => 0xff0d,
            '\t' => 0xff09,
            c if (c as u32) >= 0x20 && (c as u32) <= 0x7e => c as u32,
            c if (c as u32) >= 0xa0 && (c as u32) <= 0xff => c as u32,
            c => 0x0100_0000 + c as u32,
        }
    }

    /// Maps a browser KeyboardEvent (code, key) to an X11 keysym.
    #[cfg(target_os = "linux")]
    fn map_keysym(code: &str, key: &str) -> Option<u32> {
        let sym = match key {
            "Enter" | "Return" => 0xff0d,
            "Backspace" => 0xff08,
            "Tab" => 0xff09,
            "Escape" => 0xff1b,
            "Space" | " " => 0x0020,
            "ArrowLeft" | "Left" => 0xff51,
            "ArrowUp" | "Up" => 0xff52,
            "ArrowRight" | "Right" => 0xff53,
            "ArrowDown" | "Down" => 0xff54,
            "Control" => if code == "ControlRight" { 0xffe4 } else { 0xffe3 },
            "Shift" => if code == "ShiftRight" { 0xffe2 } else { 0xffe1 },
            "Alt" => 0xffe9,
            "AltGraph" => 0xfe03,
            "Meta" | "OS" | "Super" => 0xffeb,
            "CapsLock" => 0xffe5,
            "Delete" => 0xffff,
            "Insert" => 0xff63,
            "Home" => 0xff50,
            "End" => 0xff57,
            "PageUp" => 0xff55,
            "PageDown" => 0xff56,
            "ContextMenu" => 0xff67,
            "PrintScreen" => 0xff61,
            _ => {
                if let Some(n) = key.strip_prefix('F').and_then(|n| n.parse::<u32>().ok())
                    && (1..=12).contains(&n)
                {
                    return Some(0xffbe + n - 1);
                }
                let mut chars = key.chars();
                match (chars.next(), chars.next()) {
                    (Some(c), None) => Self::char_keysym(c),
                    _ => return None,
                }
            }
        };
        Some(sym)
    }

    fn map_key(code: &str, key: &str) -> Option<Key> {
        match key {
            "Enter" | "Return" => Some(Key::Return),
            "Backspace" => Some(Key::Backspace),
            "Tab" => Some(Key::Tab),
            "Escape" => Some(Key::Escape),
            "Space" | " " => Some(Key::Space),
            "ArrowUp" | "Up" => Some(Key::UpArrow),
            "ArrowDown" | "Down" => Some(Key::DownArrow),
            "ArrowLeft" | "Left" => Some(Key::LeftArrow),
            "ArrowRight" | "Right" => Some(Key::RightArrow),
            "Control" => Some(Key::Control),
            "Alt" => Some(Key::Alt),
            "Shift" => Some(Key::Shift),
            "Meta" | "OS" => Some(Key::Meta),
            "Delete" => Some(Key::Delete),
            "Home" => Some(Key::Home),
            "End" => Some(Key::End),
            "PageUp" => Some(Key::PageUp),
            "PageDown" => Some(Key::PageDown),
            "CapsLock" => Some(Key::CapsLock),
            "F1" => Some(Key::F1),
            "F2" => Some(Key::F2),
            "F3" => Some(Key::F3),
            "F4" => Some(Key::F4),
            "F5" => Some(Key::F5),
            "F6" => Some(Key::F6),
            "F7" => Some(Key::F7),
            "F8" => Some(Key::F8),
            "F9" => Some(Key::F9),
            "F10" => Some(Key::F10),
            "F11" => Some(Key::F11),
            "F12" => Some(Key::F12),
            _ => {
                if key.chars().count() == 1 {
                    Some(Key::Unicode(key.chars().next().unwrap()))
                } else if code.starts_with("Key") && code.len() == 4 {
                    let ch = code.chars().nth(3).unwrap().to_ascii_lowercase();
                    Some(Key::Unicode(ch))
                } else if code.starts_with("Digit") && code.len() == 6 {
                    let ch = code.chars().nth(5).unwrap();
                    Some(Key::Unicode(ch))
                } else {
                    None
                }
            }
        }
    }
}

impl Default for InputController {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wheel_accumulator_converts_trackpad_pixels_and_classic_notches() {
        let mut acc = WheelAccumulator::default();
        let t0 = Instant::now();

        // Small trackpad deltas accumulate until 120 px (~1 wheel notch)
        assert_eq!(acc.push(0.0, 40.0, t0), (0, 0));
        assert_eq!(acc.push(0.0, 40.0, t0 + Duration::from_millis(16)), (0, 0));
        assert_eq!(acc.push(0.0, 40.0, t0 + Duration::from_millis(32)), (0, 1));

        // Classic mouse wheel notches (120 px) always yield 1 exact step per notch
        assert_eq!(acc.push(0.0, -120.0, t0 + Duration::from_millis(48)), (0, -1));
        assert_eq!(acc.push(0.0, -120.0, t0 + Duration::from_millis(64)), (0, -1));
        assert_eq!(acc.push(120.0, 0.0, t0 + Duration::from_millis(80)), (1, 0));

        // Direction change discards old remainder instead of opposing the new gesture
        assert_eq!(acc.push(0.0, 90.0, t0 + Duration::from_millis(96)), (0, 0));
        assert_eq!(acc.push(0.0, -120.0, t0 + Duration::from_millis(112)), (0, -1));

        // Idle timeout discards stale sub-step remainder
        assert_eq!(acc.push(0.0, 90.0, t0 + Duration::from_millis(128)), (0, 0));
        assert_eq!(acc.push(0.0, 50.0, t0 + Duration::from_millis(800)), (0, 0));
    }
}
