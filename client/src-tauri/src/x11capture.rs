//! Screen capture on X11 through shared memory (MIT-SHM).
//!
//! xcap opens a new X connection for every frame and gets the pixels with a plain
//! `GetImage`: the X server copies the whole screen through the socket and xcap then
//! converts it pixel by pixel. Measured on a 2160x1440 screen: ~31 ms per frame, which
//! held X11 hosts at ~25 fps and kept a core busy even on a still screen (the loop
//! looks for changes 60 times a second). Here the server writes the pixels straight
//! into a shared segment reused from frame to frame, and they are taken as they are
//! (BGRX, 4 bytes per pixel).

use xcb::{shm, x};

pub struct X11Capture {
    conn: xcb::Connection,
    root: x::Window,
    seg: shm::Seg,
    addr: *mut u8,
    size: usize,
    x: i16,
    y: i16,
    width: u16,
    height: u16,
}

// The segment is only read through `&mut self`, on one thread at a time
unsafe impl Send for X11Capture {}

impl X11Capture {
    /// A capture of the screen area at (`x`, `y`), `width` x `height` pixels.
    pub fn new(x: i32, y: i32, width: u32, height: u32) -> Result<Self, String> {
        let (conn, screen) = xcb::Connection::connect_with_extensions(None, &[], &[xcb::Extension::Shm])
            .map_err(|e| e.to_string())?;
        if !conn.active_extensions().any(|e| e == xcb::Extension::Shm) {
            return Err("estensione MIT-SHM assente".into());
        }
        let root = conn
            .get_setup()
            .roots()
            .nth(screen.max(0) as usize)
            .ok_or("schermo X11 non trovato")?
            .root();
        let (width, height) = (u16::try_from(width).map_err(|e| e.to_string())?, u16::try_from(height).map_err(|e| e.to_string())?);
        let (x, y) = (i16::try_from(x).map_err(|e| e.to_string())?, i16::try_from(y).map_err(|e| e.to_string())?);
        let size = width as usize * height as usize * 4;
        if size == 0 {
            return Err("area vuota".into());
        }
        unsafe {
            let shmid = libc::shmget(libc::IPC_PRIVATE, size, libc::IPC_CREAT | 0o600);
            if shmid < 0 {
                return Err(std::io::Error::last_os_error().to_string());
            }
            let addr = libc::shmat(shmid, std::ptr::null(), libc::SHM_RDONLY);
            if addr as isize == -1 {
                let e = std::io::Error::last_os_error().to_string();
                libc::shmctl(shmid, libc::IPC_RMID, std::ptr::null_mut());
                return Err(e);
            }
            let seg: shm::Seg = conn.generate_id();
            let attached = conn.send_request_checked(&shm::Attach { shmseg: seg, shmid: shmid as u32, read_only: false });
            let attached = conn.check_request(attached);
            // Freed by the system once both sides have detached it, even if this process dies
            libc::shmctl(shmid, libc::IPC_RMID, std::ptr::null_mut());
            let capture = Self { conn, root, seg, addr: addr as *mut u8, size, x, y, width, height };
            attached.map_err(|e| format!("MIT-SHM non utilizzabile ({e:?})"))?;
            Ok(capture)
        }
    }

    /// Whether this capture covers the screen area at (`x`, `y`), `width` x `height`.
    pub fn covers(&self, x: i32, y: i32, width: u32, height: u32) -> bool {
        (self.x as i32, self.y as i32, self.width as u32, self.height as u32) == (x, y, width, height)
    }

    /// The pixels of the area now: BGRX, packed rows, width and height. They stay
    /// valid until the next capture (copied only if the caller keeps them).
    pub fn capture(&mut self) -> Result<(&[u8], u32, u32), String> {
        let cookie = self.conn.send_request(&shm::GetImage {
            drawable: x::Drawable::Window(self.root),
            x: self.x,
            y: self.y,
            width: self.width,
            height: self.height,
            plane_mask: u32::MAX,
            format: x::ImageFormat::ZPixmap as u8,
            shmseg: self.seg,
            offset: 0,
        });
        let reply = self.conn.wait_for_reply(cookie).map_err(|e| e.to_string())?;
        if !matches!(reply.depth(), 24 | 32) || (reply.size() as usize) < self.size {
            return Err(format!("formato dello schermo X11 non gestito (profondità {})", reply.depth()));
        }
        let pixels = unsafe { std::slice::from_raw_parts(self.addr, self.size) };
        Ok((pixels, self.width as u32, self.height as u32))
    }
}

impl Drop for X11Capture {
    fn drop(&mut self) {
        let _ = self.conn.send_and_check_request(&shm::Detach { shmseg: self.seg });
        unsafe {
            libc::shmdt(self.addr as *const libc::c_void);
        }
    }
}

#[cfg(test)]
mod tests {
    /// Compares with xcap on the running X11 session: run by hand with `--ignored`.
    #[test]
    #[ignore]
    fn shm_capture_matches_xcap() {
        let monitor = xcap::Monitor::all().unwrap().into_iter().next().unwrap();
        let (x, y, w, h) = (monitor.x().unwrap(), monitor.y().unwrap(), monitor.width().unwrap(), monitor.height().unwrap());
        let mut cap = super::X11Capture::new(x, y, w, h).unwrap();
        let start = std::time::Instant::now();
        for _ in 0..20 {
            cap.capture().unwrap();
        }
        let shm_ms = start.elapsed().as_secs_f64() * 1000.0 / 20.0;
        let start = std::time::Instant::now();
        let img = monitor.capture_image().unwrap();
        let xcap_ms = start.elapsed().as_secs_f64() * 1000.0;
        let (data, cw, ch) = cap.capture().unwrap();
        let data = data.to_vec();
        println!("{w}x{h}: MIT-SHM {shm_ms:.1} ms, xcap {xcap_ms:.1} ms");
        assert_eq!((cw, ch), img.dimensions());
        // Same pixels (BGRX against RGBA), allowing for what changed in between
        let same = data.chunks(4).zip(img.as_raw().chunks(4)).filter(|(a, b)| a[0] == b[2] && a[1] == b[1] && a[2] == b[0]).count();
        assert!(same as f64 > 0.9 * (w * h) as f64, "{same} pixel uguali su {}", w * h);
    }
}
