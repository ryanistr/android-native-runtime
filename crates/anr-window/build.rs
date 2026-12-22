use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let source = "../graphics-bridge/display/window.c";
    println!("cargo:rerun-if-changed={source}");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let object = out.join("anr-window.o");
    let cc = env::var_os("CC").unwrap_or_else(|| "cc".into());
    let pkg = Command::new("pkg-config")
        .args(["--cflags", "sdl3"])
        .output()
        .ok();
    let mut cmd = Command::new(cc);
    cmd.args(["-O2", "-std=c11", "-Wall", "-Wextra", "-Werror", "-c", source, "-o"]);
    cmd.arg(&object);
    if let Some(pkg) = pkg.filter(|p| p.status.success()) {
        for flag in String::from_utf8_lossy(&pkg.stdout).split_whitespace() {
            cmd.arg(flag);
        }
    }
    let status = cmd.status().expect("C compiler required to build anr-window");
    assert!(status.success(), "failed to compile host Wayland presenter");
    println!("cargo:rustc-link-arg={}", object.display());
    println!("cargo:rustc-link-lib=SDL3");
}
