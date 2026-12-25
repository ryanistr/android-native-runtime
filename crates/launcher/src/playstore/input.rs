use eframe::egui::{Event, EventFilter, PointerButton, Pos2, Response, Vec2};
use std::io::{self, Write};

#[derive(Default)]
pub(super) struct DisplayInput {
    touch: Option<(i32, i32)>,
    keys: Vec<i32>,
    wheel: Option<Swipe>,
    pending_scroll: f32,
    last_scroll: f64,
}

struct Swipe {
    x: i32,
    y: i32,
    target: i32,
    last_move: f64,
}

fn send(out: &mut impl Write, op: u8, x: i32, y: i32) -> io::Result<()> {
    let mut packet = [op; 9];
    packet[1..5].copy_from_slice(&x.to_be_bytes());
    packet[5..].copy_from_slice(&y.to_be_bytes());
    out.write_all(&packet)
}

impl DisplayInput {
    pub(super) fn forward(
        &mut self,
        response: &Response,
        pixels: Vec2,
        out: &mut impl Write,
    ) -> io::Result<()> {
        let ctx = &response.ctx;
        let rect = response.rect;
        let map = |pos: Pos2| {
            let p = ((pos - rect.min) / rect.size() * pixels)
                .clamp(Vec2::ZERO, pixels - Vec2::splat(1.));
            (p.x as i32, p.y as i32)
        };
        let inside = |pos| {
            response.enabled()
                && response.interact_rect.contains(pos)
                && ctx.layer_id_at(pos) == Some(response.layer_id)
        };
        let (events, now, focused, scroll, hover) = ctx.input(|i| {
            (
                i.events.clone(),
                i.time,
                i.focused,
                i.raw_scroll_delta.y,
                i.pointer.hover_pos(),
            )
        });
        let mut keyboard = response.has_focus();
        for event in events {
            match event {
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: true,
                    ..
                } if inside(pos) && self.touch.is_none() => {
                    self.end_swipe(out)?;
                    self.pending_scroll = 0.;
                    response.request_focus();
                    keyboard = true;
                    let (x, y) = map(pos);
                    send(out, 0, x, y)?;
                    self.touch = Some((x, y));
                }
                Event::PointerMoved(pos) if self.touch.is_some() => {
                    let (x, y) = map(pos);
                    if self.touch != Some((x, y)) {
                        send(out, 2, x, y)?;
                        self.touch = Some((x, y));
                    }
                }
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: false,
                    ..
                } if self.touch.take().is_some() => {
                    let (x, y) = map(pos);
                    send(out, 1, x, y)?;
                }
                Event::PointerButton {
                    pos,
                    button: PointerButton::Secondary,
                    pressed: true,
                    ..
                } if inside(pos) => {
                    response.request_focus();
                    keyboard = true;
                    send(out, 4, 0, 4)?;
                    send(out, 4, 1, 4)?;
                }
                Event::Key {
                    key,
                    pressed,
                    repeat: false,
                    ..
                } if keyboard => {
                    if let Some(code) = super::android_keycode(key) {
                        if pressed && !self.keys.contains(&code) {
                            self.keys.push(code);
                            send(out, 4, 0, code)?;
                        } else if !pressed && self.keys.contains(&code) {
                            self.keys.retain(|k| *k != code);
                            send(out, 4, 1, code)?;
                        }
                    }
                }
                _ => {}
            }
        }
        if !focused || !ctx.input(|i| i.pointer.primary_down()) {
            if let Some((x, y)) = self.touch.take() {
                send(out, 1, x, y)?;
            }
        }
        if keyboard && focused {
            ctx.memory_mut(|m| {
                m.set_focus_lock_filter(
                    response.id,
                    EventFilter {
                        tab: true,
                        escape: true,
                        horizontal_arrows: true,
                        vertical_arrows: true,
                    },
                )
            });
        } else {
            for code in self.keys.drain(..) {
                send(out, 4, 1, code)?;
            }
        }
        if !focused {
            return self.end_swipe(out);
        }
        if let Some(pos) = hover.filter(|&p| inside(p) && self.touch.is_none() && scroll != 0.) {
            let (x, y) = map(pos);
            let height = pixels.y as i32;
            if now - self.last_scroll > 0.15 {
                self.pending_scroll = 0.;
            }
            self.last_scroll = now;
            self.pending_scroll += scroll * pixels.y / rect.height();
            // A short touchscreen gesture can activate the control under the wheel.
            if self.wheel.is_none() && self.pending_scroll.abs() < 16. {
                return Ok(());
            }
            let delta = self.pending_scroll.round() as i32;
            self.pending_scroll -= delta as f32;
            if delta != 0 {
                if self
                    .wheel
                    .as_ref()
                    .is_some_and(|s| (s.y <= 1 && delta < 0) || (s.y >= height - 2 && delta > 0))
                {
                    self.end_swipe(out)?;
                }
                if self.wheel.is_none() {
                    let y = y.clamp(height / 4, height * 3 / 4);
                    send(out, 0, x, y)?;
                    self.wheel = Some(Swipe {
                        x,
                        y,
                        target: y,
                        last_move: now,
                    });
                }
                if let Some(s) = &mut self.wheel {
                    s.target = s.target.saturating_add(delta).clamp(1, height - 2);
                }
            }
        }
        if let Some(s) = &mut self.wheel {
            if s.y != s.target {
                s.y += (s.target - s.y).clamp(-32, 32);
                send(out, 2, s.x, s.y)?;
                s.last_move = now;
                ctx.request_repaint();
            } else if now - s.last_move >= 0.08 {
                self.end_swipe(out)?;
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(16));
            }
        }
        Ok(())
    }

    fn end_swipe(&mut self, out: &mut impl Write) -> io::Result<()> {
        if let Some(s) = self.wheel.take() {
            send(out, 1, s.x, s.y)?;
        }
        Ok(())
    }
}
