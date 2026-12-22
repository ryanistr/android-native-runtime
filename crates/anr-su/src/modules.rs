//! Guest-side Magisk-compatible module runtime.
//!
//! Invoked by Android init as `anr-modules post-fs-data` and `anr-modules service`.
//! The same binary is symlinked as `resetprop` and `magisk` inside the guest
//! `/data/adb/magisk/bin` helper directory. Module scripts run inside the ANR
//! Android guest as its root user; nothing here executes on the host.

use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const ADB: &str = "/data/adb";
const MAGISK_BIN: &str = "/data/adb/magisk/bin";
const LOG_PATH: &str = "/data/adb/anr-modules.log";
const ORDER_PATH: &str = "/data/adb/anr-modules.order";
const PFS_MARKER: &str = "/dev/anr-pfs-done";
const MAGISK_VERSION: &str = "27.0";
const MAGISK_VERSION_CODE: u32 = 27000;
const SCRIPT_TIMEOUT: Duration = Duration::from_secs(180);

fn log(message: &str) {
    let line = format!("[{}] {}\n", std::process::id(), message);
    let _ = OpenOptions::new()
        .create(true)
        .append(true)
        .open(LOG_PATH)
        .and_then(|mut file| file.write_all(line.as_bytes()));
}

fn getprop(name: &str) -> String {
    props::get(name)
}

fn api_level() -> u32 {
    getprop("ro.build.version.sdk")
        .trim()
        .parse()
        .unwrap_or(33)
}

fn abi_name() -> String {
    let abi = getprop("ro.product.cpu.abi");
    if abi.trim().is_empty() {
        "x86_64".to_string()
    } else {
        abi
    }
}

fn arch_name_from_abi(abi: &str) -> &str {
    match abi {
        "x86_64" => "x64",
        "x86" => "x86",
        "arm64-v8a" => "arm64",
        "armeabi-v7a" | "armeabi" => "arm",
        other => other,
    }
}

fn arch_name() -> String {
    arch_name_from_abi(&abi_name()).to_string()
}

fn write_script(path: &Path, body: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, body)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))
}

fn replace_symlink(link: &Path, target: &str) -> std::io::Result<()> {
    match fs::symlink_metadata(link) {
        Ok(meta) if meta.file_type().is_symlink() || meta.is_file() => fs::remove_file(link)?,
        Ok(meta) if meta.is_dir() => fs::remove_dir_all(link)?,
        Ok(_) => fs::remove_file(link)?,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(err),
    }
    symlink(target, link)
}

fn ensure_layout() -> std::io::Result<()> {
    for rel in [
        "magisk/bin",
        "modules",
        "modules_update",
        "post-fs-data.d",
        "post-mount.d",
        "service.d",
        "tricky_store",
    ] {
        fs::create_dir_all(Path::new(ADB).join(rel))?;
    }
    fs::create_dir_all("/data/local/tmp/anr-modules")?;

    let bin = Path::new(MAGISK_BIN);
    replace_symlink(&bin.join("resetprop"), "/system/bin/anr-modules")?;
    replace_symlink(&bin.join("magisk"), "/system/bin/anr-modules")?;

    // ReZygisk and other Zygisk hosts probe the conventional Magisk binary paths.
    for path in [
        "/sbin/magisk",
        "/sbin/magisk64",
        "/sbin/magisk32",
        "/system/bin/magisk",
        "/system/bin/magisk64",
        "/system/bin/magisk32",
        "/debug_ramdisk/magisk64",
    ] {
        let path = Path::new(path);
        if let Some(parent) = path.parent() {
            if parent.is_dir() && fs::symlink_metadata(path).is_err() {
                let _ = symlink("/system/bin/anr-modules", path);
            }
        }
    }

    write_script(
        &bin.join("busybox"),
        r#"#!/system/bin/sh
cmd=$1; shift
case "$cmd" in
  --install) exit 0 ;;
  ash|sh) exec /system/bin/sh "$@" ;;
  wget) exec /system/bin/toybox wget "$@" ;;
  *)
    if /system/bin/toybox "$cmd" "$@" 2>/dev/null; then exit 0; fi
    exec "/system/bin/$cmd" "$@"
    ;;
esac
"#,
    )?;
    write_script(
        &bin.join("chcon"),
        r#"#!/system/bin/sh
[ -d /sys/fs/selinux ] || exit 0
exec /system/bin/toybox chcon "$@"
"#,
    )?;
    write_script(
        &bin.join("su"),
        r#"#!/system/bin/sh
case "$1" in
  -c) shift; exec /system/bin/sh -c "$*" ;;
  -s) shift; shell=$1; shift; exec "$shell" "$@" ;;
  0|root) shift; exec "$@" ;;
  *) exec "$@" ;;
