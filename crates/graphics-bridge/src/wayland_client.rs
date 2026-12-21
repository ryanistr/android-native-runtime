use serde::{Deserialize, Serialize};
use std::env;
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_void};
use std::ptr;

const LIBWAYLAND_CLIENT_SONAME: &[u8] = b"libwayland-client.so.0\0";
const SYM_WL_DISPLAY_CONNECT: &[u8] = b"wl_display_connect\0";
const SYM_WL_DISPLAY_DISCONNECT: &[u8] = b"wl_display_disconnect\0";

type WlDisplayConnectFn = unsafe extern "C" fn(*const c_char) -> *mut c_void;
type WlDisplayDisconnectFn = unsafe extern "C" fn(*mut c_void);

/// Result of a live Wayland compositor connection probe via `libwayland-client.so.0`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaylandConnectionReport {
    pub library_loaded: bool,
    pub display_name: Option<String>,
    pub connected: bool,
    pub error: Option<String>,
}

struct DlHandle(*mut c_void);

impl Drop for DlHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // Safety: `self.0` was returned by `libc::dlopen` and has not been closed yet.
            unsafe {
                libc::dlclose(self.0);
            }
        }
    }
}

unsafe fn last_dlerror() -> Option<String> {
    let err = libc::dlerror();
    if err.is_null() {
        None
    } else {
        Some(CStr::from_ptr(err).to_string_lossy().into_owned())
    }
}

/// Probe a live Wayland compositor handshake using `dlopen("libwayland-client.so.0")`
/// and `wl_display_connect` / `wl_display_disconnect`.
///
/// When `display_name` is `None`, `wl_display_connect(NULL)` is called, which consults
/// `WAYLAND_DISPLAY` (falling back to `"wayland-0"` per libwayland-client semantics).
/// Both the Wayland display connection and the `dlopen` handle are cleanly closed before return.
pub fn probe_wayland_display(display_name: Option<&str>) -> WaylandConnectionReport {
    let reported_display = display_name
        .map(str::to_owned)
        .or_else(|| env::var("WAYLAND_DISPLAY").ok());

    let c_display = match display_name {
        Some(name) => match CString::new(name) {
            Ok(cs) => Some(cs),
            Err(_) => {
                return WaylandConnectionReport {
                    library_loaded: false,
                    display_name: reported_display,
                    connected: false,
                    error: Some("display name contains an interior NUL byte".to_string()),
                };
            }
        },
        None => None,
    };

    // Safety: null-terminated constant SONAME passed to dlopen.
    let raw_handle = unsafe {
        libc::dlerror();
        libc::dlopen(
            LIBWAYLAND_CLIENT_SONAME.as_ptr() as *const c_char,
            libc::RTLD_LAZY,
        )
    };
    if raw_handle.is_null() {
        let reason = unsafe { last_dlerror() }
            .unwrap_or_else(|| "unknown dlopen failure".to_string());
        return WaylandConnectionReport {
            library_loaded: false,
            display_name: reported_display,
            connected: false,
            error: Some(format!("failed to load libwayland-client.so.0: {reason}")),
        };
    }
    let handle = DlHandle(raw_handle);

    // Safety: `handle.0` is a valid non-null dlopen handle and symbol names are NUL-terminated.
    let connect_sym = unsafe {
        libc::dlerror();
        libc::dlsym(handle.0, SYM_WL_DISPLAY_CONNECT.as_ptr() as *const c_char)
    };
    if connect_sym.is_null() {
        let reason = unsafe { last_dlerror() }
            .unwrap_or_else(|| "symbol not found".to_string());
        return WaylandConnectionReport {
            library_loaded: true,
            display_name: reported_display,
            connected: false,
            error: Some(format!("failed to resolve wl_display_connect: {reason}")),
        };
    }

    let disconnect_sym = unsafe {
        libc::dlerror();
        libc::dlsym(
            handle.0,
            SYM_WL_DISPLAY_DISCONNECT.as_ptr() as *const c_char,
        )
    };
    if disconnect_sym.is_null() {
        let reason = unsafe { last_dlerror() }
            .unwrap_or_else(|| "symbol not found".to_string());
        return WaylandConnectionReport {
            library_loaded: true,
            display_name: reported_display,
            connected: false,
            error: Some(format!("failed to resolve wl_display_disconnect: {reason}")),
        };
    }

    // Safety: symbol signatures match libwayland-client's `wl_display_connect` and `wl_display_disconnect`.
    let wl_display_connect: WlDisplayConnectFn = unsafe { std::mem::transmute(connect_sym) };
    let wl_display_disconnect: WlDisplayDisconnectFn =
        unsafe { std::mem::transmute(disconnect_sym) };

    let name_ptr = c_display.as_ref().map_or(ptr::null(), |s| s.as_ptr());

    let display = unsafe {
        *libc::__errno_location() = 0;
        wl_display_connect(name_ptr)
    };

    if display.is_null() {
        let os_err = std::io::Error::last_os_error();
        let target = reported_display.as_deref().unwrap_or("<default>");
        let detail = if os_err.raw_os_error().unwrap_or(0) != 0 {
            format!("wl_display_connect({target:?}) failed: {os_err}")
        } else {
            format!("wl_display_connect({target:?}) returned null")
        };
        return WaylandConnectionReport {
            library_loaded: true,
            display_name: reported_display,
            connected: false,
            error: Some(detail),
        };
    }

    // Safety: `display` is a valid non-null pointer returned by `wl_display_connect`.
    unsafe {
        wl_display_disconnect(display);
    }

    WaylandConnectionReport {
        library_loaded: true,
        display_name: reported_display,
        connected: true,
        error: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nonexistent_display_reports_failure_with_library_loaded() {
        let report = probe_wayland_display(Some("anr-nonexistent-display-999"));
        assert!(report.library_loaded, "expected libwayland-client.so.0 to load: {report:?}");
        assert!(!report.connected, "expected connection to fail: {report:?}");
        assert_eq!(
            report.display_name.as_deref(),
            Some("anr-nonexistent-display-999")
        );
        assert!(
            report.error.as_deref().is_some_and(|e| !e.is_empty()),
            "expected a clear error message: {report:?}"
        );
    }

    #[test]
    fn live_wayland_display_connects_when_env_is_set() {
        let Ok(wayland_display) = env::var("WAYLAND_DISPLAY") else {
            return;
        };
        if wayland_display.is_empty() {
            return;
        }

        let report_env = probe_wayland_display(None);
        assert!(report_env.library_loaded, "expected library loaded: {report_env:?}");
        assert!(report_env.connected, "expected live Wayland connection via WAYLAND_DISPLAY={wayland_display:?}: {report_env:?}");
        assert!(report_env.error.is_none(), "expected no error: {report_env:?}");

        let report_explicit = probe_wayland_display(Some(&wayland_display));
        assert!(report_explicit.library_loaded);
        assert!(report_explicit.connected, "expected explicit Wayland connection to {wayland_display:?}: {report_explicit:?}");
        assert!(report_explicit.error.is_none());
    }

    #[test]
    fn interior_nul_display_name_returns_error() {
        let report = probe_wayland_display(Some("bad\0display"));
        assert!(!report.connected);
        assert!(report.error.is_some());
    }
}
