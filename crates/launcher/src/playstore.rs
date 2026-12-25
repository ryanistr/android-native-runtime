//! Embedded Play Store display: owns the guest VirtualDisplay stream and
//! forwards pointer/key input back to the Android display helper.
use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
mod input;
#[cfg(test)]
mod tests;
use runtime_core::{
    fd_pass,
    guest::{
        self,
        display::{self, DisplaySession, FRAME_FD_FLAG},
    },
};
use std::{
    io::Read,
    os::unix::net::UnixStream,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use std::{io, os::fd::{AsRawFd, OwnedFd}};

struct Session {
    connected: std::time::Instant,
    // Retained for the EGL import; the handle ints carry stride/format.
    handle: Arc<Mutex<Option<Arc<DmabufHandle>>>>,
    display: DisplaySession,
    runtime: PathBuf,
    writer: UnixStream,
    frames: Arc<Mutex<Option<ColorImage>>>,
    stop: Arc<AtomicBool>,
    reader: Option<JoinHandle<()>>,
}

/// A hardware-buffer handle received with a frame, kept for dmabuf import.
#[derive(Debug)]
pub struct DmabufHandle {
    pub fds: Vec<OwnedFd>,
    pub ints: Vec<u32>,
    pub width: u32,
    pub height: u32,
    pub pitch: u32,
    pub fourcc: u32,
    pub modifier: u64,
}

/// Decodes the flattened `GraphicBuffer` handle sent by
/// `AHardwareBuffer_sendHandleToUnixSocket`: native-endian int32 words.
fn handle_ints(payload: &[u8]) -> Vec<u32> {
    payload
        .chunks_exact(4)
        .map(|chunk| u32::from_ne_bytes(chunk.try_into().unwrap()))
        .collect()
}

/// Extracts geometry from the flattened handle words. Layout is the Android
/// `GraphicBuffer::flatten` header: magic, width, height, stride (pixels),
/// format, layerCount, usage, id, generation, numFds, numInts, usage_hi.
fn parse_handle_header(ints: &[u32]) -> Option<DmabufHandle> {
    if ints.len() < 13 || ints[0] != 0x4742_3031 {
        return None;
    }
    let width = ints[1];
    let height = ints[2];
    let stride = ints[3];
    let pitch = stride.checked_mul(4)?;
    // The gralloc private ints start at word 13. The minigbm/gbm handle carries
    // the DRM fourcc followed by one alignment pad word and then a u64 format
    // modifier (lo, hi). AMD tiled buffers have vendor byte 0x02 in the high
    // word; linear/unknown keeps modifier 0.
    let mut fourcc = crate::dmabuf::DRM_FORMAT_ABGR8888;
    let mut modifier = 0u64;
    if let Some(relative) = ints[13..]
        .iter()
        .position(|&word| word == crate::dmabuf::DRM_FORMAT_ABGR8888)
    {
        let p = 13 + relative;
        fourcc = ints[p];
        if p + 3 < ints.len() {
            let lo = ints[p + 2] as u64;
            let hi = ints[p + 3] as u64;
            if hi >> 24 != 0 {
                modifier = (hi << 32) | lo;
            }
        }
    }
    Some(DmabufHandle {
        fds: Vec::new(),
        ints: ints.to_vec(),
        width,
        height,
        pitch,
        fourcc,
        modifier,
    })
}

enum StartError {
    NotReady(String),
    Failed(String),
}

#[derive(Default)]
pub struct EmbeddedPlay {
    session: Option<Session>,
    start_rx: Option<Receiver<Result<(DisplaySession, UnixStream), StartError>>>,
    starting_runtime: Option<PathBuf>,
    texture: Option<TextureHandle>,
    first_frame: f64,
    status: Option<String>,
    waiting: bool,
    size: (u32, u32),
    dpi: u32,
    fps: u32,
    last_frame: f64,
    stopping: Option<Receiver<()>>,
    retries: u8,
    package: String,
    extras: Vec<(String, String)>,
    input: input::DisplayInput,
    android_ready: bool,
    android_pid: Option<u32>,
    retry_after: Option<Instant>,
}

impl EmbeddedPlay {
    /// Points the embedded display at a package. A change tears the old session down.
    pub fn configure(&mut self, package: &str, extras: &[(&str, &str)]) {
        let extras: Vec<(String, String)> = extras
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect();
        if self.package == package && self.extras == extras {
            return;
        }
        if self.session.is_some() || self.start_rx.is_some() {
            self.stop();
        }
        self.package = package.to_string();
        self.extras = extras;
        self.status = None;
    }

    fn ensure_started(&mut self, runtime: PathBuf, profile: &str, size: (u32, u32), dpi: u32) {
        if let Some(stopping) = &self.stopping {
            if stopping.try_recv() == Err(TryRecvError::Empty) {
                return;
            }
            self.stopping = None;
        }
        if self.session.is_some() || self.start_rx.is_some() || self.status.is_some() {
            return;
        }
        self.size = size;
        self.dpi = dpi;
        let package = self.package.clone();
        let extras = self.extras.clone();
        let profile = profile.to_owned();
        let (tx, rx) = mpsc::channel();
        self.start_rx = Some(rx);
        self.starting_runtime = Some(runtime.clone());
        thread::spawn(move || {
            match guest::request(&runtime, false) {
                Ok(Some(status)) if status.ready && status.profile == profile => {}
                other => {
                    let (message, retry) = match other {
                        Ok(Some(status)) if status.profile != profile => {
                            ("Android is running another profile".to_string(), false)
                        }
                        Ok(Some(_)) => ("Android is still starting".into(), true),
                        Ok(None) => ("Start Android to open Play Store".into(), true),
                        Err(error) => (format!("Android status failed: {error}"), true),
                    };
                    let _ = tx.send(Err(if retry {
                        StartError::NotReady(message)
                    } else {
                        StartError::Failed(message)
                    }));
                    return;
                }
            }
            let extra_args: Vec<(&str, &str)> = extras
                .iter()
                .map(|(key, value)| (key.as_str(), value.as_str()))
                .collect();
            let open = || {
                let mut attempt = 0;
                loop {
                    match display::start_display_with(
                        &runtime, &package, size.0, size.1, dpi, &extra_args,
                    ) {
                        Ok(session) => return Ok(session),
                        Err(error)
                            if error.to_string().contains("active display") && attempt < 20 =>
                        {
                            // A previous session may still be closing in the guest.
                            if let Ok(displays) = display::list_displays(&runtime) {
                                for entry in displays
                                    .into_iter()
                                    .filter(|entry| entry.package == package)
                                {
                                    let _ = display::stop_display(&runtime, &entry.session);
                                }
                            }
                            thread::sleep(Duration::from_millis(100));
                            attempt += 1;
                        }
                        Err(error) => return Err(StartError::Failed(error.to_string())),
                    }
                }
            };
            let result = open().and_then(|session| {
                let stream = UnixStream::connect(&session.socket).map_err(|error| {
                    let _ = display::stop_display(&runtime, &session.session);
                    StartError::Failed(format!("display socket: {error}"))
                })?;
                Ok((session, stream))
            });
            if let Err(mpsc::SendError(Ok((session, _)))) = tx.send(result) {
                let _ = display::stop_display(&runtime, &session.session);
            }
        });
    }

    pub fn stop(&mut self) {
        if let Some(session) = self.session.take() {
            session.stop.store(true, Ordering::SeqCst);
            let (tx, rx) = mpsc::channel();
            self.stopping = Some(rx);
            thread::spawn(move || {
                let _ = display::stop_display(&session.runtime, &session.display.session);
                if let Some(reader) = session.reader {
                    let _ = reader.join();
                }
                let _ = tx.send(());
            });
        }
        self.start_rx = None;
        self.starting_runtime = None;
        self.texture = None;
        self.status = None;
        self.waiting = false;
        self.retry_after = None;
        self.input = Default::default();
    }

    /// Cancels the current display session and starts a fresh one on the next frame.
    pub fn refresh(&mut self) {
        self.stop();
        self.retries = 0;
        self.first_frame = 0.;
        self.last_frame = 0.;
        self.retry_after = None;
    }

    /// Drops the session when Android stops or a new guest runtime replaces it.
    pub fn note_android(&mut self, ready: bool, init_pid: u32) {
        let pid = (ready && init_pid > 0).then_some(init_pid);
        let was_ready = self.android_ready;
        let previous_pid = self.android_pid;
        let stopped = was_ready && !ready;
        let new_runtime = ready && previous_pid.is_some() && pid != previous_pid;
        if (stopped || new_runtime) && (self.session.is_some() || self.start_rx.is_some()) {
            self.refresh();
        }
        if ready && (self.android_pid != pid || !self.android_ready) {
            self.retries = 0;
            if self.session.is_none() && self.start_rx.is_none() {
                self.status = None;
                self.waiting = false;
                self.retry_after = None;
            }
        }
        if !ready {
            self.retry_after = None;
        }
        self.android_ready = ready;
        self.android_pid = pid;
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.start_rx {
            match rx.try_recv() {
                Ok(Ok((display, stream))) => {
                    self.start_rx = None;
                    let runtime = self.starting_runtime.take().unwrap_or_default();
                    let Ok(clone) = stream.try_clone() else {
                        thread::spawn(move || display::stop_display(&runtime, &display.session));
                        self.status = Some("display socket clone failed".into());
                        return;
                    };
                    let writer = clone;
                    let _ = writer.set_write_timeout(Some(Duration::from_millis(10)));
                    let stop = Arc::new(AtomicBool::new(false));
                    let frames = Arc::new(Mutex::new(None));
                    let handle = Arc::new(Mutex::new(None));
                    let slot = frames.clone();
                    let repaint = ctx.clone();
                    let reader_stop = Arc::clone(&stop);
                    let handle_slot = handle.clone();
                    let reader = thread::spawn(move || {
                        read_frames(stream, slot, handle_slot, &reader_stop, &repaint);
                        reader_stop.store(true, Ordering::Release);
                        repaint.request_repaint();
                    });
                    self.status = None;
                    self.session = Some(Session {
                        connected: std::time::Instant::now(),
                        handle,
                        display,
                        runtime,
                        writer,
                        frames,
                        stop,
                        reader: Some(reader),
                    });
                }
                Ok(Err(error)) => {
                    self.start_rx = None;
                    self.starting_runtime = None;
                    let (message, retry) = match error {
                        StartError::NotReady(message) => (message, true),
                        StartError::Failed(message) => (message, false),
                    };
                    self.status = Some(message);
                    self.waiting = retry;
                    self.retry_after = Some(
                        Instant::now()
                            + Duration::from_millis(if retry { 1000 } else { 2000 }),
                    );
                    ctx.request_repaint_after(Duration::from_millis(if retry { 500 } else { 2000 }));
                }
                Err(TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(100));
                }
                Err(TryRecvError::Disconnected) => {
                    self.start_rx = None;
                    self.starting_runtime = None;
                    self.status = Some("Play Store display worker stopped".into());
                    self.retry_after = Some(Instant::now() + Duration::from_secs(2));
                    ctx.request_repaint_after(Duration::from_secs(2));
                }
            }
        }

        let mut latest = None;
        if let Some(session) = &self.session {
            if session.stop.load(Ordering::Acquire) {
                self.retries += 1;
                self.stop();
                if self.retries > 3 {
                    self.status = Some("Play Store display disconnected".into());
                    self.retry_after = Some(Instant::now() + Duration::from_secs(2));
                    ctx.request_repaint_after(Duration::from_secs(2));
                }
                return;
            }
            latest = session
                .frames
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
        }
        if latest.is_some() {
            self.retries = 0;
            self.retry_after = None;
        }
        if let Some(frame) = latest.filter(|_| {
            let now = ctx.input(|i| i.time);
            let interval = 1. / self.fps.max(15) as f64;
            if now - self.last_frame < interval {
                return false;
            }
            self.last_frame = now;
            true
        }) {
            match &mut self.texture {
                Some(texture) => texture.set(frame, TextureOptions::LINEAR),
                None => {
                    self.first_frame = ctx.input(|i| i.time);
                    self.texture =
                        Some(ctx.load_texture("playstore", frame, TextureOptions::LINEAR))
                }
            }
        } else if self.texture.is_none()
            && self
                .session
                .as_ref()
                .is_some_and(|session| session.connected.elapsed() > Duration::from_secs(30))
        {
            self.stop();
            self.status = Some("Timed out waiting for the first Play Store frame".into());
            return;
        }
    }

    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        runtime: PathBuf,
        profile: &str,
        android_ready: bool,
        size: (u32, u32),
        dpi: u32,
        fps: u32,
    ) {
        if !android_ready {
            self.waiting = false;
            self.status = None;
            self.retry_after = None;
        }
        if android_ready
            && self
                .retry_after
                .is_some_and(|at| Instant::now() >= at)
            && self.session.is_none()
            && self.start_rx.is_none()
        {
            self.retry_after = None;
            self.status = None;
            self.waiting = false;
            self.retries = 0;
        }
        if self.session.is_some() && self.dpi != dpi {
            self.stop();
        }
        self.fps = fps.clamp(15, 240);
        let available = ui.available_size();
        // Render at the size actually shown, never above the configured resolution.
        let target = (
            ((available.x as u32).min(size.0)).clamp(128, 4096) & !1,
            ((available.y as u32).min(size.1)).clamp(128, 4096) & !1,
        );
        if android_ready {
            self.ensure_started(runtime, profile, target, dpi);
        }
        self.poll(ui.ctx());

        let Some(texture) = &self.texture else {
            if let Some(session) = &self.session {
                let handle = session
                    .handle
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                if let Some(handle) = handle {
                    register_dmabuf_paint(ui, ui.max_rect(), handle, session.frames.clone());
                }
            }
            ui.vertical_centered(|ui| {
                ui.add_space((available.y / 2. - 36.).max(0.));
                if let Some(message) = &self.status {
                    ui.label(message);
                    if crate::theme::secondary_button(ui, "Retry").clicked() {
                        self.status = None;
                        self.waiting = false;
                        self.retries = 0;
                        self.retry_after = None;
                        ui.ctx().request_repaint();
                    }
                } else {
                    ui.add(egui::Spinner::new().size(30.).color(crate::theme::ACCENT));
                    ui.label(
                        egui::RichText::new("Opening Play Store…").color(crate::theme::TEXT_MUTED),
                    );
                }
            });
            return;
        };
        let pixels = texture.size_vec2();
        let (rect, response) = ui.allocate_exact_size(available, egui::Sense::click_and_drag());
        let reveal =
            crate::theme::ease_out_cubic(((ui.input(|i| i.time) - self.first_frame) / 0.18) as f32);
        if reveal < 1. {
            ui.ctx().request_repaint();
        }
        // Cover the panel: scale until both axes are filled and crop the excess.
        let scale = (rect.width() / pixels.x).max(rect.height() / pixels.y);
        let uv = egui::vec2(
            rect.width() / (pixels.x * scale),
            rect.height() / (pixels.y * scale),
        );
        let uv_min = (egui::vec2(1., 1.) - uv) / 2.;
        ui.painter().image(
            texture.id(),
            rect,
            egui::Rect::from_min_size(uv_min.to_pos2(), uv),
            egui::Color32::WHITE.linear_multiply(reveal),
        );

        let Some(session) = &mut self.session else {
            return;
        };
        let forward = self.input.forward(&response, pixels, &mut session.writer);
        let handle = session
            .handle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let frames = session.frames.clone();
        if let Err(error) = forward {
            self.stop();
            self.status = Some(format!("Play Store input failed: {error}"));
        }
        if let Some(handle) = handle {
            register_dmabuf_paint(ui, rect, handle, frames);
        }
    }
}

