//! Embedded Play Store display: owns the guest VirtualDisplay stream and
//! forwards pointer/key input back to the Android display helper.
use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use runtime_core::guest::{
    self,
    display::{self, DisplaySession, DEFAULT_HEIGHT, DEFAULT_WIDTH},
};
use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

struct Session {
    display: DisplaySession,
    runtime: PathBuf,
    writer: Arc<Mutex<UnixStream>>,
    frames: Receiver<ColorImage>,
    stop: Arc<AtomicBool>,
    reader: Option<JoinHandle<()>>,
}

#[derive(Default)]
pub struct EmbeddedPlay {
    session: Option<Session>,
    start_rx: Option<Receiver<Result<(DisplaySession, UnixStream), String>>>,
    starting_runtime: Option<PathBuf>,
    texture: Option<TextureHandle>,
    status: Option<String>,
    pointer_down: bool,
    last_pointer: (i32, i32),
}

impl EmbeddedPlay {
    fn ensure_started(&mut self, runtime: PathBuf, profile: &str) {
        if self.session.is_some() || self.start_rx.is_some() {
            return;
        }
        match guest::request(&runtime, false) {
            Ok(Some(status)) if status.ready && status.profile == profile => {}
            Ok(Some(_)) => {
                self.status = Some("Android is starting".into());
                return;
            }
            Ok(None) => {
                self.status = Some("Start Android to open Play Store".into());
                return;
            }
            Err(error) => {
                self.status = Some(format!("Android status failed: {error}"));
                return;
            }
        }
        let (tx, rx) = mpsc::channel();
        self.start_rx = Some(rx);
        self.starting_runtime = Some(runtime.clone());
        self.status = Some("Opening Play Store…".into());
        thread::spawn(move || {
            let result = display::start_display(
                &runtime,
                "com.android.vending",
                DEFAULT_WIDTH,
                DEFAULT_HEIGHT,
            )
            .map_err(|error| error.to_string())
            .and_then(|session| {
                let stream = UnixStream::connect(&session.socket)
                    .map_err(|error| format!("display socket: {error}"))?;
                Ok((session, stream))
            });
            if let Err(error) = &result {
                let _ = display::stop_display(&runtime, "0");
                eprintln!("Play Store display failed: {error}");
            }
            let _ = tx.send(result);
        });
    }

