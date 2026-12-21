use crate::backend::DisplayServer;
use crate::diagnostics::{probe_display_sockets, DisplaySocketProbe};
use crate::frame_pacer::{FrameMetrics, FrameSampleCollector};
use crate::gralloc::{DmaBufDescriptor, GrallocError};
use runtime_core::exit_codes::ExitCode;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::Instant;
use thiserror::Error;

/// Lifecycle state of a host presenter session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PresenterState {
    Disconnected,
    Connecting,
    Ready,
    Presenting,
    Stopped,
}

impl PresenterState {
    /// Returns whether transitioning from `self` to `next` is valid.
    pub const fn can_transition_to(self, next: Self) -> bool {
        matches!(
            (self, next),
            (Self::Disconnected, Self::Connecting | Self::Stopped)
                | (
                    Self::Connecting,
                    Self::Ready | Self::Disconnected | Self::Stopped
                )
                | (
                    Self::Ready,
                    Self::Presenting | Self::Disconnected | Self::Stopped
                )
                | (
                    Self::Presenting,
                    Self::Ready | Self::Disconnected | Self::Stopped
                )
        )
    }
}

/// Errors returned by presenter session validation, connection, and frame submission.
#[derive(Debug, Error)]
pub enum PresenterError {
    #[error("invalid window surface specification: {0}")]
    InvalidSurface(String),
    #[error("invalid presenter state transition from {from:?} to {to:?}")]
    InvalidTransition {
        from: PresenterState,
        to: PresenterState,
    },
    #[error("host display unavailable: {0}")]
    DisplayUnavailable(String),
    #[error("window surface not open for app package '{0}'")]
    SurfaceNotFound(String),
    #[error("window surface already open for app package '{0}'")]
    SurfaceAlreadyOpen(String),
    #[error("invalid dma-buf frame descriptor: {0}")]
    InvalidFrame(#[from] GrallocError),
    #[error("frame presentation timestamp must be strictly greater than the previous frame")]
    NonMonotonicTimestamp,
}

impl PresenterError {
    pub const fn exit_code(&self) -> ExitCode {
        match self {
            Self::DisplayUnavailable(_) => ExitCode::BootFailure,
            Self::InvalidSurface(_)
            | Self::InvalidTransition { .. }
            | Self::SurfaceNotFound(_)
            | Self::SurfaceAlreadyOpen(_)
            | Self::InvalidFrame(_)
            | Self::NonMonotonicTimestamp => ExitCode::ValidationError,
        }
    }
}

/// Specification for an independent host desktop window surface owned by an Android app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowSurfaceSpec {
    pub app_package: String,
    pub width: u32,
    pub height: u32,
    pub title: String,
    pub display_id: u32,
}

impl WindowSurfaceSpec {
    pub fn new(
        app_package: impl Into<String>,
        width: u32,
        height: u32,
        title: impl Into<String>,
        display_id: u32,
    ) -> Self {
        Self {
            app_package: app_package.into(),
            width,
            height,
            title: title.into(),
            display_id,
        }
    }

    /// Validates that the app package is non-empty and window dimensions are > 0.
    pub fn validate(&self) -> Result<(), PresenterError> {
        if self.app_package.trim().is_empty() {
            return Err(PresenterError::InvalidSurface(
                "app_package must be non-empty".into(),
            ));
        }
        if self.width == 0 || self.height == 0 {
            return Err(PresenterError::InvalidSurface(format!(
                "window dimensions {}x{} must be greater than zero",
                self.width, self.height
            )));
        }
        Ok(())
    }
}

/// Clean-room host presenter session tracking display socket readiness,
/// independent per-app window surfaces, and real submitted DMA-BUF frame timings.
#[derive(Debug, Clone)]
pub struct PresenterSession {
    state: PresenterState,
    socket_probe: DisplaySocketProbe,
    active_display: Option<DisplayServer>,
    windows: BTreeMap<String, WindowSurfaceSpec>,
    frame_collector: FrameSampleCollector,
    last_frame_timestamp: Option<Instant>,
    frames_submitted: u64,
}

