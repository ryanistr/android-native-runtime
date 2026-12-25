//! One supervised Android namespace tree per storage root.
use crate::container_exec::AndroidBootProps;
use serde::{Deserialize, Serialize};
use std::os::unix::fs::MetadataExt;
use std::{
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    os::unix::{
        fs::{FileTypeExt, OpenOptionsExt, PermissionsExt},
        net::{UnixListener, UnixStream},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread::{self, sleep},
    time::{Duration, Instant},
};

pub mod display;
mod session;
mod wayland_proxy;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provision {
    pub system: PathBuf,
    pub vendor: PathBuf,
    pub subuid: u32,
    pub subgid: u32,
}

/// One game's host storage folder, bound into the guest after Android boots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PerAppStorage {
    pub package: String,
    pub source: PathBuf,
    /// App-private `/data/data/<pkg>` instead of external `Android/data` + `obb`.
    pub internal: bool,
}

/// Tab-separated kind/package/source lines consumed by `mount.sh`.
pub fn storage_env(storage: &[PerAppStorage]) -> String {
    storage
        .iter()
        .map(|item| {
            format!(
                "{}\t{}\t{}",
                if item.internal { "internal" } else { "external" },
                item.package,
                item.source.display()
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

impl Provision {
    pub fn validate(&self, generation: &Path) -> io::Result<()> {
        let mounts = fs::read_to_string("/proc/self/mountinfo")?;
        for (path, name) in [(&self.system, "system.img"), (&self.vendor, "vendor.img")] {
            let text = path
                .to_str()
                .ok_or_else(|| io::Error::other("invalid mount path"))?;
            if path.canonicalize()? != *path || text.contains([':', ',', '\\', ' ', '\n', '\t']) {
                return Err(io::Error::other(
                    "expected absolute canonical mount path without overlay separators",
                ));
            }
            let entry = mounts
                .lines()
                .find(|line| line.split_whitespace().nth(4) == Some(text))
                .ok_or_else(|| io::Error::other(format!("{name}: no prepared mount")))?;
            let (left, right) = entry
                .split_once(" - ")
                .ok_or_else(|| io::Error::other("invalid mountinfo"))?;
            let fields: Vec<_> = left.split_whitespace().collect();
            let source = right.split_whitespace().nth(1).unwrap_or_default();
            if fields.get(3) != Some(&"/")
                || !fields.get(5).is_some_and(|opts| {
                    ["ro", "nosuid", "nodev", "idmapped"]
                        .iter()
                        .all(|required| opts.split(',').any(|o| o == *required))
                })
                || !source
                    .strip_prefix("/dev/loop")
                    .is_some_and(|s| s.parse::<u32>().is_ok())
                || mounts.lines().any(|line| {
                    line.split_whitespace()
                        .nth(4)
                        .is_some_and(|s| s.starts_with(&format!("{text}/")))
                })
            {
                return Err(io::Error::other(format!(
                    "{name}: expected a read-only loop root without submounts"
                )));
            }
            let base = Path::new("/sys/class/block")
                .join(&source[5..])
                .join("loop");
            let backing = fs::read_to_string(base.join("backing_file"))?;
            let actual = fs::metadata(backing.trim_end())?;
            let expected = generation.join(name).symlink_metadata()?;
            if !expected.is_file()
                || actual.dev() != expected.dev()
                || actual.ino() != expected.ino()
                || fs::read_to_string(base.join("offset"))?.trim() != "0"
            {
                return Err(io::Error::other(format!(
                    "{name}: mounted image differs from active generation"
                )));
            }
        }
        let build = fs::read_to_string(self.system.join("system/build.prop"))?;
        if !build.lines().any(|line| line == "ro.anr.headless=1")
            || ![
                "system/bin/anr-root",
                "system/etc/init/anr-root.rc",
                "system/lib64/libndk_translation.so",
            ]
            .iter()
            .all(|p| {
                self.system
                    .join(p)
                    .symlink_metadata()
                    .is_ok_and(|m| m.is_file())
            })
        {
            return Err(io::Error::other(
                "requires a headless ANR image with embedded root infrastructure and native bridge",
            ));
        }
        Ok(())
    }
}

/// How long a boot may take before the supervisor gives up. Module-heavy or
/// GApps images on a cold cache can need several minutes.
pub const READY_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Serialize, Deserialize, Debug)]
pub struct Status {
    pub module_ids: Vec<String>,
    pub generation: String,
    pub profile: String,
    pub rooted: bool,
    pub init_pid: u32,
    pub ready: bool,
    pub network_validated: bool,
    pub window_open: bool,
}

/// Enabled modules staged into the guest, with overlay lower layers in
/// highest-priority-first order. `modules` is in dependency order.
#[derive(Debug, Clone, Default)]
pub struct GuestModules {
    pub modules: Vec<(String, PathBuf)>,
    pub system_lowers: Vec<PathBuf>,
    pub vendor_lowers: Vec<PathBuf>,
}

impl GuestModules {
    pub fn from_ordered(modules: Vec<(String, PathBuf)>) -> io::Result<Self> {
        let mut system_lowers = Vec::new();
        let mut vendor_lowers = Vec::new();
        for (id, dir) in modules.iter().rev() {
            if id.contains(['/', '\\', '\n', ':']) || id.is_empty() {
                return Err(io::Error::other("invalid module id for guest staging"));
            }
            let text = dir.to_string_lossy();
            if text.contains([':', '\n']) {
                return Err(io::Error::other(
                    "module path contains an overlay separator",
                ));
            }
            if dir.join("system").is_dir() {
                system_lowers.push(dir.clone());
            }
            if dir.join("vendor").is_dir() {
                vendor_lowers.push(dir.join("vendor"));
            }
        }
        Ok(Self {
            modules,
            system_lowers,
            vendor_lowers,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.modules.is_empty()
    }
}

fn copy_module_tree(src: &Path, dst: &Path) -> io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        let meta = fs::symlink_metadata(&from)?;
        if meta.file_type().is_symlink() {
            let target = fs::read_link(&from)?;
            let _ = fs::remove_file(&to);
            std::os::unix::fs::symlink(target, &to)?;
        } else if meta.is_dir() {
            copy_module_tree(&from, &to)?;
        } else if meta.is_file() {
            fs::copy(&from, &to)?;
            fs::set_permissions(&to, fs::Permissions::from_mode(meta.permissions().mode()))?;
        }
    }
    fs::set_permissions(dst, fs::Permissions::from_mode(0o755))
}

/// Restricts this process (and everything it spawns) to the first `cores` CPUs.
fn pin_to_cores(cores: u32) -> io::Result<()> {
    let cores = cores.clamp(1, libc::CPU_SETSIZE as u32);
    // SAFETY: cpu_set_t is plain POD; the mask covers exactly `cores` bits.
    unsafe {
        let mut set: libc::cpu_set_t = std::mem::zeroed();
        for cpu in 0..cores {
            libc::CPU_SET(cpu as usize, &mut set);
        }
        if libc::sched_setaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &set) != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

pub fn namespace_args(uid: u32, gid: u32, subuid: u32, subgid: u32) -> io::Result<Vec<String>> {
    let last = subuid
        .checked_add(65535)
        .ok_or_else(|| io::Error::other("invalid subordinate UID range"))?;
    if uid == 0 || gid == 0 || subuid <= uid || subgid <= gid || subgid.checked_add(65535).is_none()
    {
        return Err(io::Error::other(
            "expected unprivileged, disjoint subordinate ranges",
        ));
    }
    let mut args = vec!["--user".to_string()];
    // netd installs inclusive 0..INT_MAX policy routes, even on single-user Android.
    // Android's isolated processes use uid/gid 90000..99999; the 65536 subordinate
    // ids are fully consumed, so the unused tail 65435..65534 is traded for 99000..99099.
    for (flag, map) in [
        ("--map-users", format!("0:{uid}:1")),
        ("--map-users", format!("1:{}:65434", subuid + 1)),
        ("--map-users", format!("99000:{}:100", subuid + 65435)),
        ("--map-users", format!("65535:{subuid}:1")),
        ("--map-users", format!("2147483647:{last}:1")),
        ("--map-groups", format!("0:{gid}:1")),
        ("--map-groups", format!("1:{}:65434", subgid + 1)),
        ("--map-groups", format!("99000:{}:100", subgid + 65435)),
        ("--map-groups", format!("65535:{subgid}:1")),
    ] {
        args.extend([flag.into(), map]);
    }
    args.extend(
        [
            "--setuid",
            "0",
            "--setgid",
            "0",
            "--mount",
            "--pid",
            "--ipc",
            "--uts",
            "--net",
            "--fork",
            "--kill-child",
        ]
        .map(String::from),
    );
    Ok(args)
}

pub fn request(runtime: &Path, stop: bool) -> io::Result<Option<Status>> {
    let mut stream = match UnixStream::connect(runtime.join("guest.sock")) {
        Ok(s) => s,
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            return Ok(None)
        }
        Err(e) => return Err(e),
    };
    stream.set_read_timeout(Some(Duration::from_secs(15)))?;
    stream.write_all(if stop { b"stop\n" } else { b"status\n" })?;
    stream.shutdown(std::net::Shutdown::Write)?;
    let mut bytes = Vec::new();
    stream.take(4096).read_to_end(&mut bytes)?;
    Ok(Some(serde_json::from_slice(&bytes)?))
}

struct Owned(Child);
impl Drop for Owned {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn init_pid(parent: &mut Child) -> io::Result<u32> {
    let pid = parent.id();
    let until = Instant::now() + Duration::from_secs(10);
    while parent.try_wait()?.is_none() && Instant::now() < until {
        let children = fs::read_to_string(format!("/proc/{pid}/task/{pid}/children"))?;
        for child in children
            .split_whitespace()
            .filter_map(|s| s.parse::<u32>().ok())
        {
            let proc = PathBuf::from(format!("/proc/{child}"));
            if fs::read(proc.join("cmdline"))
                .is_ok_and(|cmd| cmd.starts_with(b"/system/bin/init\0second_stage\0"))
            {
                for ns in ["net", "user", "mnt", "pid"] {
                    if fs::read_link(proc.join("ns").join(ns))?
                        == fs::read_link(Path::new("/proc/self/ns").join(ns))?
                    {
                        return Err(io::Error::other("Android namespace isolation failed"));
                    }
                }
                return Ok(child);
            }
        }
        sleep(Duration::from_millis(50));
    }
    Err(io::Error::other("Android init did not start"))
}

fn network(pid: u32) -> io::Result<Owned> {
    let target = pid.to_string();
    let mut slirp = Owned(
        Command::new("slirp4netns")
            .arg("--disable-host-loopback")
            .arg(format!("--userns-path=/proc/{pid}/ns/user"))
            .args([&target, "eth0"])
            .spawn()?,
    );
    for _ in 0..50 {
        if slirp.0.try_wait()?.is_some() {
            break;
        }
        if Command::new("nsenter")
            .args([
                "-t", &target, "-U", "-n", "--", "ip", "link", "set", "eth0", "up",
            ])
            .stderr(Stdio::null())
            .status()?
            .success()
        {
            return Ok(slirp);
        }
        sleep(Duration::from_millis(100));
    }
    Err(io::Error::other("could not bring up isolated eth0"))
}

/// Re-binds each staged game folder onto the path apps see through vold's FUSE
/// view. vold mounts and remounts that view during boot, so retry for a while
/// instead of assuming the first attempt sticks.
fn apply_storage(init: u32, storage: &[PerAppStorage]) {
    let script = "mkdir -p \"$1\" && \
        [ \"$(stat -c %d:%i \"$1\")\" = \"$(stat -c %d:%i \"$2\")\" ] || \
        { mount --bind \"$2\" \"$1\" && \
          [ \"$(stat -c %d:%i \"$1\")\" = \"$(stat -c %d:%i \"$2\")\" ]; }";
    let bind = |target: &str, source: &str| {
        Command::new("timeout")
            .args(["10", "nsenter"])
            .args([
                "-t",
                &init.to_string(),
                "-U",
                "-m",
                "-p",
                "-n",
                "-i",
                "-u",
                "--root",
                "--wd=/",
                "--",
                "/system/bin/sh",
                "-c",
                script,
                "anr-storage",
                target,
                source,
            ])
            .status()
            .is_ok_and(|status| status.success())
    };
    let targets: Vec<(String, String)> = storage
        .iter()
        .flat_map(|item| {
            if item.internal {
                return vec![(
                    format!("/data/data/{}", item.package),
                    format!("/data/.anr-game-storage/{}", item.package),
                )];
            }
            ["data", "obb"]
                .into_iter()
                .map(|kind| {
                    (
                        format!("/mnt/user/0/emulated/0/Android/{kind}/{}", item.package),
                        format!("/data/media/0/Android/{kind}/{}", item.package),
                    )
                })
                .collect()
        })
        .collect();
    let mut bound = vec![false; targets.len()];
    let mut reported = false;
    // vold can remount the FUSE view at any point, so keep the binds alive for
    // the lifetime of this guest instead of assuming one attempt sticks.
    loop {
        for (index, (target, source)) in targets.iter().enumerate() {
            bound[index] = bind(target, source);
        }
        let all = bound.iter().all(|ok| *ok);
        if all && !reported {
            for (target, source) in &targets {
                eprintln!("storage bind: {target} -> {source}");
            }
            reported = true;
        } else if !all {
            reported = false;
        }
        thread::sleep(Duration::from_secs(if all { 30 } else { 5 }));
    }
}

fn probe(runtime: &Path, state: &mut Status) -> io::Result<()> {
    let output_path = runtime.join("probe.out");
    let output_file = fs::File::create(&output_path)?;
    let result = Command::new("timeout")
        .args([
            "-k",
            "1",
            "5",
            "nsenter",
            "-t",
            &state.init_pid.to_string(),
            "-U",
            "-m",
            "-p",
            "-n",
            "-i",
            "-u",
            "--root",
            "--wd=/",
            "--",
            "/system/bin/sh",
            "-c",
            r#"export PATH=/system/bin:/vendor/bin
        [ "$(getprop sys.boot_completed)" = 1 ] || exit 1
        pidof system_server >/dev/null && pidof surfaceflinger >/dev/null || exit 1
        for svc in activity package netd connectivity; do
            service check "$svc" | grep -q ': found' || exit 1
        done
        [ "$(getprop ro.dalvik.vm.native.bridge)" = libndk_translation.so ] || exit 1
        getprop ro.product.cpu.abilist64 | grep -qw arm64-v8a || exit 1
        [ "$(getprop ro.anr.headless)" = 1 ] || exit 1
        getprop init.svc.anr-root
        getprop anr.open_windows
        dumpsys connectivity | grep 'Ethernet CONNECTED' | grep -q IS_VALIDATED && echo validated
        exit 0"#,
        ])
        .stdout(Stdio::from(output_file))
        .stderr(Stdio::null())
        .status()?;
    let out = fs::read_to_string(&output_path).unwrap_or_default();
    let _ = fs::remove_file(&output_path);
    let mut lines = out.lines();
    let service = lines.next();
    let broker = service == Some("running");
    if broker && !state.rooted {
        return Err(io::Error::other("unexpected active root broker"));
    }
    state.ready = result.success()
        && if state.rooted {
            broker
        } else {
            service == Some("stopped") || service.is_none()
        };
    if state.ready && !state.module_ids.is_empty() {
        let result = Command::new("timeout")
            .args([
                "-k",
                "1",
                "5",
                "nsenter",
                "-t",
                &state.init_pid.to_string(),
                "-U",
                "-m",
                "-p",
                "-n",
                "-i",
                "-u",
                "--root",
                "--wd=/",
                "--",
                "/system/bin/sh",
                "-c",
                &{
                    let mut script = String::from("export PATH=/system/bin:/vendor/bin\n");
                    for id in &state.module_ids {
                        script.push_str(&format!(
                            "test -f /data/adb/modules/{id}/module.prop || exit 1\n"
                        ));
                    }
                    script.push_str("test -f /dev/anr-pfs-done || exit 1\nexit 0");
                    script
                },
            ])
            .output()?;
        state.ready = result.status.success();
    }
    state.window_open = lines
        .next()
        .and_then(|s| s.parse::<u32>().ok())
        .is_some_and(|n| n > 0);
    state.network_validated = lines.next() == Some("validated");
    Ok(())
}

pub fn supervise(
    runtime: &Path,
    profile_dir: &Path,
    profile: &str,
    rooted: bool,
    config: Provision,
    generation: String,
    modules: GuestModules,
    storage: &[PerAppStorage],
    cpu_cores: Option<u32>,
) -> io::Result<()> {
    if !rooted && !modules.is_empty() {
        return Err(io::Error::other("unrooted guest cannot mount modules"));
    }
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .custom_flags(libc::O_NOFOLLOW)
        .open(runtime.join("guest.lock"))?;
    lock.try_lock()
        .map_err(|_| io::Error::other("Android supervisor already running"))?;
    let socket = runtime.join("guest.sock");
    if socket.try_exists()? {
        fs::remove_file(&socket)?;
    }
    let listener = UnixListener::bind(&socket)?;
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    let stage = runtime.join("guest-stage");
    if stage
        .as_os_str()
        .as_encoded_bytes()
        .iter()
        .any(|c| b":,\\\n".contains(c))
    {
        return Err(io::Error::other("unsafe overlay staging path"));
    }
    let data = profile_dir.join(if rooted {
        "android-rooted"
    } else {
        "android-unrooted"
    });
    for path in [&stage, &data] {
        fs::create_dir_all(path)?;
        if path.canonicalize()? != *path {
            return Err(io::Error::other("noncanonical guest directory"));
        }
    }
    // Stage enabled modules into the guest /data tree and record boot order.
    let modules_dir = data.join("adb/modules");
    fs::create_dir_all(&modules_dir)?;
    fs::create_dir_all(data.join("adb/modules_update"))?;
    for (id, dir) in &modules.modules {
        let dest = modules_dir.join(id);
        if dest.exists() {
            fs::remove_dir_all(&dest)?;
        }
        copy_module_tree(dir, &dest)?;
    }
    let order: String = modules
        .modules
        .iter()
        .map(|(id, _)| format!("{id}\n"))
        .collect();
    fs::write(data.join("adb/anr-modules.order"), order)?;

    let wayland = PathBuf::from(
        std::env::var_os("XDG_RUNTIME_DIR")
            .ok_or_else(|| io::Error::other("missing XDG_RUNTIME_DIR"))?,
    )
    .join(std::env::var_os("WAYLAND_DISPLAY").unwrap_or_else(|| "wayland-0".into()));
    if !wayland.metadata()?.file_type().is_socket() {
        return Err(io::Error::other("missing Wayland socket"));
    }
    let display = wayland_proxy::WaylandProxy::start(&wayland, runtime)?;
    let display_jar = display::write_display_jar(runtime)?;
    let displays = runtime.join("displays");
    match fs::symlink_metadata(&displays) {
        Ok(meta) if meta.file_type().is_dir() => fs::remove_dir_all(&displays)?,
        Ok(_) => return Err(io::Error::other("invalid display session directory")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    fs::create_dir(&displays)?;
    fs::set_permissions(&displays, fs::Permissions::from_mode(0o700))?;
    let bootstrap = runtime.join("guest-bootstrap");
    let tmp = runtime.join("guest-bootstrap.tmp");
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o700)
        .open(&tmp)?;
    file.write_all(include_bytes!(concat!(env!("OUT_DIR"), "/guest-bootstrap")))?;
    drop(file);
    fs::rename(tmp, &bootstrap)?;
    let mut props = AndroidBootProps::default_amd_mesa_radeon().render();
    props.push_str(if rooted {
        "ro.anr.root.enabled=1\n"
    } else {
        "ro.anr.root.enabled=0\n"
    });
    if rooted {
        // Baseline values so integrity modules can see and normalize them.
        props.push_str(
            "ro.boot.verifiedbootstate=green\n\
             ro.boot.flash.locked=1\n\
             ro.boot.vbmeta.device_state=locked\n\
             ro.boot.veritymode=enforcing\n\
             ro.boot.warranty_bit=0\n\
             ro.warranty_bit=0\n\
             ro.vendor.boot.warranty_bit=0\n\
             ro.secureboot.lockstate=locked\n\
             vendor.boot.verifiedbootstate=green\n",
        );
    }
    // SAFETY: these calls only read process credentials.
    let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
    let mut command = Command::new("/usr/bin/unshare");
    command
            .args(namespace_args(uid, gid, config.subuid, config.subgid)?)
            .args(["/bin/sh", "-ec", include_str!("mount.sh"), "anr-mount"])
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("stage", stage)
            .env("data", data)
            .env("system", config.system)
            .env("vendor", config.vendor)
            .env("display", display.path())
            .env("rootsvc_socket", runtime.join("rootsvc.sock"))
            .env("display_jar", display_jar)
            .env("bootstrap", bootstrap)
            .env("props", props)
            .env("storage_mounts", storage_env(storage))
            .env(
                "module_system_lowers",
                modules
                    .system_lowers
                    .iter()
                    .map(|path| path.to_string_lossy())
                    .collect::<Vec<_>>()
                    .join(":"),
            )
            .env(
                "module_vendor_lowers",
                modules
                    .vendor_lowers
                    .iter()
                    .map(|path| path.to_string_lossy())
                    .collect::<Vec<_>>()
                    .join(":"),
            )
            .env(
                "module_dirs",
                modules
                    .modules
                    .iter()
                    .map(|(_, path)| path.to_string_lossy())
                    .collect::<Vec<_>>()
                    .join(":"),
            )
            .stdin(Stdio::null());
    if let Some(cores) = cpu_cores {
        // SAFETY: the closure only sets this child's CPU affinity before exec.
        unsafe {
            command.pre_exec(move || pin_to_cores(cores));
        }
    }
    let mut guest = Owned(command.spawn()?);
    let pid = init_pid(&mut guest.0)?;
    let mut slirp = network(pid)?;
    let shared = std::sync::Arc::new(session::Shared::new(pid, runtime.to_path_buf(), rooted));
    if !storage.is_empty() {
        let storage = storage.to_vec();
        thread::spawn(move || apply_storage(pid, &storage));
    }
    let mut state = Status {
        module_ids: modules.modules.iter().map(|(id, _)| id.clone()).collect(),
        generation,
        profile: profile.into(),
        rooted,
        init_pid: pid,
        ready: false,
        network_validated: false,
        window_open: false,
    };
    let deadline = Instant::now() + READY_TIMEOUT;
    let mut started = false;
    let mut next_probe = Instant::now();
    loop {
        if guest.0.try_wait()?.is_some() || slirp.0.try_wait()?.is_some() {
            shared.cancel_all();
            wait_idle(&shared, Duration::from_secs(2));
            return Err(io::Error::other("Android init or slirp exited"));
        }
        if !started && Instant::now() > deadline {
            shared.cancel_all();
            wait_idle(&shared, Duration::from_secs(2));
            return Err(io::Error::other("Android readiness timeout"));
        }
        if !started && Instant::now() >= next_probe {
            probe(runtime, &mut state)?;
            state.window_open |= shared.has_active_sessions();
            started = state.ready;
            next_probe = Instant::now() + Duration::from_secs(2);
        }
        match listener.accept() {
            Ok((mut client, _)) => {
                client.set_read_timeout(Some(Duration::from_secs(1)))?;
                client.set_write_timeout(Some(Duration::from_secs(10)))?;
                let mut bytes = Vec::new();
                if (&mut client).take(64 * 1024 + 1).read_to_end(&mut bytes).is_err()
                    || bytes.is_empty()
                    || bytes.len() > 64 * 1024
                {
                    continue;
                }
                let Ok(cmd) = String::from_utf8(bytes) else {
                    continue;
                };
                if cmd.trim_start().starts_with('{') {
                    let shared = shared.clone();
                    thread::spawn(move || {
                        let response = session::handle_request(&shared, cmd.trim());
                        let _ = serde_json::to_writer(&mut client, &response);
                        let _ = client.flush();
                    });
                    continue;
                }
                match cmd.as_str() {
                    "stop\n" => {
                        shared.shutdown.store(true, std::sync::atomic::Ordering::SeqCst);
                        shared.cancel_all();
                        wait_idle(&shared, Duration::from_secs(6));
                        drop(slirp);
                        drop(guest);
                        let _ = fs::remove_file(&socket);
                        let _ = fs::remove_dir_all(&displays);
                        state.ready = false;
                        state.window_open = false;
                        drop(lock);
                        let _ = serde_json::to_writer(client, &state);
                        return Ok(());
                    }
                    "status\n" => {
                        probe(runtime, &mut state)?;
                        state.window_open |= shared.has_active_sessions();
                        started |= state.ready;
                        let _ = serde_json::to_writer(client, &state);
                    }
                    _ => {}
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => sleep(Duration::from_millis(100)),
            Err(e) => {
                shared.cancel_all();
                wait_idle(&shared, Duration::from_secs(2));
                return Err(e);
            }
        }
    }
}

fn wait_idle(shared: &session::Shared, limit: Duration) {
    let until = Instant::now() + limit;
    while !shared.idle() && Instant::now() < until {
        sleep(Duration::from_millis(25));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_env_lists_package_and_source() {
        let storage = [PerAppStorage {
            package: "com.example.game".into(),
            source: PathBuf::from("/mnt/mainline/games/Example"),
            internal: false,
        }];
        assert_eq!(
            storage_env(&storage),
            "external\tcom.example.game\t/mnt/mainline/games/Example"
        );
        let internal = [PerAppStorage {
            package: "com.example.game".into(),
            source: PathBuf::from("/mnt/mainline/games/Example"),
            internal: true,
        }];
        assert!(storage_env(&internal).starts_with("internal\t"));
        assert_eq!(storage_env(&[]), "");
    }

    #[test]
    fn child_process_inherits_pinned_cores() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "grep Cpus_allowed_list /proc/self/status"]);
        // SAFETY: the closure only restricts the child's CPU affinity before exec.
        unsafe {
            command.pre_exec(|| pin_to_cores(2));
        }
        let output = command.output().unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(text.contains("0-1"), "unexpected affinity: {text}");
    }
}