esac
"#,
    )?;
    Ok(())
}

fn module_order() -> Vec<String> {
    match fs::read_to_string(ORDER_PATH) {
        Ok(text) => text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_string)
            .collect(),
        Err(_) => {
            let mut ids = Vec::new();
            if let Ok(entries) = fs::read_dir(Path::new(ADB).join("modules")) {
                for entry in entries.flatten() {
                    if entry.path().is_dir() {
                        if let Some(name) = entry.file_name().to_str() {
                            ids.push(name.to_string());
                        }
                    }
                }
            }
            ids.sort();
            ids
        }
    }
}

fn script_env(module: &Path) -> Vec<(String, String)> {
    let tmp = Path::new("/data/local/tmp/anr-modules").join(
        module
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("module"),
    );
    let _ = fs::create_dir_all(&tmp);
    vec![
        (
            "PATH".into(),
            format!("{MAGISK_BIN}:/system/bin:/system/xbin:/vendor/bin:/product/bin"),
        ),
        ("MAGISK_VER".into(), MAGISK_VERSION.into()),
        ("MAGISK_VER_CODE".into(), MAGISK_VERSION_CODE.to_string()),
        ("BOOTMODE".into(), "true".into()),
        ("MODPATH".into(), module.display().to_string()),
        ("MODDIR".into(), module.display().to_string()),
        ("TMPDIR".into(), tmp.display().to_string()),
        ("ARCH".into(), arch_name()),
        ("IS64BIT".into(), "true".into()),
        ("API".into(), api_level().to_string()),
        ("ABI".into(), abi_name()),
        ("KSU".into(), "false".into()),
        ("APATCH".into(), "false".into()),
    ]
}

fn spawn_script(script: &Path, module: &Path, detached: bool) -> std::io::Result<u32> {
    let log_file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(LOG_PATH)?;
    let stderr = log_file.try_clone()?;
    let mut cmd = Command::new("/system/bin/sh");
    cmd.arg(script)
        .current_dir(module)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log_file))
        .stderr(Stdio::from(stderr));
    for (key, value) in script_env(module) {
        cmd.env(key, value);
    }
    cmd.process_group(0);
    let child = cmd.spawn()?;
    let pid = child.id();
    log(&format!("started {} (pid {pid}, detached={detached})", script.display()));
    if detached {
        std::mem::forget(child);
    } else {
        let mut child = child;
        let deadline = Instant::now() + SCRIPT_TIMEOUT;
        loop {
            match child.try_wait()? {
                Some(status) => {
                    log(&format!("finished {} ({status})", script.display()));
                    break;
                }
                None if Instant::now() >= deadline => {
                    unsafe {
                        libc::kill(-(pid as i32), libc::SIGKILL);
                    }
                    let _ = child.wait();
                    log(&format!("timed out {}", script.display()));
                    break;
                }
                None => thread::sleep(Duration::from_millis(50)),
            }
        }
    }
    Ok(pid)
}

fn run_directory_scripts(dir: &Path, detached: bool) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut scripts: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .collect();
    scripts.sort();
    for script in scripts {
        if let Err(err) = spawn_script(&script, dir, detached) {
            log(&format!("failed to start {}: {err}", script.display()));
        }
    }
}

fn run_module_scripts(stage: &str, detached: bool) {
    for id in module_order() {
        let module = Path::new(ADB).join("modules").join(&id);
        if !module.is_dir()
            || module.join("disable").exists()
            || module.join("remove").exists()
        {
            continue;
        }
        let script = module.join(format!("{stage}.sh"));
        if script.is_file() {
            if let Err(err) = spawn_script(&script, &module, detached) {
                log(&format!("failed to start {}: {err}", script.display()));
            }
        }
    }
}

fn apply_system_props() {
    for id in module_order() {
        let module = Path::new(ADB).join("modules").join(&id);
        if !module.is_dir()
            || module.join("disable").exists()
            || module.join("remove").exists()
        {
            continue;
        }
        let prop = module.join("system.prop");
        let Ok(text) = fs::read_to_string(&prop) else {
            continue;
        };
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some((key, value)) = line.split_once('=') {
                let key = key.trim();
                let value = value.trim();
                if !key.is_empty() {
                    if let Err(err) = set_property(key, value) {
                        log(&format!("system.prop {key} failed: {err}"));
                    }
                }
            }
        }
    }
}