impl Default for PresenterSession {
    fn default() -> Self {
        Self::new()
    }
}

impl PresenterSession {
    /// Creates a disconnected presenter session using a live host display socket probe.
    pub fn new() -> Self {
        Self::with_probe(probe_display_sockets())
    }

    /// Creates a disconnected presenter session with an explicit `DisplaySocketProbe`.
    pub fn with_probe(socket_probe: DisplaySocketProbe) -> Self {
        Self {
            state: PresenterState::Disconnected,
            socket_probe,
            active_display: None,
            windows: BTreeMap::new(),
            frame_collector: FrameSampleCollector::new(),
            last_frame_timestamp: None,
            frames_submitted: 0,
        }
    }

    pub fn state(&self) -> PresenterState {
        self.state
    }

    pub fn socket_probe(&self) -> &DisplaySocketProbe {
        &self.socket_probe
    }

    pub fn active_display(&self) -> Option<DisplayServer> {
        self.active_display
    }

    pub fn windows(&self) -> &BTreeMap<String, WindowSurfaceSpec> {
        &self.windows
    }

    pub fn window(&self, app_package: &str) -> Option<&WindowSurfaceSpec> {
        self.windows.get(app_package)
    }

    pub fn window_count(&self) -> usize {
        self.windows.len()
    }

    pub fn frames_submitted(&self) -> u64 {
        self.frames_submitted
    }

    /// Returns aggregate metrics computed strictly from real submitted frame intervals.
    pub fn frame_metrics(&self) -> Option<FrameMetrics> {
        self.frame_collector.compute_metrics()
    }

    fn transition_to(&mut self, next: PresenterState) -> Result<(), PresenterError> {
        if !self.state.can_transition_to(next) {
            return Err(PresenterError::InvalidTransition {
                from: self.state,
                to: next,
            });
        }
        self.state = next;
        Ok(())
    }

    /// Attempts to connect to an available host display socket (Wayland preferred over X11)
    /// and verifies DRI render-node readability.
    ///
    /// Fails honestly without fabricating a fallback display when sockets or render node
    /// are unavailable, returning to `PresenterState::Disconnected`.
    pub fn connect(&mut self) -> Result<DisplayServer, PresenterError> {
        self.transition_to(PresenterState::Connecting)?;

        let has_wayland = self.socket_probe.wayland_socket_present;
        let has_x11 = !self.socket_probe.x11_sockets.is_empty();
        let has_render_node = self.socket_probe.render_node_readable;

        if (!has_wayland && !has_x11) || !has_render_node {
            let mut missing = Vec::new();
            if !has_wayland && !has_x11 {
                missing.push("neither Wayland nor X11 socket is present".to_string());
            }
            if !has_render_node {
                missing.push(format!(
                    "render node '{}' is not readable",
                    self.socket_probe.render_node_path
                ));
            }
            self.active_display = None;
            self.state = PresenterState::Disconnected;
            return Err(PresenterError::DisplayUnavailable(missing.join("; ")));
        }

        let display = if has_wayland {
            DisplayServer::Wayland
        } else {
            DisplayServer::X11
        };
        self.active_display = Some(display);
        self.transition_to(PresenterState::Ready)?;
        Ok(display)
    }

    /// Registers an independent desktop window surface for an app package.
    pub fn open_window(&mut self, spec: WindowSurfaceSpec) -> Result<(), PresenterError> {
        if !matches!(self.state, PresenterState::Ready | PresenterState::Presenting) {
            return Err(PresenterError::InvalidTransition {
                from: self.state,
                to: PresenterState::Presenting,
            });
        }
        spec.validate()?;
        if self.windows.contains_key(&spec.app_package) {
            return Err(PresenterError::SurfaceAlreadyOpen(spec.app_package));
        }
        self.windows.insert(spec.app_package.clone(), spec);
        Ok(())
    }

