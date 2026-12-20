use runtime_core::exit_codes::ExitCode;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum InputBridgeError {
    #[error("invalid window configuration: {0}")]
    InvalidWindowConfig(String),
    #[error("invalid touch coordinate ({x}, {y}): must be within [0.0, 1.0]")]
    InvalidTouchCoordinate { x: f32, y: f32 },
    #[error("invalid FPS limit {0}: must be within 1..=1000")]
    InvalidFpsLimit(u32),
}

impl InputBridgeError {
    pub const fn exit_code(&self) -> ExitCode {
        ExitCode::ValidationError
    }
}

/// Standalone per-app desktop window presentation mode (`F-11`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WindowMode {
    Windowed,
    BorderlessFullscreen,
    ExclusiveFullscreen,
}

/// Standalone per-app window configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppWindowConfig {
    pub package_name: String,
    pub title: String,
    pub width: u32,
    pub height: u32,
    pub mode: WindowMode,
    pub capture_cursor: bool,
    pub allow_resize: bool,
}

impl AppWindowConfig {
    pub fn new(package_name: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            package_name: package_name.into(),
            title: title.into(),
            width: 1280,
            height: 720,
            mode: WindowMode::Windowed,
            capture_cursor: false,
            allow_resize: true,
        }
    }

    pub fn validate(&self) -> Result<(), InputBridgeError> {
        if self.package_name.trim().is_empty() {
            return Err(InputBridgeError::InvalidWindowConfig(
                "package_name cannot be empty".into(),
            ));
        }
        if self.width < 320 || self.height < 240 {
            return Err(InputBridgeError::InvalidWindowConfig(format!(
                "window dimensions {}x{} below minimum 320x240",
                self.width, self.height
            )));
        }
        Ok(())
    }
}

/// Normalized touch target on the Android surface (`x, y in [0.0, 1.0]`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TouchTarget {
    pub x: f32,
    pub y: f32,
}