fn run_stage(stage: &str) {
    if let Err(err) = ensure_layout() {
        log(&format!("layout setup failed: {err}"));
    }
    log(&format!("stage {stage} starting"));
    let detached = stage != "post-fs-data";
    let dir_name = if stage == "post-fs-data" {
        "post-fs-data.d"
    } else {
        "service.d"
    };
    run_directory_scripts(&Path::new(ADB).join(dir_name), detached);
    run_module_scripts(stage, detached);
    if stage == "post-fs-data" {
        apply_system_props();
        let _ = fs::write(PFS_MARKER, b"done\n");
        log("stage post-fs-data complete");
    } else {
        log("stage service dispatched");
    }
}

fn wait_forever() -> ! {
    loop {
        thread::sleep(Duration::from_secs(3600));
    }
}

/// Entry point for `anr-modules`, `resetprop` and `magisk` invocations.
pub fn main_entry() -> i32 {
    let argv0 = std::env::args_os()
        .next()
        .unwrap_or_else(|| OsString::from("anr-modules"));
    let name = Path::new(&argv0)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("anr-modules")
        .to_string();
    let args: Vec<String> = std::env::args().skip(1).collect();

    match name.as_str() {
        "resetprop" => resetprop_main(&args),
        "magisk" | "magisk64" | "magisk32" | "magiskinit" => magisk_main(&args),
        _ => match args.first().map(String::as_str) {
            Some("post-fs-data") => {
                run_stage("post-fs-data");
                wait_forever()
            }
            Some("service") => {
                run_stage("service");
                wait_forever()
            }
            Some("resetprop") => resetprop_main(&args[1..]),
            _ => {
                eprintln!("usage: anr-modules post-fs-data|service");
                2
            }
        },
    }
}

fn magisk_main(args: &[String]) -> i32 {
    match args.first().map(String::as_str) {
        Some("--path") => println!("/data/adb/magisk"),
        Some("--version") => println!("{MAGISK_VERSION}:MAGISK"),
        Some("-v") => println!("{MAGISK_VERSION}"),
        Some("-V") => println!("{MAGISK_VERSION_CODE}"),
        Some("--denylist") => {
            let action = args.get(1).map(String::as_str).unwrap_or("");
            let mut list = fs::read_to_string("/data/adb/magisk/denylist.txt").unwrap_or_default();
            match action {
                "add" => {
                    if let Some(pkg) = args.get(2) {
                        if !list.lines().any(|line| line == pkg) {
                            list.push_str(pkg);
                            list.push('\n');
                            let _ = fs::write("/data/adb/magisk/denylist.txt", &list);
                        }
                    }
                }
                "rm" => {
                    if let Some(pkg) = args.get(2) {
                        let filtered: String = list
                            .lines()
                            .filter(|line| line != pkg)
                            .map(|line| format!("{line}\n"))
                            .collect();
                        let _ = fs::write("/data/adb/magisk/denylist.txt", filtered);
                    }
                }
                "ls" => print!("{list}"),
                _ => {}
            }
        }
        _ => {}
    }
    0
}

fn resetprop_main(args: &[String]) -> i32 {
    let mut delete = false;
    let mut positional: Vec<&str> = Vec::new();
    for arg in args {
        match arg.as_str() {
            "--delete" => delete = true,
            "-n" | "-p" | "--persist" => {}
            "-Z" => {
                println!("u:object_r:default_prop:s0");
                return 0;
            }
            other if other.starts_with('-') => {}
            other => positional.push(other),
        }
    }
    if positional.is_empty() {
        return list_properties();
    }
    let name = positional[0];
    if positional.len() == 1 && !delete {
        println!("{}", getprop(name));
        return 0;
    }
    let value = if delete {
        String::new()
    } else {
        positional[1..].join(" ")
    };
    match set_property(name, &value) {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("resetprop: {name}: {err}");
            1
        }
    }
}

fn list_properties() -> i32 {
    #[cfg(target_os = "android")]
    {
        let output = Command::new("/system/bin/getprop").output();
        if let Ok(output) = output {
            for line in String::from_utf8_lossy(&output.stdout).lines() {
                let line = line.trim();
                if let Some(rest) = line.strip_prefix('[') {
                    if let Some((key, value)) = rest.split_once("]: [") {
                        let value = value.strip_suffix(']').unwrap_or(value);
                        println!("{key}={value}");
                        continue;
                    }
                }
                println!("{line}");
            }
        }
        0
    }
    #[cfg(not(target_os = "android"))]
    {
        let output = Command::new("getprop").output();
        if let Ok(output) = output {
            print!("{}", String::from_utf8_lossy(&output.stdout));
        }
        0
    }
}

