//! Attributes for importing an Android hardware buffer as an EGL dmabuf image.
//!
//! The fd and geometry come from the display handle message; the EGL context
//! calls live in the paint path, so this module stays pure and testable.

pub const EGL_LINUX_DMA_BUF_EXT: i32 = 0x3270;
pub const EGL_LINUX_DRM_FOURCC_EXT: i32 = 0x3271;
pub const EGL_DMA_BUF_PLANE0_FD_EXT: i32 = 0x3272;
pub const EGL_DMA_BUF_PLANE0_OFFSET_EXT: i32 = 0x3273;
pub const EGL_DMA_BUF_PLANE0_PITCH_EXT: i32 = 0x3274;
pub const EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT: i32 = 0x3443;
pub const EGL_DMA_BUF_PLANE0_MODIFIER_HI_EXT: i32 = 0x3444;
pub const EGL_WIDTH: i32 = 0x3057;
pub const EGL_HEIGHT: i32 = 0x3056;
pub const EGL_NONE: i32 = 0x3038;

/// `fourcc_code` from the DRM headers.
pub const fn fourcc(code: [u8; 4]) -> u32 {
    (code[0] as u32) | (code[1] as u32) << 8 | (code[2] as u32) << 16 | (code[3] as u32) << 24
}

/// Android `RGBA_8888` in memory is little-endian `A B G R`, i.e. DRM `ABGR8888`.
pub const DRM_FORMAT_ABGR8888: u32 = fourcc(*b"AB24");

use std::ffi::c_void;

#[link(name = "EGL")]
extern "C" {
    fn eglGetCurrentDisplay() -> *mut c_void;
    fn eglGetProcAddress(name: *const u8) -> *mut c_void;
    fn eglGetError() -> i32;
}

type CreateImage =
    unsafe extern "C" fn(*mut c_void, *mut c_void, u32, *mut c_void, *const i32) -> *mut c_void;
type DestroyImage = unsafe extern "C" fn(*mut c_void, *mut c_void) -> u32;

fn extension<T>(name: &'static [u8]) -> Option<T> {
    // SAFETY: the pointer comes from libEGL for a requested extension name and
    // is only cast to its documented signature by the caller.
    unsafe {
        let pointer = eglGetProcAddress(name.as_ptr());
        (!pointer.is_null()).then(|| std::mem::transmute_copy::<*mut c_void, T>(&pointer))
    }
}

fn create_image_fn() -> Option<CreateImage> {
    extension(b"eglCreateImageKHR\0")
}

fn destroy_image_fn() -> Option<DestroyImage> {
    extension(b"eglDestroyImageKHR\0")
}

type TargetTexture = unsafe extern "C" fn(u32, *mut c_void);

fn target_texture_fn() -> Option<TargetTexture> {
    extension(b"glEGLImageTargetTexture2DOES\0")
}

/// GL_TEXTURE_2D for the OES extension.
pub const GL_TEXTURE_2D: u32 = 0x0DE1;

