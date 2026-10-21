//! Native PipeWire consumer for Mutter screen cast streams.
//!
//! Why not GStreamer's pipewiresrc: Mutter 46 drops any frame that comes less
//! than 1/max-framerate after the previous one, with max-framerate capped at
//! the monitor refresh rate and the interval truncated to whole microseconds.
//! Real vblank intervals jitter around that value (measured: 16660-16670 us
//! against a 16666 us limit at 60.001 Hz), so about every other frame was
//! dropped and streams settled at ~30-35 fps. Mutter skips the limiter when
//! the negotiated max-framerate numerator is 0, and SPA's range check accepts
//! 0/0 (its cross products are all zero); GStreamer caps cannot express 0/0.
//! With it the stream follows the compositor (~59 fps measured on a 60 Hz panel).
//!
//! The consumer asks for linear DMA-BUFs first (Mutter only blits on the GPU,
//! we read them through mmap), falls back to shared memory (Mutter reads the
//! frame back on its own thread), and hands packed frames to the encoder.

use std::collections::HashMap;
use std::os::fd::RawFd;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use pipewire as pw;
use pw::spa;
use pw::spa::param::format::{FormatProperties, MediaSubtype, MediaType};
use pw::spa::param::video::{VideoFormat, VideoInfoRaw};
use pw::spa::pod::{Pod, PropertyFlags, Value};
use pw::spa::utils::{Fraction, Rectangle, SpaTypes};

/// Pixel layout of the frames handed to the encoder (4 bytes per pixel, packed rows).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PixelFormat {
    Bgrx,
    Rgbx,
}

impl PixelFormat {
    /// Name of the format in GStreamer caps.
    pub fn gst_name(self) -> &'static str {
        match self {
            PixelFormat::Bgrx => "BGRx",
            PixelFormat::Rgbx => "RGBx",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FrameSpec {
    pub width: u32,
    pub height: u32,
    pub format: PixelFormat,
}

pub struct Frame {
    pub spec: FrameSpec,
    pub data: Vec<u8>,
}

#[derive(Default)]
struct SlotState {
    latest: Option<Frame>,
    /// Buffers of frames already consumed, reused to avoid an 8+ MB allocation per frame.
    spare: Vec<Vec<u8>>,
    closed: bool,
    /// Set once a format has been negotiated.
    negotiated: bool,
    dmabuf: bool,
}

/// Latest-frame mailbox between the PipeWire thread and the encoder feeder:
/// a frame that is not taken before the next one arrives is dropped.
#[derive(Default)]
pub struct FrameSlot {
    state: Mutex<SlotState>,
    cond: Condvar,
}

impl FrameSlot {
    fn spare_buffer(&self) -> Vec<u8> {
        self.state.lock().unwrap().spare.pop().unwrap_or_default()
    }

    fn publish(&self, frame: Frame) {
        let mut st = self.state.lock().unwrap();
        if let Some(old) = st.latest.replace(frame) {
            st.spare.push(old.data);
        }
        self.cond.notify_all();
    }

    fn close(&self) {
        self.state.lock().unwrap().closed = true;
        self.cond.notify_all();
    }

    /// Waits for a new frame. `None` once the capture has stopped.
    pub fn take(&self, timeout: Duration) -> Option<Option<Frame>> {
        let st = self.state.lock().unwrap();
        let (mut st, _) = self
            .cond
            .wait_timeout_while(st, timeout, |s| s.latest.is_none() && !s.closed)
            .unwrap();
        if st.closed {
            return None;
        }
        Some(st.latest.take())
    }

    /// Returns a consumed frame's buffer for reuse.
    pub fn recycle(&self, data: Vec<u8>) {
        let mut st = self.state.lock().unwrap();
        if st.spare.len() < 3 {
            st.spare.push(data);
        }
    }

    /// Waits until a format has been negotiated with the producer.
    pub fn wait_negotiated(&self, timeout: Duration) -> bool {
        let st = self.state.lock().unwrap();
        let (st, _) = self
            .cond
            .wait_timeout_while(st, timeout, |s| !s.negotiated && !s.closed)
            .unwrap();
        st.negotiated
    }

    #[cfg(test)]
    pub fn is_dmabuf(&self) -> bool {
        self.state.lock().unwrap().dmabuf
    }
}

/// A running capture thread connected to one PipeWire node.
pub struct PipeWireCapture {
    pub slot: Arc<FrameSlot>,
    quit: pw::channel::Sender<()>,
    thread: Option<JoinHandle<()>>,
}

impl PipeWireCapture {
    /// Connects to `node_id`. With `unlimited`, asks Mutter to skip its frame
    /// limiter (max-framerate 0/0); otherwise accepts its default rate.
    pub fn start(node_id: u32, unlimited: bool) -> Result<Self, String> {
        let slot = Arc::new(FrameSlot::default());
        let (quit_tx, quit_rx) = pw::channel::channel::<()>();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let thread_slot = slot.clone();
        let thread = std::thread::Builder::new()
            .name("novadesk-pipewire".into())
            .spawn(move || {
                if let Err(e) = run_capture(node_id, unlimited, thread_slot.clone(), quit_rx, &ready_tx) {
                    let _ = ready_tx.send(Err(e));
                }
                thread_slot.close();
            })
            .map_err(|e| e.to_string())?;

        match ready_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(())) => Ok(Self { slot, quit: quit_tx, thread: Some(thread) }),
            Ok(Err(e)) => Err(e),
            Err(_) => {
                let _ = quit_tx.send(());
                Err("timeout connessione a PipeWire".into())
            }
        }
    }
}

