use crate::backend::{DisplayServer, GraphicsApi};
use serde::{Deserialize, Serialize};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

/// Host GPU, Mesa, Vulkan ICD, and display-server diagnostic report (`F-15`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuDiagnosticsReport {
    pub display_env: Option<String>,
    pub wayland_display_env: Option<String>,
    pub xvfb_available: bool,
    pub dri_dir_present: bool,
    pub render_nodes: Vec<String>,
    pub libvulkan_present: bool,
    pub libgl_present: bool,
    pub libegl_present: bool,
    pub libglesv2_present: bool,
    pub mesa_dri_dir_present: bool,
    pub mesa_swrast_available: bool,
    pub mesa_zink_available: bool,
    pub mesa_dri_drivers: Vec<String>,
    pub vulkan_icd_files: Vec<String>,
    pub recommended_display_server: DisplayServer,
    pub recommended_api: GraphicsApi,
}

fn find_shared_lib(name: &str) -> bool {
    let candidates = [
        Path::new("/usr/lib/x86_64-linux-gnu").join(name),
        Path::new("/usr/lib64").join(name),
        Path::new("/usr/lib").join(name),
        Path::new("/lib/x86_64-linux-gnu").join(name),
    ];
    candidates.iter().any(|p| p.is_file())
        || env::var_os("LD_LIBRARY_PATH").is_some_and(|paths| {
            env::split_paths(&paths).any(|dir| dir.join(name).is_file())
        })
}

fn collect_dir_entries(dir: &Path, filter_ext: Option<&str>) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if let Some(ext) = filter_ext {
            if !name.ends_with(ext) {
                continue;
            }
        }
        out.push(name);
    }
    out.sort();
    out
}

/// Probe the host Linux environment for display servers, `/dev/dri` render nodes,
/// Mesa DRI drivers, Vulkan ICDs, and GL/EGL/GLES/Vulkan shared libraries.
pub fn probe_gpu_diagnostics() -> GpuDiagnosticsReport {
    let display_env = env::var("DISPLAY").ok().filter(|s| !s.is_empty());
    let wayland_display_env = env::var("WAYLAND_DISPLAY").ok().filter(|s| !s.is_empty());
    let xvfb_available = env::var_os("PATH").is_some_and(|path| {
        use std::os::unix::fs::PermissionsExt;
        env::split_paths(&path).any(|dir| {
            dir.join("Xvfb").metadata().is_ok_and(|m| {
                m.is_file() && m.permissions().mode() & 0o111 != 0
            })
        })
    });

    let dri_path = Path::new("/dev/dri");
    let dri_dir_present = dri_path.is_dir();
    let render_nodes: Vec<String> = if dri_dir_present {
        collect_dir_entries(dri_path, None)
            .into_iter()
            .filter(|n| n.starts_with("renderD"))
            .map(|n| format!("/dev/dri/{n}"))
            .collect()
    } else {
        Vec::new()
    };

    let libvulkan_present = find_shared_lib("libvulkan.so.1");
    let libgl_present = find_shared_lib("libGL.so.1");
    let libegl_present = find_shared_lib("libEGL.so.1");
    let libglesv2_present = find_shared_lib("libGLESv2.so.2");

    let mesa_dri_path = PathBuf::from("/usr/lib/x86_64-linux-gnu/dri");
    let mesa_dri_dir_present = mesa_dri_path.is_dir();
    let mesa_dri_drivers = collect_dir_entries(&mesa_dri_path, Some(".so"));
    let mesa_swrast_available = mesa_dri_drivers
        .iter()
        .any(|d| d == "swrast_dri.so" || d == "kms_swrast_dri.so");
    let mesa_zink_available = mesa_dri_drivers.iter().any(|d| d == "zink_dri.so");

    let mut vulkan_icd_files = Vec::new();
    for icd_dir in ["/etc/vulkan/icd.d", "/usr/share/vulkan/icd.d"] {
        for f in collect_dir_entries(Path::new(icd_dir), Some(".json")) {
            vulkan_icd_files.push(format!("{icd_dir}/{f}"));
        }
    }

    let recommended_display_server = if wayland_display_env.is_some() {
        DisplayServer::Wayland
    } else if display_env.is_some() {
        if xvfb_available && display_env.as_deref() == Some(":99") {
            DisplayServer::Xvfb
        } else {
            DisplayServer::X11
        }
    } else if xvfb_available {
        DisplayServer::Xvfb
    } else {
        DisplayServer::Headless
    };

    let recommended_api = if !render_nodes.is_empty() && libvulkan_present && !vulkan_icd_files.is_empty() {
        GraphicsApi::Vulkan
    } else if !render_nodes.is_empty() && (libegl_present || libglesv2_present) {
        GraphicsApi::OpenGlEs3
    } else {
        GraphicsApi::SoftwareMesa
    };

    GpuDiagnosticsReport {
        display_env,
        wayland_display_env,
        xvfb_available,
        dri_dir_present,
        render_nodes,
        libvulkan_present,
        libgl_present,
        libegl_present,
        libglesv2_present,
        mesa_dri_dir_present,
        mesa_swrast_available,
        mesa_zink_available,
        mesa_dri_drivers,
        vulkan_icd_files,
        recommended_display_server,
        recommended_api,
    }
}
