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

/// Host Wayland, X11, and DRI render-node socket/readability probe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplaySocketProbe {
    pub wayland_socket_path: Option<String>,
    pub wayland_socket_present: bool,
    pub x11_sockets: Vec<String>,
    pub render_node_path: String,
    pub render_node_readable: bool,
}

fn is_unix_socket(path: &Path) -> bool {
    use std::os::unix::fs::FileTypeExt;
    fs::metadata(path).is_ok_and(|m| m.file_type().is_socket())
}

/// Probe display sockets and render-node readability at explicit paths.
pub fn probe_display_sockets_at(
    xdg_runtime_dir: Option<&Path>,
    wayland_display: Option<&str>,
    x11_dir: &Path,
    render_node: &Path,
) -> DisplaySocketProbe {
    let wayland_socket = match wayland_display.filter(|s| !s.is_empty()) {
        Some(wd) => {
            let wd_path = Path::new(wd);
            if wd_path.is_absolute() {
                Some(wd_path.to_path_buf())
            } else {
                xdg_runtime_dir.map(|dir| dir.join(wd_path))
            }
        }
        None => None,
    };

    let wayland_socket_present = wayland_socket
        .as_deref()
        .is_some_and(is_unix_socket);
    let wayland_socket_path = wayland_socket.map(|p| p.to_string_lossy().to_string());

    let mut x11_sockets = Vec::new();
    if let Ok(entries) = fs::read_dir(x11_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if !name.starts_with('X') {
                continue;
            }
            let path = entry.path();
            if is_unix_socket(&path) {
                x11_sockets.push(path.to_string_lossy().to_string());
            }
        }
    }
    x11_sockets.sort();

    let render_node_readable = fs::File::open(render_node).is_ok();
    let render_node_path = render_node.to_string_lossy().to_string();

    DisplaySocketProbe {
        wayland_socket_path,
        wayland_socket_present,
        x11_sockets,
        render_node_path,
        render_node_readable,
    }
}

/// Probe `$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY`, `/tmp/.X11-unix/X*` sockets,
/// and `/dev/dri/renderD128` readability on the host.
pub fn probe_display_sockets() -> DisplaySocketProbe {
    let xdg_runtime_dir = env::var_os("XDG_RUNTIME_DIR")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let wayland_display = env::var("WAYLAND_DISPLAY").ok().filter(|s| !s.is_empty());

    probe_display_sockets_at(
        xdg_runtime_dir.as_deref(),
        wayland_display.as_deref(),
        Path::new("/tmp/.X11-unix"),
        Path::new("/dev/dri/renderD128"),
    )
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

    let mesa_dri_candidates = [
        "/usr/lib/x86_64-linux-gnu/dri",
        "/usr/lib64/dri",
        "/usr/lib/dri",
        "/lib/x86_64-linux-gnu/dri",
    ];
    let mesa_dri_path = mesa_dri_candidates
        .iter()
        .map(PathBuf::from)
        .find(|p| p.is_dir());
    let mesa_dri_dir_present = mesa_dri_path.is_some();
    let mesa_dri_drivers = mesa_dri_path
        .as_deref()
        .map(|p| collect_dir_entries(p, Some(".so")))
        .unwrap_or_default();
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(prefix: &str) -> Self {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let id = COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = env::temp_dir().join(format!("{prefix}-{}-{id}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("create temp dir");
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn probe_display_sockets_detects_unix_sockets_and_readable_node() {
        let tmp = TempDir::new("anr-gfx-probe");
        let xdg_dir = tmp.path().join("xdg");
        let x11_dir = tmp.path().join("x11");
        fs::create_dir_all(&xdg_dir).unwrap();
        fs::create_dir_all(&x11_dir).unwrap();

        let wayland_sock = xdg_dir.join("wayland-0");
        let _wl = UnixListener::bind(&wayland_sock).unwrap();

        let x0_sock = x11_dir.join("X0");
        let x1_sock = x11_dir.join("X1");
        let _x0 = UnixListener::bind(&x0_sock).unwrap();
        let _x1 = UnixListener::bind(&x1_sock).unwrap();
        // Regular file and non-X socket must be ignored.
        fs::write(x11_dir.join("X99"), b"not-a-socket").unwrap();
        let _other = UnixListener::bind(x11_dir.join("other-sock")).unwrap();

        let render_node = tmp.path().join("renderD128");
        fs::write(&render_node, b"").unwrap();

        let probe = probe_display_sockets_at(
            Some(&xdg_dir),
            Some("wayland-0"),
            &x11_dir,
            &render_node,
        );

        assert_eq!(
            probe.wayland_socket_path.as_deref(),
            Some(wayland_sock.to_string_lossy().as_ref())
        );
        assert!(probe.wayland_socket_present);
        assert_eq!(
            probe.x11_sockets,
            vec![
                x0_sock.to_string_lossy().to_string(),
                x1_sock.to_string_lossy().to_string(),
            ]
        );
        assert_eq!(
            probe.render_node_path,
            render_node.to_string_lossy().to_string()
        );
        assert!(probe.render_node_readable);
    }

    #[test]
    fn probe_display_sockets_handles_missing_and_regular_files() {
        let tmp = TempDir::new("anr-gfx-probe-missing");
        let xdg_dir = tmp.path().join("xdg");
        let x11_dir = tmp.path().join("x11");
        fs::create_dir_all(&xdg_dir).unwrap();
        // Regular file at WAYLAND_DISPLAY is not a Unix socket.
        let fake_wayland = xdg_dir.join("wayland-1");
        fs::write(&fake_wayland, b"plain-file").unwrap();

        let missing_render = tmp.path().join("renderD999");

        let probe = probe_display_sockets_at(
            Some(&xdg_dir),
            Some("wayland-1"),
            &x11_dir,
            &missing_render,
        );

        assert_eq!(
            probe.wayland_socket_path.as_deref(),
            Some(fake_wayland.to_string_lossy().as_ref())
        );
        assert!(!probe.wayland_socket_present);
        assert!(probe.x11_sockets.is_empty());
        assert!(!probe.render_node_readable);
    }

    #[test]
    fn probe_display_sockets_host_returns_expected_render_node_path() {
        let probe = probe_display_sockets();
        assert_eq!(probe.render_node_path, "/dev/dri/renderD128");
        assert_eq!(
            probe.render_node_readable,
            fs::File::open("/dev/dri/renderD128").is_ok()
        );
    }
}