/// Binds the EGLImage to a GL texture and reads it back as RGBA bytes.
///
/// The readback keeps the existing CPU display path as the fallback while the
/// direct draw is not implemented; the pixels still come from the dmabuf.
pub fn readback(
    gl: &glow::Context,
    image: &DmabufImage,
) -> Option<(u32, u32, Vec<u8>)> {
    use glow::HasContext;

    let egl_image = create_image(image)?;
    let Some(attach) = target_texture_fn() else {
        eprintln!("dmabuf target_texture missing");
        destroy_image(egl_image);
        return None;
    };
    // SAFETY: the GL context is current while the callback runs.
    let result = unsafe {
        let texture = gl.create_texture().ok()?;
        gl.bind_texture(glow::TEXTURE_2D, Some(texture));
        attach(GL_TEXTURE_2D, egl_image);
        let gl_error = gl.get_error();
        if gl_error != glow::NO_ERROR {
            eprintln!("dmabuf attach gl error {:#x}", gl_error);
        }
        let framebuffer = gl.create_framebuffer().ok()?;
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
        gl.framebuffer_texture_2d(
            glow::FRAMEBUFFER,
            glow::COLOR_ATTACHMENT0,
            glow::TEXTURE_2D,
            Some(texture),
            0,
        );
        Some((texture, framebuffer))
    };
    let (texture, framebuffer) = match result {
        Some(resources) => resources,
        None => return None,
    };
    let mut pixels = vec![0u8; image.width as usize * image.height as usize * 4];
    // SAFETY: the framebuffer has a complete RGBA8888 color attachment.
    unsafe {
        gl.read_pixels(
            0,
            0,
            image.width as i32,
            image.height as i32,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            glow::PixelPackData::Slice(&mut pixels),
        );
        gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        gl.delete_framebuffer(framebuffer);
        gl.delete_texture(texture);
    }
    destroy_image(egl_image);
    Some((image.width, image.height, pixels))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DmabufImage {
    pub fd: i32,
    pub width: u32,
    pub height: u32,
    pub pitch: u32,
    pub fourcc: u32,
    pub modifier: u64,
}

/// Terminated `EGLint` attribute list for `eglCreateImageKHR`.
pub fn import_attributes(image: &DmabufImage) -> Vec<i32> {
    let mut attributes = vec![
        EGL_WIDTH,
        image.width as i32,
        EGL_HEIGHT,
        image.height as i32,
        EGL_LINUX_DRM_FOURCC_EXT,
        image.fourcc as i32,
        EGL_DMA_BUF_PLANE0_FD_EXT,
        image.fd,
        EGL_DMA_BUF_PLANE0_OFFSET_EXT,
        0,
        EGL_DMA_BUF_PLANE0_PITCH_EXT,
        image.pitch as i32,
    ];
    if image.modifier != 0 {
        attributes.extend([
            EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT,
            image.modifier as u32 as i32,
            EGL_DMA_BUF_PLANE0_MODIFIER_HI_EXT,
            (image.modifier >> 32) as u32 as i32,
        ]);
    }
    attributes.push(EGL_NONE);
    attributes
}

/// Imports the dmabuf into the current EGL context; `None` without one.
pub fn create_image(image: &DmabufImage) -> Option<*mut c_void> {
    // SAFETY: reads the calling thread's current EGL display (null when none).
    let display = unsafe { eglGetCurrentDisplay() };
    if display.is_null() {
        return None;
    }
    let Some(create) = create_image_fn() else {
        eprintln!("dmabuf eglCreateImageKHR missing");
        return None;
    };
    let attributes = import_attributes(image);
    // SAFETY: `attributes` is a terminated EGLint list that outlives the call,
    // and the fd stays owned by the caller.
    let handle = unsafe {
        create(
            display,
            std::ptr::null_mut(),
            EGL_LINUX_DMA_BUF_EXT as u32,
            std::ptr::null_mut(),
            attributes.as_ptr(),
        )
    };
    if handle.is_null() {
        eprintln!(
            "dmabuf eglCreateImageKHR failed err={:#x} fd={} {}x{} pitch={} fourcc={:#x} modifier={:#x}",
            unsafe { eglGetError() },
            image.fd,
            image.width,
            image.height,
            image.pitch,
            image.fourcc,
            image.modifier
        );
        return None;
    }
    Some(handle)
}

/// Destroys an image returned by [`create_image`].
pub fn destroy_image(handle: *mut c_void) {
    let Some(destroy) = destroy_image_fn() else {
        return;
    };
    // SAFETY: the handle came from eglCreateImageKHR on this thread's display.
    unsafe {
        destroy(eglGetCurrentDisplay(), handle);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_image_without_a_current_egl_context() {
        let image = DmabufImage {
            fd: 1,
            width: 8,
            height: 8,
            pitch: 32,
            fourcc: DRM_FORMAT_ABGR8888,
            modifier: 0,
        };
        assert_eq!(create_image(&image), None);
    }

    #[test]
    fn abgr_fourcc_matches_drm_layout() {
        assert_eq!(DRM_FORMAT_ABGR8888, 0x3432_4241);
        assert_eq!(fourcc(*b"XR24"), 0x3432_5258);
    }

    #[test]
    fn attributes_carry_fd_stride_size_and_terminator() {
        let image = DmabufImage {
            fd: 7,
            width: 640,
            height: 480,
            pitch: 2560,
            fourcc: DRM_FORMAT_ABGR8888,
            modifier: 0,
        };
        let attributes = import_attributes(&image);
        assert_eq!(attributes.last(), Some(&EGL_NONE));
        assert_eq!(attributes.iter().filter(|value| **value == EGL_NONE).count(), 1);
        for (key, value) in [
            (EGL_DMA_BUF_PLANE0_FD_EXT, 7),
            (EGL_WIDTH, 640),
            (EGL_HEIGHT, 480),
            (EGL_DMA_BUF_PLANE0_PITCH_EXT, 2560),
            (EGL_LINUX_DRM_FOURCC_EXT, DRM_FORMAT_ABGR8888 as i32),
        ] {
            let index = attributes.iter().position(|value| *value == key).unwrap();
            assert_eq!(attributes[index + 1], value);
        }
        assert!(!attributes.contains(&EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT));
    }

    #[test]
    fn modifiers_are_split_into_low_and_high_words() {
        let image = DmabufImage {
            fd: 3,
            width: 128,
            height: 128,
            pitch: 512,
            fourcc: DRM_FORMAT_ABGR8888,
            modifier: 0x0102_0304_0506_0708,
        };
        let attributes = import_attributes(&image);
        let low = attributes
            .iter()
            .position(|value| *value == EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT)
            .unwrap();
        let high = attributes
            .iter()
            .position(|value| *value == EGL_DMA_BUF_PLANE0_MODIFIER_HI_EXT)
            .unwrap();
        assert_eq!(attributes[low + 1], 0x0506_0708);
        assert_eq!(attributes[high + 1], 0x0102_0304);
    }
}