impl Drop for EmbeddedPlay {
    fn drop(&mut self) {
        if let Some(session) = self.session.take() {
            session.stop.store(true, Ordering::SeqCst);
            let _ = display::stop_display(&session.runtime, &session.display.session);
        }
        self.stop();
    }
}

fn register_dmabuf_paint(
    ui: &egui::Ui,
    rect: egui::Rect,
    handle: Arc<DmabufHandle>,
    frames: Arc<Mutex<Option<ColorImage>>>,
) {
    let ctx = ui.ctx().clone();
    let callback = egui_glow::CallbackFn::new(move |_info, painter| {
        let mut imported: Option<(u32, u32, Vec<u8>)> = None;
        for fd in &handle.fds {
            let image = crate::dmabuf::DmabufImage {
                fd: fd.as_raw_fd(),
                width: handle.width,
                height: handle.height,
                pitch: handle.pitch,
                fourcc: handle.fourcc,
                modifier: handle.modifier,
            };
            if let Some(pixels) = crate::dmabuf::readback(painter.gl(), &image) {
                imported = Some(pixels);
                break;
            }
        }
        if let Some((width, height, pixels)) = imported {
            let image = ColorImage::from_rgba_unmultiplied(
                [width as usize, height as usize],
                &pixels,
            );
            *frames.lock().unwrap_or_else(|e| e.into_inner()) = Some(image);
            ctx.request_repaint();
        }
    });
    ui.painter().add(egui::PaintCallback {
        rect,
        callback: std::sync::Arc::new(callback),
    });
}