    /// Closes an active window surface for an app package.
    /// Transitions from `Presenting` back to `Ready` when the last window closes.
    pub fn close_window(&mut self, app_package: &str) -> Result<WindowSurfaceSpec, PresenterError> {
        if !matches!(self.state, PresenterState::Ready | PresenterState::Presenting) {
            return Err(PresenterError::InvalidTransition {
                from: self.state,
                to: PresenterState::Ready,
            });
        }
        let removed = self
            .windows
            .remove(app_package)
            .ok_or_else(|| PresenterError::SurfaceNotFound(app_package.to_string()))?;
        if self.windows.is_empty() && self.state == PresenterState::Presenting {
            self.transition_to(PresenterState::Ready)?;
        }
        Ok(removed)
    }

    /// Records a real submitted DMA-BUF frame for an open app window and updates
    /// `FrameSampleCollector` with the elapsed inter-frame duration.
    pub fn submit_frame(
        &mut self,
        app_package: &str,
        dmabuf: &DmaBufDescriptor,
        presented_at: Instant,
    ) -> Result<(), PresenterError> {
        if !matches!(self.state, PresenterState::Ready | PresenterState::Presenting) {
            return Err(PresenterError::InvalidTransition {
                from: self.state,
                to: PresenterState::Presenting,
            });
        }
        if !self.windows.contains_key(app_package) {
            return Err(PresenterError::SurfaceNotFound(app_package.to_string()));
        }
        dmabuf.validate()?;

        if let Some(prev) = self.last_frame_timestamp {
            if presented_at <= prev {
                return Err(PresenterError::NonMonotonicTimestamp);
            }
            self.frame_collector
                .record_duration(presented_at.duration_since(prev));
        }
        self.last_frame_timestamp = Some(presented_at);
        self.frames_submitted += 1;

        if self.state == PresenterState::Ready {
            self.transition_to(PresenterState::Presenting)?;
        }
        Ok(())
    }

