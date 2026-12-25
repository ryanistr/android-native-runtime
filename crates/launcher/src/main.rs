use eframe::egui;
use launcher::{LauncherApp, LauncherState, NavTab, SmokeTestConfig};
use std::process;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut smoke = SmokeTestConfig::default();

    for arg in &args {
        match arg.as_str() {
            "--smoke-test" => smoke.enabled = true,
            "--verify-views" => smoke.verify_views = true,
            "--help" | "-h" => {
                println!(
                    "anr-launcher v{}\nUsage: anr-launcher [--smoke-test] [--verify-views]",
                    env!("CARGO_PKG_VERSION")
                );
                return;
            }
            "--version" | "-V" => {
                println!("anr-launcher {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            other => {
                eprintln!("Unknown argument: {other}");
                process::exit(2);
            }
        }
    }

    let state = match LauncherState::open_default() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("Failed to initialize anr-launcher state: {e}");
            process::exit(1);
        }
    };

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 720.0])
            .with_min_inner_size([960.0, 600.0])
            .with_title("Android Native Runtime"),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };

    let smoke_verify = smoke.enabled && smoke.verify_views;
    let res = eframe::run_native(
        "Android Native Runtime",
        options,
        Box::new(move |_cc| Ok(Box::new(LauncherApp::new(state, smoke)))),
    );

    if let Err(e) = res {
        eprintln!("eframe exited with error: {e}");
        process::exit(1);
    }

    if smoke_verify {
        println!(
            "anr-launcher smoke-test OK: verified all {} views and the module WebUI window",
            NavTab::ALL.len()
        );
    } else if args.iter().any(|a| a == "--smoke-test") {
        println!("anr-launcher smoke-test OK");
    }
}
