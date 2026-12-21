use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=src/guest/bootstrap.c");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        let out = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("guest-bootstrap");
        let status = Command::new(env::var_os("CC").unwrap_or_else(|| "cc".into()))
            .args([
                "-static",
                "-O2",
                "-Wall",
                "-Werror",
                "src/guest/bootstrap.c",
                "-o",
            ])
            .arg(out)
            .status()
            .expect("compile static Android bootstrap");
        assert!(
            status.success(),
            "static libc and a C compiler are required"
        );
    }
}