impl Drop for PipeWireCapture {
    fn drop(&mut self) {
        let _ = self.quit.send(());
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        self.slot.close();
    }
}

struct Mapping {
    ptr: *mut libc::c_void,
    len: usize,
}

struct StreamState {
    slot: Arc<FrameSlot>,
    spec: Option<FrameSpec>,
    /// DMA-BUF mappings by fd, kept for the lifetime of the buffer.
    maps: HashMap<RawFd, Mapping>,
}

impl StreamState {
    fn unmap_all(&mut self) {
        for (_, m) in self.maps.drain() {
            unsafe {
                libc::munmap(m.ptr, m.len);
            }
        }
    }

    fn map(&mut self, fd: RawFd, len: usize) -> Option<*const u8> {
        if let Some(m) = self.maps.get(&fd) {
            if m.len >= len {
                return Some(m.ptr as *const u8);
            }
            let m = self.maps.remove(&fd).unwrap();
            unsafe {
                libc::munmap(m.ptr, m.len);
            }
        }
        let ptr = unsafe { libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_SHARED, fd, 0) };
        if ptr == libc::MAP_FAILED {
            return None;
        }
        self.maps.insert(fd, Mapping { ptr, len });
        Some(ptr as *const u8)
    }
}

impl Drop for StreamState {
    fn drop(&mut self) {
        self.unmap_all();
    }
}

// linux/dma-buf.h
const DMA_BUF_SYNC_READ: u64 = 1;
const DMA_BUF_SYNC_START: u64 = 0;
const DMA_BUF_SYNC_END: u64 = 4;
const DMA_BUF_IOCTL_SYNC: libc::c_ulong = 0x4008_6200;
/// DRM_FORMAT_MOD_LINEAR
const MODIFIER_LINEAR: i64 = 0;

fn dmabuf_sync(fd: RawFd, flags: u64) {
    let arg: u64 = flags | DMA_BUF_SYNC_READ;
    unsafe {
        libc::ioctl(fd, DMA_BUF_IOCTL_SYNC, &arg);
    }
}