fn read_full(stream: &mut UnixStream, buf: &mut [u8], stop: &AtomicBool) -> bool {
    let mut offset = 0;
    while offset < buf.len() {
        if stop.load(Ordering::SeqCst) {
            return false;
        }
        match stream.read(&mut buf[offset..]) {
            Ok(0) => return false,
            Ok(n) => offset += n,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return false,
        }
    }
    true
}

fn read_frames(
    mut stream: UnixStream,
    frames: Arc<Mutex<Option<ColorImage>>>,
    handle: Arc<Mutex<Option<Arc<DmabufHandle>>>>,
    stop: &AtomicBool,
    ctx: &egui::Context,
) {
    let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
    let mut header = [0u8; 16];
    let mut buffer = Vec::new();
    let mut last_handle_log: Option<(u32, u32, u32, u64)> = None;
    while let Some(mut fds) = read_exact_fds(&mut stream, &mut header, stop) {
        let width = u32::from_be_bytes(header[4..8].try_into().unwrap());
        let height = u32::from_be_bytes(header[8..12].try_into().unwrap());
        let pitch = u32::from_be_bytes(header[12..16].try_into().unwrap());
        let fd_only = u32::from_be_bytes(header[0..4].try_into().unwrap()) & FRAME_FD_FLAG != 0
            && pitch == 0;
        if fd_only {
            // One flattened GraphicBuffer record arrives as a single sendmsg
            // with its fds in SCM_RIGHTS; the length is not prefixed.
            let mut payload = [0u8; 4096];
            let received = loop {
                if stop.load(Ordering::SeqCst) {
                    return;
                }
                match fd_pass::recv_with_fd(&stream, &mut payload) {
                    Ok((0, _)) => return,
                    Ok((len, received)) => break (len, received),
                    Err(error)
                        if matches!(
                            error.kind(),
                            io::ErrorKind::WouldBlock
                                | io::ErrorKind::TimedOut
                                | io::ErrorKind::Interrupted
                        ) => {}
                    Err(_) => return,
                }
            };
            let (len, mut handle_fds) = received;
            let ints = handle_ints(&payload[..len]);
            let Some(mut parsed) = parse_handle_header(&ints) else {
                continue;
            };
            fds.clear();
            fds.append(&mut handle_fds);
            parsed.fds = std::mem::take(&mut fds);
            let log_key = (parsed.width, parsed.height, parsed.pitch, parsed.modifier);
            if last_handle_log != Some(log_key) {
                eprintln!(
                    "dmabuf handle fds={} {}x{} pitch={} fourcc={:#x} mod={:#x} words={}",
                    parsed.fds.len(),
                    parsed.width,
                    parsed.height,
                    parsed.pitch,
                    parsed.fourcc,
                    parsed.modifier,
                    ints.len()
                );
                last_handle_log = Some(log_key);
            }
            *handle.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(parsed));
            ctx.request_repaint();
            // Hardware buffer: the handle is imported by the paint callback.
            continue;
        }
        let Some(length) = display::frame_len(width, height, pitch) else {
            return;
        };
        buffer.resize(length, 0);
        if !read_full(&mut stream, &mut buffer, stop) {
            return;
        }
        let mut pixels = Vec::with_capacity((width * height) as usize);
        for row in buffer.chunks(pitch as usize) {
            pixels.extend(
                row[..width as usize * 4]
                    .chunks_exact(4)
                    .map(|p| egui::Color32::from_rgba_unmultiplied(p[0], p[1], p[2], p[3])),
            );
        }
        let image = ColorImage {
            size: [width as usize, height as usize],
            pixels,
        };
        let stale = frames
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .replace(image);
        if stale.is_none() {
            ctx.request_repaint();
        }
    }
}