    /// Stops the presenter session and closes tracked window surfaces.
    pub fn stop(&mut self) -> Result<(), PresenterError> {
        self.transition_to(PresenterState::Stopped)?;
        self.windows.clear();
        self.active_display = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gralloc::{GrallocBufferSpec, PixelFormat};
    use std::time::Duration;

    fn wayland_and_render_probe() -> DisplaySocketProbe {
        DisplaySocketProbe {
            wayland_socket_path: Some("/run/user/1000/wayland-0".into()),
            wayland_socket_present: true,
            x11_sockets: Vec::new(),
            render_node_path: "/dev/dri/renderD128".into(),
            render_node_readable: true,
        }
    }

    fn x11_only_probe() -> DisplaySocketProbe {
        DisplaySocketProbe {
            wayland_socket_path: None,
            wayland_socket_present: false,
            x11_sockets: vec!["/tmp/.X11-unix/X0".into()],
            render_node_path: "/dev/dri/renderD128".into(),
            render_node_readable: true,
        }
    }

    fn missing_all_probe() -> DisplaySocketProbe {
        DisplaySocketProbe {
            wayland_socket_path: None,
            wayland_socket_present: false,
            x11_sockets: Vec::new(),
            render_node_path: "/dev/dri/renderD128".into(),
            render_node_readable: false,
        }
    }

    fn valid_dmabuf() -> DmaBufDescriptor {
        let spec = GrallocBufferSpec::new(1280, 720, PixelFormat::Rgba8888);
        DmaBufDescriptor::from_spec(&spec, 7, 0).expect("valid dmabuf")
    }

    #[test]
    fn valid_state_transitions_and_terminal_stop() {
        let mut session = PresenterSession::with_probe(wayland_and_render_probe());
        assert_eq!(session.state(), PresenterState::Disconnected);
        assert!(session.active_display().is_none());
        assert!(session.frame_metrics().is_none());

        // Cannot open window or submit frame while disconnected.
        let win = WindowSurfaceSpec::new("com.example.game", 1280, 720, "Game", 1);
        assert!(session.open_window(win.clone()).is_err());
        assert!(session
            .submit_frame("com.example.game", &valid_dmabuf(), Instant::now())
            .is_err());

        let display = session.connect().expect("connect succeeds");
        assert_eq!(display, DisplayServer::Wayland);
        assert_eq!(session.state(), PresenterState::Ready);
        assert_eq!(session.active_display(), Some(DisplayServer::Wayland));

        // Double connect from Ready is rejected.
        assert!(matches!(
            session.connect(),
            Err(PresenterError::InvalidTransition {
                from: PresenterState::Ready,
                to: PresenterState::Connecting
            })
        ));

        session.open_window(win).expect("open window");
        assert_eq!(session.state(), PresenterState::Ready);

        session
            .submit_frame("com.example.game", &valid_dmabuf(), Instant::now())
            .expect("submit first frame");
        assert_eq!(session.state(), PresenterState::Presenting);

        session.stop().expect("stop succeeds");
        assert_eq!(session.state(), PresenterState::Stopped);
        assert_eq!(session.window_count(), 0);
        assert!(session.active_display().is_none());

        // Stopped is terminal.
        assert!(session.connect().is_err());
        assert!(session.stop().is_err());
    }

    #[test]
    fn connect_selects_x11_when_wayland_absent() {
        let mut session = PresenterSession::with_probe(x11_only_probe());
        let display = session.connect().expect("x11 connect succeeds");
        assert_eq!(display, DisplayServer::X11);
        assert_eq!(session.state(), PresenterState::Ready);
    }

    #[test]
    fn connect_fails_honestly_when_display_sockets_or_render_node_missing() {
        let mut missing_all = PresenterSession::with_probe(missing_all_probe());
        let err = missing_all.connect().unwrap_err();
        assert_eq!(err.exit_code(), ExitCode::BootFailure);
        assert!(err.to_string().contains("Wayland"));
        assert!(err.to_string().contains("renderD128"));
        assert_eq!(missing_all.state(), PresenterState::Disconnected);
        assert!(missing_all.active_display().is_none());

        // Wayland present, but render node unreadable must still fail.
        let mut no_render = PresenterSession::with_probe(DisplaySocketProbe {
            render_node_readable: false,
            ..wayland_and_render_probe()
        });
        assert!(matches!(
            no_render.connect(),
            Err(PresenterError::DisplayUnavailable(_))
        ));
        assert_eq!(no_render.state(), PresenterState::Disconnected);

        // Render node readable, but neither Wayland nor X11 socket present must fail.
        let mut no_sockets = PresenterSession::with_probe(DisplaySocketProbe {
            wayland_socket_path: None,
            wayland_socket_present: false,
            x11_sockets: Vec::new(),
            render_node_path: "/dev/dri/renderD128".into(),
            render_node_readable: true,
        });
        assert!(matches!(
            no_sockets.connect(),
            Err(PresenterError::DisplayUnavailable(_))
        ));
        assert_eq!(no_sockets.state(), PresenterState::Disconnected);
    }

    #[test]
    fn window_surface_validation_and_multi_app_lifecycle() {
        assert!(WindowSurfaceSpec::new("", 1280, 720, "Empty", 0)
            .validate()
            .is_err());
        assert!(WindowSurfaceSpec::new("   ", 1280, 720, "Blank", 0)
            .validate()
            .is_err());
        assert!(WindowSurfaceSpec::new("com.example.a", 0, 720, "ZeroW", 0)
            .validate()
            .is_err());
        assert!(WindowSurfaceSpec::new("com.example.a", 1280, 0, "ZeroH", 0)
            .validate()
            .is_err());

        let mut session = PresenterSession::with_probe(wayland_and_render_probe());
        session.connect().unwrap();

        let app_a = WindowSurfaceSpec::new("com.example.a", 1280, 720, "App A", 1);
        let app_b = WindowSurfaceSpec::new("com.example.b", 1920, 1080, "App B", 2);

        session.open_window(app_a.clone()).unwrap();
        session.open_window(app_b.clone()).unwrap();
        assert_eq!(session.window_count(), 2);
        assert_eq!(session.window("com.example.a"), Some(&app_a));
        assert_eq!(session.window("com.example.b"), Some(&app_b));

        // Duplicate window open for same package fails.
        assert!(matches!(
            session.open_window(app_a.clone()),
            Err(PresenterError::SurfaceAlreadyOpen(ref pkg)) if pkg == "com.example.a"
        ));

        // Presenting on app_a and closing app_b keeps Presenting state.
        session
            .submit_frame("com.example.a", &valid_dmabuf(), Instant::now())
            .unwrap();
        assert_eq!(session.state(), PresenterState::Presenting);

        let closed_b = session.close_window("com.example.b").unwrap();
        assert_eq!(closed_b, app_b);
        assert_eq!(session.window_count(), 1);
        assert_eq!(session.state(), PresenterState::Presenting);

        // Closing missing window fails.
        assert!(matches!(
            session.close_window("com.example.missing"),
            Err(PresenterError::SurfaceNotFound(_))
        ));

        // Closing the final window transitions Presenting -> Ready.
        let closed_a = session.close_window("com.example.a").unwrap();
        assert_eq!(closed_a, app_a);
        assert_eq!(session.window_count(), 0);
        assert_eq!(session.state(), PresenterState::Ready);
    }

    #[test]
    fn frame_submission_accounting_and_validation() {
        let mut session = PresenterSession::with_probe(wayland_and_render_probe());
        session.connect().unwrap();
        session
            .open_window(WindowSurfaceSpec::new("com.example.game", 1280, 720, "Game", 1))
            .unwrap();

        let dmabuf = valid_dmabuf();
        let bad_dmabuf = DmaBufDescriptor { fd: -1, ..dmabuf.clone() };
        let t0 = Instant::now();

        // Unknown surface rejected.
        assert!(matches!(
            session.submit_frame("com.example.other", &dmabuf, t0),
            Err(PresenterError::SurfaceNotFound(_))
        ));
        assert_eq!(session.frames_submitted(), 0);

        // Invalid DMA-BUF rejected.
        assert!(matches!(
            session.submit_frame("com.example.game", &bad_dmabuf, t0),
            Err(PresenterError::InvalidFrame(_))
        ));
        assert_eq!(session.frames_submitted(), 0);

        // First real frame increments count but cannot invent an FPS sample.
        session.submit_frame("com.example.game", &dmabuf, t0).unwrap();
        assert_eq!(session.frames_submitted(), 1);
        assert!(session.frame_metrics().is_none());

        // Non-monotonic timestamp rejected without mutating counters.
        assert!(matches!(
            session.submit_frame("com.example.game", &dmabuf, t0),
            Err(PresenterError::NonMonotonicTimestamp)
        ));
        assert_eq!(session.frames_submitted(), 1);
        assert!(session.frame_metrics().is_none());

        // Real 16ms and 20ms inter-frame intervals yield accurate metrics.
        let t1 = t0 + Duration::from_millis(16);
        let t2 = t1 + Duration::from_millis(20);
        session.submit_frame("com.example.game", &dmabuf, t1).unwrap();
        session.submit_frame("com.example.game", &dmabuf, t2).unwrap();

        assert_eq!(session.frames_submitted(), 3);
        let metrics = session.frame_metrics().expect("metrics from real intervals");
        assert_eq!(metrics.sample_count, 2);
        assert!((metrics.avg_frame_time_ms - 18.0).abs() < 1e-6);
        assert!((metrics.min_frame_time_ms - 16.0).abs() < 1e-6);
        assert!((metrics.max_frame_time_ms - 20.0).abs() < 1e-6);
        assert!((metrics.avg_fps - (1000.0 / 18.0)).abs() < 1e-6);
    }
}