fn format_param(dmabuf: bool, unlimited: bool) -> Vec<u8> {
    let mut obj = spa::pod::object!(
        SpaTypes::ObjectParamFormat,
        spa::param::ParamType::EnumFormat,
        spa::pod::property!(FormatProperties::MediaType, Id, MediaType::Video),
        spa::pod::property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
        spa::pod::property!(
            FormatProperties::VideoFormat,
            Choice,
            Enum,
            Id,
            VideoFormat::BGRx,
            VideoFormat::BGRx,
            VideoFormat::BGRA,
            VideoFormat::RGBx,
            VideoFormat::RGBA
        ),
        spa::pod::property!(
            FormatProperties::VideoSize,
            Choice,
            Range,
            Rectangle,
            Rectangle { width: 1920, height: 1080 },
            Rectangle { width: 1, height: 1 },
            Rectangle { width: 16384, height: 16384 }
        ),
        spa::pod::property!(
            FormatProperties::VideoFramerate,
            Fraction,
            Fraction { num: 0, denom: 1 }
        ),
    );
    if unlimited {
        // 0/0 disables Mutter's frame limiter (see the module docs)
        obj.properties.push(spa::pod::Property::new(
            FormatProperties::VideoMaxFramerate.as_raw(),
            Value::Fraction(Fraction { num: 0, denom: 0 }),
        ));
    }
    if dmabuf {
        obj.properties.push(spa::pod::Property {
            key: FormatProperties::VideoModifier.as_raw(),
            flags: PropertyFlags::MANDATORY,
            value: Value::Long(MODIFIER_LINEAR),
        });
    }
    spa::pod::serialize::PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &Value::Object(obj))
        .expect("serializzazione formato PipeWire")
        .0
        .into_inner()
}

/// Buffers param accepting the data types we can read.
fn buffers_param(dmabuf: bool) -> Vec<u8> {
    let types: i32 = if dmabuf {
        1 << spa::buffer::DataType::DmaBuf.as_raw()
    } else {
        (1 << spa::buffer::DataType::MemFd.as_raw()) | (1 << spa::buffer::DataType::MemPtr.as_raw())
    };
    let obj = spa::pod::Object {
        type_: SpaTypes::ObjectParamBuffers.as_raw(),
        id: spa::param::ParamType::Buffers.as_raw(),
        properties: vec![spa::pod::Property::new(
            spa::sys::SPA_PARAM_BUFFERS_dataType,
            Value::Int(types),
        )],
    };
    spa::pod::serialize::PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &Value::Object(obj))
        .expect("serializzazione buffers PipeWire")
        .0
        .into_inner()
}

