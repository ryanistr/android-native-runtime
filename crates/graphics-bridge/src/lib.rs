pub mod backend;
pub mod diagnostics;
pub mod frame_pacer;
pub mod gralloc;
pub mod presenter;
pub mod wayland_client;

#[cfg(test)]
#[path = "../allocator/request.rs"]
mod allocator_request;

pub use backend::{DisplayServer, GpuSelection, GraphicsApi, GraphicsBackendError, GraphicsConfig};
pub use diagnostics::{
    probe_display_sockets, probe_display_sockets_at, probe_gpu_diagnostics, DisplaySocketProbe,
    GpuDiagnosticsReport,
};
pub use frame_pacer::{FrameMetrics, FramePacer, FrameSampleCollector};
pub use gralloc::{DmaBufDescriptor, GrallocBufferSpec, GrallocError, GrallocUsage, PixelFormat};
pub use presenter::{PresenterError, PresenterSession, PresenterState, WindowSurfaceSpec};
pub use wayland_client::{probe_wayland_display, WaylandConnectionReport};

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn graphics_config_validation_and_scaling() {
        let cfg = GraphicsConfig::default();
        assert!(cfg.validate().is_ok());
        assert_eq!(cfg.scaled_dimensions(), (1280, 720));

        let invalid = GraphicsConfig {
            width: 100,
            ..Default::default()
        };
        assert!(invalid.validate().is_err());

        let bad_node = GraphicsConfig {
            gpu: GpuSelection::RenderNode("/dev/null".into()),
            ..Default::default()
        };
        assert!(bad_node.validate().is_err());
    }

    #[test]
    fn gralloc_and_dmabuf_calculations() {
        let spec = GrallocBufferSpec::new(1920, 1080, PixelFormat::Rgba8888);
        assert_eq!(spec.aligned_stride_bytes().unwrap(), 7680);
        assert_eq!(spec.allocation_size_bytes().unwrap(), 7680 * 1080);

        let desc = DmaBufDescriptor::from_spec(&spec, 5, 0).unwrap();
        assert!(desc.validate().is_ok());

        let bad_desc = DmaBufDescriptor::from_spec(&spec, -1, 0).unwrap();
        assert!(bad_desc.validate().is_err());
    }

    #[test]
    fn gpu_diagnostics_probes_host_cleanly() {
        use std::os::unix::fs::PermissionsExt;

        let report = probe_gpu_diagnostics();
        let expected_xvfb = std::env::var_os("PATH").is_some_and(|path| {
            std::env::split_paths(&path).any(|dir| {
                dir.join("Xvfb")
                    .metadata()
                    .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            })
        });
        assert_eq!(report.xvfb_available, expected_xvfb);
        assert!(report.libvulkan_present);
        assert!(report.libgl_present);
        assert!(report.libegl_present);
        assert!(report.libglesv2_present);
        assert!(report.mesa_dri_dir_present);
        assert!(report.mesa_swrast_available);
        assert!(report.mesa_zink_available);
        if !report.dri_dir_present {
            assert!(report.render_nodes.is_empty());
            assert_eq!(report.recommended_api, GraphicsApi::SoftwareMesa);
        }
    }

    #[test]
    fn frame_sample_collector_computes_fps_and_percentiles() {
        let mut collector = FrameSampleCollector::new();
        assert!(collector.compute_metrics().is_none());

        // 99 frames at 16.0 ms (~62.5 FPS) and 1 slow frame at 50.0 ms (20 FPS)
        for _ in 0..99 {
            collector.record_duration(Duration::from_millis(16));
        }
        collector.record_duration(Duration::from_millis(50));

        let metrics = collector.compute_metrics().unwrap();
        assert_eq!(metrics.sample_count, 100);
        assert!((metrics.p99_frame_time_ms - 16.0).abs() < 1e-6);
        assert!((metrics.one_percent_low_fps - 20.0).abs() < 1e-6);
        assert!(metrics.avg_fps > 60.0 && metrics.avg_fps < 63.0);
    }

    #[test]
    fn adv_gb_01_and_02_config_and_gralloc_bounds() {
        let mut cfg = GraphicsConfig::default();
        cfg.gpu = GpuSelection::RenderNode("/dev/dri/renderD../../etc/passwd".into());
        assert!(cfg.validate().is_err());

        cfg.gpu = GpuSelection::RenderNode("/dev/dri/renderD".into());
        assert!(cfg.validate().is_err());

        cfg.gpu = GpuSelection::Auto;
        cfg.width = u32::MAX;
        assert!(cfg.validate().is_err());

        let spec_stride = GrallocBufferSpec::new(u32::MAX, 1, PixelFormat::Rgba8888);
        assert!(spec_stride.aligned_stride_bytes().is_err());

        let spec_nv12 = GrallocBufferSpec::new(u32::MAX - 64, u32::MAX, PixelFormat::Nv12);
        assert!(spec_nv12.allocation_size_bytes().is_err());
    }
}
