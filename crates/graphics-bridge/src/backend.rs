use runtime_core::exit_codes::ExitCode;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum GraphicsBackendError {
    #[error("invalid graphics configuration: {0}")]
    InvalidConfig(String),
}

impl GraphicsBackendError {
    pub const fn exit_code(&self) -> ExitCode {
        ExitCode::ValidationError
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DisplayServer {
    Wayland,
    X11,
    Xvfb,
    Headless,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GraphicsApi {
    Vulkan,
    OpenGlEs3,
    VulkanViaZink,
    SoftwareMesa,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum GpuSelection {
    Auto,
    Integrated,
    Discrete,
    RenderNode(String),
    SoftwareMesa,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GraphicsConfig {
    pub width: u32,
    pub height: u32,
    pub dpi: u32,
    pub scale_factor: f32,
    pub vsync: bool,
    pub display_server: DisplayServer,
    pub api: GraphicsApi,
    pub gpu: GpuSelection,
}

impl Default for GraphicsConfig {
    fn default() -> Self {
        Self {
            width: 1280,
            height: 720,
            dpi: 240,
            scale_factor: 1.0,
            vsync: true,
            display_server: DisplayServer::Wayland,
            api: GraphicsApi::Vulkan,
            gpu: GpuSelection::Auto,
        }
    }
}

impl GraphicsConfig {
    pub fn validate(&self) -> Result<(), GraphicsBackendError> {
        if self.width < 320 || self.height < 240 || self.width > 16384 || self.height > 16384 {
            return Err(GraphicsBackendError::InvalidConfig(format!(
                "resolution {}x{} out of supported range 320x240..=16384x16384",
                self.width, self.height
            )));
        }
        if !(120..=640).contains(&self.dpi) {
            return Err(GraphicsBackendError::InvalidConfig(format!(
                "dpi {} out of supported range 120..=640",
                self.dpi
            )));
        }
        if !self.scale_factor.is_finite() || !(0.5..=4.0).contains(&self.scale_factor) {
            return Err(GraphicsBackendError::InvalidConfig(format!(
                "scale_factor {} out of supported range 0.5..=4.0",
                self.scale_factor
            )));
        }
        if let GpuSelection::RenderNode(ref node) = self.gpu {
            let valid_suffix = node
                .strip_prefix("/dev/dri/renderD")
                .map(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
                .unwrap_or(false);
            if !valid_suffix {
                return Err(GraphicsBackendError::InvalidConfig(format!(
                    "render node '{node}' must be of form /dev/dri/renderD<digits>"
                )));
            }
        }
        Ok(())
    }

    pub fn scaled_dimensions(&self) -> (u32, u32) {
        let w = ((self.width as f32) * self.scale_factor).round().max(1.0) as u32;
        let h = ((self.height as f32) * self.scale_factor).round().max(1.0) as u32;
        (w, h)
    }
}
