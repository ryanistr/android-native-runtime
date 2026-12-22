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
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread::{self, sleep},
    time::{Duration, Instant},
};

pub mod display;
mod session;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provision {
    pub system: PathBuf,
    pub vendor: PathBuf,
    pub subuid: u32,
    pub subgid: u32,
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

#[derive(Serialize, Deserialize, Debug)]
pub struct Status {
    pub module_mounts: Vec<String>,
    pub generation: String,
    pub profile: String,
    pub rooted: bool,
    pub init_pid: u32,
    pub ready: bool,
    pub network_validated: bool,
    pub window_open: bool,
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

fn probe(state: &mut Status) -> io::Result<()> {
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
        .output()?;
    let out = String::from_utf8_lossy(&result.stdout);
    let mut lines = out.lines();
    let service = lines.next();
    let broker = service == Some("running");
    if broker && !state.rooted {
        return Err(io::Error::other("unexpected active root broker"));
    }
    state.ready = result.status.success()
        && if state.rooted {
            broker
        } else {
            service == Some("stopped") || service.is_none()
        };
    if state.ready && !state.module_mounts.is_empty() {
        let mounts = fs::read_to_string(format!("/proc/{}/mountinfo", state.init_pid))?;
        state.ready = state.module_mounts.iter().all(|target| {
            mounts.lines().any(|line| {
                let mut fields = line.split_whitespace();
                fields.nth(4) == Some(target.as_str())
                    && fields.next().is_some_and(|opts| {
                        ["ro", "nosuid", "nodev", "noexec"]
                            .iter()
                            .all(|required| opts.split(',').any(|o| o == *required))
                    })
            })
        });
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
    overlays: Vec<(PathBuf, String)>,
) -> io::Result<()> {
    if !rooted && !overlays.is_empty() {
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
    let display = PathBuf::from(
        std::env::var_os("XDG_RUNTIME_DIR")
            .ok_or_else(|| io::Error::other("missing XDG_RUNTIME_DIR"))?,
    )
    .join(std::env::var_os("WAYLAND_DISPLAY").unwrap_or_else(|| "wayland-0".into()));
    if !display.metadata()?.file_type().is_socket() {
        return Err(io::Error::other("missing Wayland socket"));
    }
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
    // SAFETY: these calls only read process credentials.
    let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
    let mut guest = Owned(
        Command::new("/usr/bin/unshare")
            .args(namespace_args(uid, gid, config.subuid, config.subgid)?)
            .args(["/bin/sh", "-ec", include_str!("mount.sh"), "anr-mount"])
            .args(
                overlays
                    .iter()
                    .flat_map(|(path, target)| [path.as_os_str(), std::ffi::OsStr::new(target)]),
            )
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("stage", stage)
            .env("data", data)
            .env("system", config.system)
            .env("vendor", config.vendor)
            .env("display", display)
            .env("display_jar", display_jar)
            .env("bootstrap", bootstrap)
            .env("props", props)
            .stdin(Stdio::null())
            .spawn()?,
    );
    let pid = init_pid(&mut guest.0)?;
    let mut slirp = network(pid)?;
    let shared = std::sync::Arc::new(session::Shared::new(pid, runtime.to_path_buf()));
    let mut state = Status {
        module_mounts: overlays.into_iter().map(|(_, target)| target).collect(),
        generation,
        profile: profile.into(),
        rooted,
        init_pid: pid,
        ready: false,
        network_validated: false,
        window_open: false,
    };
    let deadline = Instant::now() + Duration::from_secs(150);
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
            probe(&mut state)?;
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
                        probe(&mut state)?;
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