fn run_capture(
    node_id: u32,
    unlimited: bool,
    slot: Arc<FrameSlot>,
    quit_rx: pw::channel::Receiver<()>,
    ready_tx: &std::sync::mpsc::Sender<Result<(), String>>,
) -> Result<(), String> {
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None).map_err(|e| e.to_string())?;
    let context = pw::context::ContextRc::new(&mainloop, None).map_err(|e| e.to_string())?;
    let core = context.connect_rc(None).map_err(|e| e.to_string())?;

    let stream = pw::stream::StreamBox::new(
        &core,
        "novadesk-capture",
        pw::properties::properties! {
            *pw::keys::MEDIA_TYPE => "Video",
            *pw::keys::MEDIA_CATEGORY => "Capture",
            *pw::keys::MEDIA_ROLE => "Screen",
        },
    )
    .map_err(|e| e.to_string())?;

    let state = StreamState { slot, spec: None, maps: HashMap::new() };

    let _listener = stream
        .add_local_listener_with_user_data(state)
        .param_changed(|stream, st, id, param| {
            let Some(param) = param else { return };
            if id != spa::param::ParamType::Format.as_raw() {
                return;
            }
            let mut info = VideoInfoRaw::default();
            if info.parse(param).is_err() {
                return;
            }
            let format = match info.format() {
                VideoFormat::BGRx | VideoFormat::BGRA => PixelFormat::Bgrx,
                VideoFormat::RGBx | VideoFormat::RGBA => PixelFormat::Rgbx,
                _ => return,
            };
            let size = info.size();
            st.unmap_all();
            st.spec = Some(FrameSpec { width: size.width, height: size.height, format });
            let dmabuf = param_has_modifier(param);
            {
                let mut slot_state = st.slot.state.lock().unwrap();
                slot_state.dmabuf = dmabuf;
                slot_state.negotiated = true;
            }
            st.slot.cond.notify_all();
            println!(
                "🎞️ [NovaDesk PipeWire] Formato {:?} {}x{}, buffer {}",
                info.format(),
                size.width,
                size.height,
                if dmabuf { "DMA-BUF" } else { "memoria condivisa" }
            );
            let bytes = buffers_param(dmabuf);
            if let Some(pod) = Pod::from_bytes(&bytes) {
                let _ = stream.update_params(&mut [pod]);
            }
        })
        .remove_buffer(|_, st, _| st.unmap_all())
        .process(|stream, st| {
            let Some(spec) = st.spec else { return };
            // Process events can coalesce while we are busy: drain the queue and
            // keep only the newest buffer (older ones are requeued on drop)
            let mut newest = None;
            while let Some(b) = stream.dequeue_buffer() {
                newest = Some(b);
            }
            let Some(mut buffer) = newest else { return };
            let datas = buffer.datas_mut();
            let Some(d) = datas.first_mut() else { return };

            let chunk = d.chunk();
            let (offset, stride, size, chunk_flags) =
                (chunk.offset() as usize, chunk.stride(), chunk.size() as usize, chunk.flags());
            // Corrupted chunks carry no picture (e.g. cursor-only updates without damage)
            if chunk_flags.contains(spa::buffer::ChunkFlags::CORRUPTED) {
                return;
            }
            let row = spec.width as usize * 4;
            let stride = if stride > 0 { stride as usize } else { row };
            let needed = offset + stride * (spec.height as usize - 1) + row;

            let is_dmabuf = d.type_() == spa::buffer::DataType::DmaBuf;
            let fd = d.fd();
            let maxsize = d.as_raw().maxsize as usize;
            let src: *const u8 = if is_dmabuf {
                let len = maxsize.max(needed);
                match d.data() {
                    Some(mapped) if mapped.len() >= needed => mapped.as_ptr(),
                    _ => match st.map(fd, len) {
                        Some(p) => p,
                        None => return,
                    },
                }
            } else {
                match d.data() {
                    Some(mapped) if mapped.len() >= needed && size > 0 => mapped.as_ptr(),
                    _ => return,
                }
            };

            let mut out = st.slot.spare_buffer();
            out.resize(row * spec.height as usize, 0);
            if is_dmabuf {
                dmabuf_sync(fd, DMA_BUF_SYNC_START);
            }
            unsafe {
                let base = src.add(offset);
                if stride == row {
                    std::ptr::copy_nonoverlapping(base, out.as_mut_ptr(), out.len());
                } else {
                    for y in 0..spec.height as usize {
                        std::ptr::copy_nonoverlapping(base.add(y * stride), out.as_mut_ptr().add(y * row), row);
                    }
                }
            }
            if is_dmabuf {
                dmabuf_sync(fd, DMA_BUF_SYNC_END);
            }
            st.slot.publish(Frame { spec, data: out });
        })
        .register()
        .map_err(|e| e.to_string())?;

    // DMA-BUF format first: PipeWire picks the first one Mutter can satisfy.
    // NOVADESK_PW_SHM=1 forces shared memory (troubleshooting).
    let dmabuf_fmt = format_param(true, unlimited);
    let shm_fmt = format_param(false, unlimited);
    let mut params = vec![
        Pod::from_bytes(&dmabuf_fmt).ok_or("formato DMA-BUF non valido")?,
        Pod::from_bytes(&shm_fmt).ok_or("formato SHM non valido")?,
    ];
    if std::env::var_os("NOVADESK_PW_SHM").is_some() {
        params.remove(0);
    }
    stream
        .connect(
            spa::utils::Direction::Input,
            Some(node_id),
            pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS,
            &mut params,
        )
        .map_err(|e| e.to_string())?;

    let weak_loop = mainloop.downgrade();
    let _quit = quit_rx.attach(mainloop.loop_(), move |_| {
        if let Some(l) = weak_loop.upgrade() {
            l.quit();
        }
    });

    let _ = ready_tx.send(Ok(()));
    mainloop.run();
    let _ = stream.disconnect();
    Ok(())
}

/// Whether the negotiated format carries a modifier (i.e. DMA-BUF was chosen).
fn param_has_modifier(param: &Pod) -> bool {
    let Ok((_, Value::Object(obj))) = spa::pod::deserialize::PodDeserializer::deserialize_any_from(param.as_bytes()) else {
        return false;
    };
    obj.properties.iter().any(|p| p.key == FormatProperties::VideoModifier.as_raw())
}