    pub fn stop(&mut self) {
        if let Some(session) = self.session.take() {
            session.stop.store(true, Ordering::SeqCst);
            let _ = display::stop_display(&session.runtime, &session.display.session);
            if let Some(reader) = session.reader {
                let _ = reader.join();
            }
        }
        self.start_rx = None;
        self.starting_runtime = None;
        self.texture = None;
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.start_rx {
            match rx.try_recv() {
                Ok(Ok((display, stream))) => {
                    self.start_rx = None;
                    let runtime = self.starting_runtime.take().unwrap_or_default();
                    let Ok(clone) = stream.try_clone() else {
                        self.status = Some("display socket clone failed".into());
                        return;
                    };
                    let writer = Arc::new(Mutex::new(clone));
                    let stop = Arc::new(AtomicBool::new(false));
                    let (tx, frames) = mpsc::sync_channel(2);
                    let reader_stop = Arc::clone(&stop);
                    let reader = thread::spawn(move || {
                        read_frames(stream, tx, reader_stop);
                    });
                    self.status = None;
                    self.session = Some(Session {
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
                    self.status = Some(error);
                }
                Err(TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(100));
                }
                Err(TryRecvError::Disconnected) => {
                    self.start_rx = None;
                    self.starting_runtime = None;
                    self.status = Some("Play Store display worker stopped".into());
                }
            }
        }

        let mut latest = None;
        if let Some(session) = &self.session {
            while let Ok(frame) = session.frames.try_recv() {
                latest = Some(frame);
            }
        }
        if let Some(frame) = latest {
            match &mut self.texture {
                Some(texture) => texture.set(frame, TextureOptions::LINEAR),
                None => {
                    self.texture = Some(ctx.load_texture("playstore", frame, TextureOptions::LINEAR))
                }
            }
        }
        if self.session.is_some() {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, runtime: PathBuf, profile: &str) {
        self.ensure_started(runtime, profile);
        self.poll(ui.ctx());

        let available = ui.available_size();
        let Some(texture) = &self.texture else {
            ui.centered_and_justified(|ui| {
                ui.label(
                    egui::RichText::new(
                        self.status.as_deref().unwrap_or("Opening Play Store…"),
                    )
                    .color(crate::theme::TEXT_MUTED),
                );
            });
            return;
        };
        let aspect = DEFAULT_WIDTH as f32 / DEFAULT_HEIGHT as f32;
        let mut size = egui::vec2(available.x, available.x / aspect);
        if size.y > available.y {
            size = egui::vec2(available.y * aspect, available.y);
        }
        size.x = size.x.max(128.0);
        size.y = size.y.max(128.0);
        let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
        ui.painter().image(
            texture.id(),
            rect,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            egui::Color32::WHITE,
        );

        let Some(session) = &self.session else {
            return;
        };
        let to_display = |pos: egui::Pos2| -> (i32, i32) {
            let x = ((pos.x - rect.left()) / rect.width() * DEFAULT_WIDTH as f32)
                .clamp(0.0, DEFAULT_WIDTH as f32 - 1.0) as i32;
            let y = ((pos.y - rect.top()) / rect.height() * DEFAULT_HEIGHT as f32)
                .clamp(0.0, DEFAULT_HEIGHT as f32 - 1.0) as i32;
            (x, y)
        };
        let down = response.is_pointer_button_down_on();
        if let Some(pos) = response.interact_pointer_pos() {
            let (x, y) = to_display(pos);
            if down && !self.pointer_down {
                send(&session.writer, 0, x, y);
                self.pointer_down = true;
            } else if down && (x, y) != self.last_pointer {
                send(&session.writer, 2, x, y);
            } else if !down && self.pointer_down {
                send(&session.writer, 1, x, y);
                self.pointer_down = false;
            }
            self.last_pointer = (x, y);
        } else if !down && self.pointer_down {
            send(&session.writer, 1, self.last_pointer.0, self.last_pointer.1);
            self.pointer_down = false;
        }
        if response.clicked() {
            ui.memory_mut(|memory| memory.request_focus(response.id));
        }
        if response.has_focus() {
            let events = ui.input(|input| input.events.clone());
            for event in events {
                if let egui::Event::Key {
                    key,
                    pressed,
                    repeat: false,
                    ..
                } = event
                {
                    if let Some(code) = android_keycode(key) {
                        send(&session.writer, 4, if pressed { 0 } else { 1 }, code);
                    }
                }
            }
        }
        if response.hovered() {
            let scroll = ui.input(|input| input.raw_scroll_delta.y);
            if scroll.abs() > 1.0 {
                let code = if scroll > 0.0 { 19 } else { 20 };
                send(&session.writer, 4, 0, code);
                send(&session.writer, 4, 1, code);
            }
        }
    }
}

impl Drop for EmbeddedPlay {
    fn drop(&mut self) {
        self.stop();
    }
}

fn send(writer: &Arc<Mutex<UnixStream>>, op: u8, x: i32, y: i32) {
    let mut packet = [0u8; 9];
    packet[0] = op;
    packet[1..5].copy_from_slice(&(x as u32).to_be_bytes());
    packet[5..9].copy_from_slice(&(y as u32).to_be_bytes());
    if let Ok(mut stream) = writer.lock() {
        let _ = stream.write_all(&packet);
    }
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

fn read_frames(mut stream: UnixStream, frames: mpsc::SyncSender<ColorImage>, stop: Arc<AtomicBool>) {
    let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
    let mut header = [0u8; 16];
    while read_full(&mut stream, &mut header, &stop) {
        let width = u32::from_be_bytes(header[4..8].try_into().unwrap());
        let height = u32::from_be_bytes(header[8..12].try_into().unwrap());
        let pitch = u32::from_be_bytes(header[12..16].try_into().unwrap());
        let Some(length) = display::frame_len(width, height, pitch) else {
            return;
        };
        let mut buffer = vec![0u8; length];
        if !read_full(&mut stream, &mut buffer, &stop) {
            return;
        }
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        for row in 0..height as usize {
            let start = row * pitch as usize;
            rgba.extend_from_slice(&buffer[start..start + width as usize * 4]);
        }
        let image = ColorImage::from_rgba_unmultiplied(
            [width as usize, height as usize],
            &rgba,
        );
        if frames.try_send(image).is_err() {
            // The launcher is behind; drop this frame instead of blocking Android.
        }
    }
}

fn android_keycode(key: egui::Key) -> Option<i32> {
    use egui::Key;
    let code = match key {
        Key::A => 29, Key::B => 30, Key::C => 31, Key::D => 32, Key::E => 33,
        Key::F => 34, Key::G => 35, Key::H => 36, Key::I => 37, Key::J => 38,
        Key::K => 39, Key::L => 40, Key::M => 41, Key::N => 42, Key::O => 43,
        Key::P => 44, Key::Q => 45, Key::R => 46, Key::S => 47, Key::T => 48,
        Key::U => 49, Key::V => 50, Key::W => 51, Key::X => 52, Key::Y => 53,
        Key::Z => 54, Key::Num0 => 7, Key::Num1 => 8, Key::Num2 => 9,
        Key::Num3 => 10, Key::Num4 => 11, Key::Num5 => 12, Key::Num6 => 13,
        Key::Num7 => 14, Key::Num8 => 15, Key::Num9 => 16,
        Key::Escape => 4, Key::Enter => 66, Key::Backspace => 67,
        Key::Tab => 61, Key::Space => 62, Key::ArrowUp => 19,
        Key::ArrowDown => 20, Key::ArrowLeft => 21, Key::ArrowRight => 22,
        Key::Period => 56, Key::Comma => 55,
        _ => return None,
    };
    Some(code)
}
