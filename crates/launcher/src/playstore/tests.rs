use super::*;
use std::io::Write;

#[test]
fn stalled_renderer_receives_last_padded_frame() {
    let (mut peer, socket) = UnixStream::pair().unwrap();
    let slot = Arc::new(Mutex::new(None));
    let output = slot.clone();
    let reader = thread::spawn(move || {
        read_frames(
            socket,
            output,
            Arc::new(Mutex::new(None)),
            &AtomicBool::new(false),
            &egui::Context::default(),
        );
    });
    for value in 1..=4 {
        for n in [2u32, 128, 128, 520] {
            peer.write_all(&n.to_be_bytes()).unwrap();
        }
        let mut bytes = vec![0; 127 * 520 + 512];
        for row in bytes.chunks_mut(520) {
            row[..512]
                .chunks_exact_mut(4)
                .for_each(|p| p.copy_from_slice(&[value, 0, 0, 255]));
        }
        peer.write_all(&bytes).unwrap();
    }
    drop(peer);
    reader.join().unwrap();
    let frame = slot.lock().unwrap().take().unwrap();
    assert_eq!(frame.pixels.len(), 128 * 128);
    assert!(frame.pixels.iter().all(|pixel| pixel.r() == 4));
}
use egui::{pos2, Event, Key, Modifiers, PointerButton, RawInput};

fn button(x: f32, y: f32, pressed: bool) -> Event {
    Event::PointerButton {
        pos: pos2(x, y),
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

#[test]
fn scaled_fast_click_drag_and_back_reach_display_in_order() {
    let ctx = egui::Context::default();
    let dir = tempfile::tempdir().unwrap();
    let (mut peer, socket) = UnixStream::pair().unwrap();
    peer.set_read_timeout(Some(Duration::from_millis(250)))
        .unwrap();
    let (tx, rx) = mpsc::channel();
    tx.send(Ok((
        DisplaySession {
            session: "1".into(),
            package: "com.android.vending".into(),
            display: 2,
            socket: String::new(),
            activity: String::new(),
        },
        socket,
    )))
    .unwrap();
    let mut play = EmbeddedPlay::default();
    play.start_rx = Some(rx);
    play.starting_runtime = Some(dir.path().to_owned());
    play.size = (800, 600);
    play.dpi = 160;
    play.texture = Some(ctx.load_texture(
        "test",
        ColorImage::new([800, 600], egui::Color32::BLACK),
        TextureOptions::LINEAR,
    ));
    let mut frame = |events| {
        let _ = ctx.run(
            RawInput {
                events,
                screen_rect: Some(egui::Rect::from_min_size(
                    pos2(0., 0.),
                    egui::vec2(416., 316.),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    play.ui(
                        ui,
                        dir.path().to_owned(),
                        "default",
                        true,
                        (800, 600),
                        160,
                        60,
                    )
                });
            },
        );
    };
    frame(vec![]);
    frame(vec![
        Event::PointerMoved(pos2(208., 158.)),
        button(208., 158., true),
        button(208., 158., false),
    ]);
    frame(vec![]);
    frame(vec![Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0., 1.),
        modifiers: Modifiers::NONE,
    }]);
    for key in [
        Key::Escape,
        Key::A,
        Key::Num1,
        Key::Backspace,
        Key::Tab,
        Key::ArrowDown,
        Key::Enter,
    ] {
        frame(
            [true, false]
                .map(|pressed| Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                })
                .to_vec(),
        );
    }
    frame(vec![
        button(208., 158., true),
        Event::PointerMoved(pos2(308., 108.)),
        button(510., 108., false),
    ]);
    for (op, x, y) in [
        (0, 400, 300),
        (1, 400, 300),
        (4, 0, 4),
        (4, 1, 4),
        (4, 0, 29),
        (4, 1, 29),
        (4, 0, 8),
        (4, 1, 8),
        (4, 0, 67),
        (4, 1, 67),
        (4, 0, 61),
        (4, 1, 61),
        (4, 0, 20),
        (4, 1, 20),
        (4, 0, 66),
        (4, 1, 66),
        (0, 400, 300),
        (2, 600, 200),
        (1, 799, 200),
    ] {
        let mut packet = [0; 9];
        peer.read_exact(&mut packet).expect("missing input packet");
        assert_eq!(
            (
                packet[0],
                i32::from_be_bytes(packet[1..5].try_into().unwrap()),
                i32::from_be_bytes(packet[5..].try_into().unwrap())
            ),
            (op, x, y)
        );
    }
}

