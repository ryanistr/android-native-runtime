use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum GrallocError {
    #[error("invalid buffer specification: {0}")]
    InvalidSpec(String),
}

/// Android Gralloc pixel formats supported for DMA-BUF buffer sharing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PixelFormat {
    Rgba8888,
    Rgbx8888,
    Bgra8888,
    Rgb565,
    Nv12,
    Yv12,
}

impl PixelFormat {
    /// Bytes per pixel for packed formats, or primary-plane bytes per pixel for planar YUV.
    pub const fn bytes_per_pixel(self) -> u32 {
        match self {
            Self::Rgba8888 | Self::Rgbx8888 | Self::Bgra8888 => 4,
            Self::Rgb565 => 2,
            Self::Nv12 | Self::Yv12 => 1,
        }
    }

    pub const fn drm_fourcc(self) -> &'static str {
        match self {
            Self::Rgba8888 => "AB24",
            Self::Rgbx8888 => "XB24",
            Self::Bgra8888 => "AR24",
            Self::Rgb565 => "RG16",
            Self::Nv12 => "NV12",
            Self::Yv12 => "YV12",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GrallocUsage {
    HwTexture,
    HwRender,
    HwComposer,
    SwReadOften,
    SwWriteOften,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrallocBufferSpec {
    pub width: u32,
    pub height: u32,
    pub format: PixelFormat,
    pub usage: Vec<GrallocUsage>,
    pub stride_align: u32,
}

impl GrallocBufferSpec {
    pub fn new(width: u32, height: u32, format: PixelFormat) -> Self {
        Self {
            width,
            height,
            format,
            usage: vec![GrallocUsage::HwTexture, GrallocUsage::HwRender],
            stride_align: 64,
        }
    }

    pub fn validate(&self) -> Result<(), GrallocError> {
        if self.width == 0 || self.height == 0 {
            return Err(GrallocError::InvalidSpec(
                "width and height must be non-zero".into(),
            ));
        }
        if self.stride_align == 0 || !self.stride_align.is_power_of_two() {
            return Err(GrallocError::InvalidSpec(
                "stride_align must be a non-zero power of two".into(),
            ));
        }
        Ok(())
    }

    /// Aligned row stride in bytes.
    pub fn aligned_stride_bytes(&self) -> Result<u32, GrallocError> {
        self.validate()?;
        let raw = self
            .width
            .checked_mul(self.format.bytes_per_pixel())
            .ok_or_else(|| GrallocError::InvalidSpec("stride byte width overflow".into()))?;
        let mask = self.stride_align - 1;
        let aligned = raw
            .checked_add(mask)
            .ok_or_else(|| GrallocError::InvalidSpec("aligned stride overflow".into()))?
            & !mask;
        Ok(aligned)
    }

    /// Total allocation size in bytes.
    pub fn allocation_size_bytes(&self) -> Result<usize, GrallocError> {
        let stride = self.aligned_stride_bytes()? as usize;
        let h = self.height as usize;
        let base = stride
            .checked_mul(h)
            .ok_or_else(|| GrallocError::InvalidSpec("allocation size overflow".into()))?;
        let bytes = match self.format {
            PixelFormat::Nv12 | PixelFormat::Yv12 => base
                .checked_add(base / 2)
                .ok_or_else(|| GrallocError::InvalidSpec("planar allocation size overflow".into()))?,
            _ => base,
        };
        Ok(bytes)
    }
}

/// Linux DMA-BUF export descriptor bridging Android Gralloc buffers to Mesa/Wayland/X11.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmaBufDescriptor {
    pub fd: i32,
    pub width: u32,
    pub height: u32,
    pub stride_bytes: u32,
    pub format: PixelFormat,
    pub drm_modifier: u64,
    pub size_bytes: usize,
}

impl DmaBufDescriptor {
    pub fn from_spec(spec: &GrallocBufferSpec, fd: i32, drm_modifier: u64) -> Result<Self, GrallocError> {
        let stride_bytes = spec.aligned_stride_bytes()?;
        let size_bytes = spec.allocation_size_bytes()?;
        Ok(Self {
            fd,
            width: spec.width,
            height: spec.height,
            stride_bytes,
            format: spec.format,
            drm_modifier,
            size_bytes,
        })
    }

    pub fn validate(&self) -> Result<(), GrallocError> {
        if self.fd < 0 {
            return Err(GrallocError::InvalidSpec("dma-buf fd must be >= 0".into()));
        }
        if self.width == 0 || self.height == 0 || self.stride_bytes == 0 || self.size_bytes == 0 {
            return Err(GrallocError::InvalidSpec(
                "dma-buf dimensions, stride, and size must be non-zero".into(),
            ));
        }
        Ok(())
    }
}