/// Reads exactly `data.len()` bytes, keeping any descriptors attached to them.
fn read_exact_fds(
    stream: &mut UnixStream,
    data: &mut [u8],
    stop: &AtomicBool,
) -> Option<Vec<OwnedFd>> {
    let mut offset = 0;
    let mut fds = Vec::new();
    while offset < data.len() {
        if stop.load(Ordering::SeqCst) {
            return None;
        }
        match fd_pass::recv_with_fd(stream, &mut data[offset..]) {
            Ok((0, _)) => return None,
            Ok((len, mut received)) => {
                offset += len;
                fds.append(&mut received);
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) => {}
            Err(_) => return None,
        }
    }
    Some(fds)
}

fn android_keycode(key: egui::Key) -> Option<i32> {
    use egui::Key;
    let code = match key {
        Key::A => 29,
        Key::B => 30,
        Key::C => 31,
        Key::D => 32,
        Key::E => 33,
        Key::F => 34,
        Key::G => 35,
        Key::H => 36,
        Key::I => 37,
        Key::J => 38,
        Key::K => 39,
        Key::L => 40,
        Key::M => 41,
        Key::N => 42,
        Key::O => 43,
        Key::P => 44,
        Key::Q => 45,
        Key::R => 46,
        Key::S => 47,
        Key::T => 48,
        Key::U => 49,
        Key::V => 50,
        Key::W => 51,
        Key::X => 52,
        Key::Y => 53,
        Key::Z => 54,
        Key::Num0 => 7,
        Key::Num1 => 8,
        Key::Num2 => 9,
        Key::Num3 => 10,
        Key::Num4 => 11,
        Key::Num5 => 12,
        Key::Num6 => 13,
        Key::Num7 => 14,
        Key::Num8 => 15,
        Key::Num9 => 16,
        Key::Escape => 4,
        Key::Enter => 66,
        Key::Backspace => 67,
        Key::Tab => 61,
        Key::Space => 62,
        Key::ArrowUp => 19,
        Key::ArrowDown => 20,
        Key::ArrowLeft => 21,
        Key::ArrowRight => 22,
        Key::Period => 56,
        Key::Comma => 55,
        _ => return None,
    };
    Some(code)
}