impl TouchTarget {
    pub fn new(x: f32, y: f32) -> Result<Self, InputBridgeError> {
        if !x.is_finite() || !y.is_finite() || !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) {
            return Err(InputBridgeError::InvalidTouchCoordinate { x, y });
        }
        Ok(Self { x, y })
    }

    pub fn to_pixel_coords(self, surface_width: u32, surface_height: u32) -> (u32, u32) {
        let px = (self.x * (surface_width as f32)).round() as u32;
        let py = (self.y * (surface_height as f32)).round() as u32;
        (px.min(surface_width), py.min(surface_height))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum KeyCode {
    W,
    A,
    S,
    D,
    Space,
    Escape,
    Enter,
    ShiftLeft,
    CtrlLeft,
    Digit1,
    Digit2,
    Digit3,
    Digit4,
    KeyE,
    KeyQ,
    KeyR,
    KeyF,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GamepadButton {
    South,
    East,
    West,
    North,
    LeftBumper,
    RightBumper,
    LeftTrigger,
    RightTrigger,
    Start,
    Select,
    DpadUp,
    DpadDown,
    DpadLeft,
    DpadRight,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GamepadStick {
    Left,
    Right,
}

/// Maps an analog stick deflection to a directional touch-drag/swipe region.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GamepadStickToSwipe {
    pub stick: GamepadStick,
    pub center: TouchTarget,
    pub radius: f32,
    pub deadzone: f32,
}

impl GamepadStickToSwipe {
    pub fn new(
        stick: GamepadStick,
        center: TouchTarget,
        radius: f32,
        deadzone: f32,
    ) -> Result<Self, InputBridgeError> {
        if !radius.is_finite() || radius <= 0.0 || radius > 0.5 {
            return Err(InputBridgeError::InvalidWindowConfig(
                "stick swipe radius must be in (0.0, 0.5]".into(),
            ));
        }
        if !deadzone.is_finite() || !(0.0..1.0).contains(&deadzone) {
            return Err(InputBridgeError::InvalidWindowConfig(
                "stick deadzone must be in [0.0, 1.0)".into(),
            ));
        }
        Ok(Self {
            stick,
            center,
            radius,
            deadzone,
        })
    }

    /// Translate normalized stick axes `[-1.0, 1.0]` into a touch point, or `None` inside deadzone.
    pub fn translate_axes(&self, axis_x: f32, axis_y: f32) -> Option<TouchTarget> {
        if !axis_x.is_finite() || !axis_y.is_finite() {
            return None;
        }
        let mag = (axis_x * axis_x + axis_y * axis_y).sqrt();
        if !mag.is_finite() || mag == 0.0 || mag < self.deadzone {
            return None;
        }
        let clamped_mag = mag.min(1.0);
        let nx = (axis_x / mag) * clamped_mag;
        let ny = (axis_y / mag) * clamped_mag;
        let tx = (self.center.x + nx * self.radius).clamp(0.0, 1.0);
        let ty = (self.center.y + ny * self.radius).clamp(0.0, 1.0);
        TouchTarget::new(tx, ty).ok()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum InputBinding {
    KeyToTouch {
        key: KeyCode,
        target: TouchTarget,
    },
    MouseToTouch {
        button: MouseButton,
        target: TouchTarget,
    },
    GamepadButtonToTouch {
        button: GamepadButton,
        target: TouchTarget,
    },
    StickToSwipe(GamepadStickToSwipe),
}

/// Translated Android input event emitted toward the runtime input dispatcher.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum TranslatedTouchEvent {
    Down(TouchTarget),
    Move(TouchTarget),
    Up(TouchTarget),
}

/// Per-package input mapping profile (`F-11`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InputProfile {
    pub package_name: String,
    pub bindings: Vec<InputBinding>,
}

impl InputProfile {
    pub fn new(package_name: impl Into<String>) -> Self {
        Self {
            package_name: package_name.into(),
            bindings: Vec::new(),
        }
    }

    pub fn add_binding(&mut self, binding: InputBinding) {
        self.bindings.push(binding);
    }

    pub fn translate_key(&self, key: KeyCode, pressed: bool) -> Option<TranslatedTouchEvent> {
        for b in &self.bindings {
            if let InputBinding::KeyToTouch { key: k, target } = b {
                if *k == key {
                    return Some(if pressed {
                        TranslatedTouchEvent::Down(*target)
                    } else {
                        TranslatedTouchEvent::Up(*target)
                    });
                }
            }
        }
        None
    }

    pub fn translate_mouse(&self, button: MouseButton, pressed: bool) -> Option<TranslatedTouchEvent> {
        for b in &self.bindings {
            if let InputBinding::MouseToTouch { button: btn, target } = b {
                if *btn == button {
                    return Some(if pressed {
                        TranslatedTouchEvent::Down(*target)
                    } else {
                        TranslatedTouchEvent::Up(*target)
                    });
                }
            }
        }
        None
    }

    pub fn translate_gamepad_button(
        &self,
        button: GamepadButton,
        pressed: bool,
    ) -> Option<TranslatedTouchEvent> {
        for b in &self.bindings {
            if let InputBinding::GamepadButtonToTouch { button: btn, target } = b {
                if *btn == button {
                    return Some(if pressed {
                        TranslatedTouchEvent::Down(*target)
                    } else {
                        TranslatedTouchEvent::Up(*target)
                    });
                }
            }
        }
        None
    }
}

/// Deterministic frame-rate limiter (`F-14`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FpsLimiter {
    target_fps: u32,
    frame_budget: Duration,
}

impl FpsLimiter {
    pub fn new(target_fps: u32) -> Result<Self, InputBridgeError> {
        if !(1..=1000).contains(&target_fps) {
            return Err(InputBridgeError::InvalidFpsLimit(target_fps));
        }
        let frame_budget = Duration::from_secs_f64(1.0 / (target_fps as f64));
        Ok(Self {
            target_fps,
            frame_budget,
        })
    }

    pub const fn target_fps(&self) -> u32 {
        self.target_fps
    }

    pub const fn frame_budget(&self) -> Duration {
        self.frame_budget
    }

    /// Return the remaining sleep duration needed to meet the target frame budget.
    pub fn sleep_duration_for_elapsed(&self, elapsed: Duration) -> Duration {
        self.frame_budget.saturating_sub(elapsed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_config_and_touch_validation() {
        let win = AppWindowConfig::new("com.anr.demo", "Demo");
        assert!(win.validate().is_ok());

        let bad_win = AppWindowConfig::new("", "Demo");
        assert!(bad_win.validate().is_err());

        assert!(TouchTarget::new(0.5, 0.5).is_ok());
        assert!(TouchTarget::new(-0.1, 0.5).is_err());
        assert!(TouchTarget::new(0.5, 1.1).is_err());
        assert!(TouchTarget::new(f32::NAN, 0.5).is_err());

        let t = TouchTarget::new(0.5, 0.25).unwrap();
        assert_eq!(t.to_pixel_coords(1920, 1080), (960, 270));
    }

    #[test]
    fn input_profile_and_stick_translation() {
        let mut profile = InputProfile::new("com.anr.game");
        let atk = TouchTarget::new(0.85, 0.75).unwrap();
        let jump = TouchTarget::new(0.90, 0.60).unwrap();
        profile.add_binding(InputBinding::KeyToTouch {
            key: KeyCode::Space,
            target: jump,
        });
        profile.add_binding(InputBinding::GamepadButtonToTouch {
            button: GamepadButton::South,
            target: atk,
        });

        assert_eq!(
            profile.translate_key(KeyCode::Space, true),
            Some(TranslatedTouchEvent::Down(jump))
        );
        assert_eq!(
            profile.translate_key(KeyCode::Space, false),
            Some(TranslatedTouchEvent::Up(jump))
        );
        assert_eq!(
            profile.translate_gamepad_button(GamepadButton::South, true),
            Some(TranslatedTouchEvent::Down(atk))
        );

        let stick = GamepadStickToSwipe::new(
            GamepadStick::Left,
            TouchTarget::new(0.2, 0.8).unwrap(),
            0.1,
            0.15,
        )
        .unwrap();
        assert!(stick.translate_axes(0.05, 0.05).is_none());
        let moved = stick.translate_axes(1.0, 0.0).unwrap();
        assert!((moved.x - 0.3).abs() < 1e-5);
        assert!((moved.y - 0.8).abs() < 1e-5);
    }

    #[test]
    fn fps_limiter_bounds_and_sleep() {
        assert!(FpsLimiter::new(0).is_err());
        assert!(FpsLimiter::new(1001).is_err());

        let limiter = FpsLimiter::new(60).unwrap();
        assert_eq!(limiter.target_fps(), 60);
        let sleep = limiter.sleep_duration_for_elapsed(Duration::from_millis(6));
        assert!(sleep >= Duration::from_millis(10) && sleep <= Duration::from_millis(11));
        assert_eq!(
            limiter.sleep_duration_for_elapsed(Duration::from_millis(20)),
            Duration::ZERO
        );
    }

    #[test]
    fn adv_ib_01_zero_deadzone_and_non_finite_axes() {
        let stick = GamepadStickToSwipe::new(
            GamepadStick::Left,
            TouchTarget::new(0.5, 0.5).unwrap(),
            0.2,
            0.0,
        )
        .unwrap();
        assert!(stick.translate_axes(0.0, 0.0).is_none());
        assert!(stick.translate_axes(f32::INFINITY, 0.0).is_none());
        assert!(stick.translate_axes(f32::NAN, 0.5).is_none());
    }
}