#[test]
fn unready_android_does_not_spawn_or_leak_display_workers() {
    let ctx = egui::Context::default();
    let dir = tempfile::tempdir().unwrap();
    let mut play = EmbeddedPlay::default();
    play.android_ready = true;
    play.android_pid = Some(7);
    let (_, first) = mpsc::channel();
    play.start_rx = Some(first);
    play.note_android(false, 0);
    assert!(play.start_rx.is_none(), "first unready transition clears the pending start");
    let (_, second) = mpsc::channel();
    play.start_rx = Some(second);
    play.note_android(false, 0);
    assert!(play.start_rx.is_some(), "repeated unready frames leave the worker alone");

    let mut idle = EmbeddedPlay::default();
    let _ = ctx.run(
        RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                pos2(0., 0.),
                egui::vec2(416., 316.),
            )),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                idle.ui(
                    ui,
                    dir.path().to_owned(),
                    "default",
                    false,
                    (800, 600),
                    160,
                    60,
                )
            });
        },
    );
    assert!(idle.start_rx.is_none());
    assert!(idle.session.is_none());
}

#[test]
fn dpi_change_tears_down_the_display() {
    let ctx = egui::Context::default();
    let dir = tempfile::tempdir().unwrap();
    let (_peer, socket) = UnixStream::pair().unwrap();
    let (tx, rx) = mpsc::channel();
    tx.send(Ok((
        DisplaySession {
            session: "1".into(),
            package: "com.android.vending".into(),
            display: 2,
            socket: String::new(),
            activity: String::new(),
        },
        socket,
    )))
    .unwrap();
    let mut play = EmbeddedPlay::default();
    play.start_rx = Some(rx);
    play.starting_runtime = Some(dir.path().to_owned());
    play.dpi = 160;
    play.texture = Some(ctx.load_texture(
        "test",
        ColorImage::new([416, 316], egui::Color32::BLACK),
        TextureOptions::LINEAR,
    ));
    let frame = |play: &mut EmbeddedPlay, dpi| {
        let _ = ctx.run(
            RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    pos2(0., 0.),
                    egui::vec2(416., 316.),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    play.ui(ui, dir.path().to_owned(), "default", true, (800, 600), dpi, 60)
                });
            },
        );
    };
    frame(&mut play, 160);
    assert!(play.session.is_some());
    frame(&mut play, 320);
    assert!(play.session.is_none());
}

#[test]
fn header_read_captures_attached_fd() {
    use std::os::fd::AsRawFd;
    let (sender, mut receiver) = UnixStream::pair().unwrap();
    let file = tempfile::tempfile().unwrap();
    let header = [7u8; 16];
    runtime_core::fd_pass::send_with_fd(&sender, &header, Some(file.as_raw_fd())).unwrap();
    let mut received = [0u8; 16];
    let stop = AtomicBool::new(false);
    let fds = read_exact_fds(&mut receiver, &mut received, &stop).unwrap();
    assert_eq!(received, header);
    assert_eq!(fds.len(), 1);
}

#[test]
fn parses_native_handle_ints() {
    let payload = [1u32, 2, 640, 480].into_iter().flat_map(u32::to_ne_bytes).collect::<Vec<_>>();
    assert_eq!(handle_ints(&payload), vec![1, 2, 640, 480]);
    let mut partial = 1u32.to_ne_bytes().to_vec();
    partial.extend([0, 0]);
    assert_eq!(handle_ints(&partial), vec![1]);
}

#[test]
fn parses_flattened_graphic_buffer_handle() {
    // One AHardwareBuffer_sendHandleToUnixSocket record from the guest:
    // 13-word GraphicBuffer header followed by 33 gralloc private ints.
    let words: Vec<u32> = vec![
        0x4742_3031, 1064, 656, 1152, 1, 1, 2816, 9085, 0, 0, 2, 33, 0,
        0xffff_ffff, 0xffff_ffff, 0xffff_ffff, 4608, 0, 0, 0, 0, 0, 0, 0,
        3_022_848, 0, 0, 0, 41, 1064, 656, 0x3432_4241, 0, 4_200_961,
        33_554_432, 37, 0, 0xabcd_dcba, 1152, 1, 2816, 1, 1088, 0, 3_023_936, 0,
    ];
    assert_eq!(words.len(), 46);
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_ne_bytes()).collect();
    let ints = handle_ints(&bytes);
    let handle = parse_handle_header(&ints).expect("valid GB01 handle");
    assert_eq!(handle.width, 1064);
    assert_eq!(handle.height, 656);
    assert_eq!(handle.pitch, 4608); // stride 1152 px * 4 bytes
    assert_eq!(handle.fourcc, 0x3432_4241); // DRM_FORMAT_ABGR8888
    assert_eq!(handle.modifier, 0x0200_0000_0040_1a01); // AMD tiled modifier
}

#[test]
fn rejects_non_graphic_buffer_handle() {
    let ints = vec![0xdead_beef, 1064, 656];
    assert!(parse_handle_header(&ints).is_none());
}