fn set_property(name: &str, value: &str) -> Result<(), String> {
    if props::set(name, value) {
        return Ok(());
    }
    #[cfg(target_os = "android")]
    {
        if patch_property_file(name, value) {
            return Ok(());
        }
    }
    Err("property service rejected the update and no property area was patchable".into())
}

#[cfg(target_os = "android")]
fn patch_property_file(name: &str, value: &str) -> bool {
    use std::io::{Read, Seek, SeekFrom};

    let base = Path::new("/dev/__properties__");
    let mut files = Vec::new();
    if base.is_dir() {
        if let Ok(entries) = fs::read_dir(base) {
            for entry in entries.flatten() {
                if entry.path().is_file() {
                    files.push(entry.path());
                }
            }
        }
    } else if base.is_file() {
        files.push(base.to_path_buf());
    }
    let needle = format!("\0{name}\0");
    for file in files {
        let Ok(mut handle) = OpenOptions::new().read(true).write(true).open(&file) else {
            continue;
        };
        let Ok(len) = handle.metadata().map(|meta| meta.len()) else {
            continue;
        };
        if len > 64 * 1024 * 1024 {
            continue;
        }
        let mut bytes = Vec::with_capacity(len as usize);
        if handle.read_to_end(&mut bytes).is_err() {
            continue;
        }
        let Some(pos) = find_bytes(&bytes, needle.as_bytes()) else {
            continue;
        };
        let name_off = pos + 1;
        if name_off < 96 {
            continue;
        }
        let info_off = name_off - 96;
        let value_off = info_off + 4;
        let mut padded = [0u8; 92];
        let raw = value.as_bytes();
        let take = raw.len().min(91);
        padded[..take].copy_from_slice(&raw[..take]);
        let ok = handle
            .seek(SeekFrom::Start(info_off as u64))
            .and_then(|_| handle.write_all(&[0u8; 4]))
            .and_then(|_| handle.seek(SeekFrom::Start(value_off as u64)))
            .and_then(|_| handle.write_all(&padded));
        if ok.is_ok() {
            log(&format!("patched property area {name} in {}", file.display()));
            return true;
        }
    }
    false
}

#[cfg(target_os = "android")]
fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

#[cfg(target_os = "android")]
mod props {
    use std::ffi::CString;
    use std::os::raw::{c_char, c_int};

    extern "C" {
        fn __system_property_get(name: *const c_char, value: *mut c_char) -> c_int;
        fn __system_property_set(name: *const c_char, value: *const c_char) -> c_int;
    }

    pub fn get(name: &str) -> String {
        let Ok(name) = CString::new(name) else {
            return String::new();
        };
        let mut value = [0i8; 92];
        let len = unsafe { __system_property_get(name.as_ptr(), value.as_mut_ptr()) };
        if len <= 0 {
            return String::new();
        }
        let bytes: Vec<u8> = value[..len as usize].iter().map(|&b| b as u8).collect();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    pub fn set(name: &str, value: &str) -> bool {
        let (Ok(name), Ok(value)) = (CString::new(name), CString::new(value)) else {
            return false;
        };
        unsafe { __system_property_set(name.as_ptr(), value.as_ptr()) == 0 }
    }
}

#[cfg(not(target_os = "android"))]
mod props {
    use std::process::Command;

    pub fn get(name: &str) -> String {
        Command::new("getprop")
            .arg(name)
            .output()
            .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
            .unwrap_or_default()
    }

    pub fn set(name: &str, value: &str) -> bool {
        Command::new("setprop")
            .arg(name)
            .arg(value)
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn property_lines_skip_comments_and_blank_values() {
        let text = "ro.demo=1\n# comment\nro.other = two \n";
        let mut parsed = Vec::new();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some((key, value)) = line.split_once('=') {
                parsed.push((key.trim().to_string(), value.trim().to_string()));
            }
        }
        assert_eq!(parsed, vec![
            ("ro.demo".to_string(), "1".to_string()),
            ("ro.other".to_string(), "two".to_string()),
        ]);
        assert_eq!(arch_name_from_abi("x86_64"), "x64");
        assert_eq!(arch_name_from_abi("arm64-v8a"), "arm64");
    }
}
