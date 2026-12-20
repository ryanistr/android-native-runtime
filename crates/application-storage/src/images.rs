//! Stage a pinned pair without mounting or executing either image.
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::Path,
};

pub const BOOT_BLOCKER: &str =
    "ANR has no local Android boot backend yet. Staging images cannot start Android.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    format: u32,
    arch: String,
    system_sha256: String,
    vendor_sha256: String,
}

fn require(ok: bool, msg: &str) -> io::Result<()> {
    if ok {
        Ok(())
    } else {
        Err(io::Error::new(io::ErrorKind::InvalidData, msg))
    }
}
fn digest(id: &str) -> io::Result<()> {
    require(
        id.len() == 64
            && id
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "expected lowercase SHA-256",
    )
}
fn regular(path: &Path) -> io::Result<File> {
    require(path.symlink_metadata()?.is_file(), "expected regular file")?;
    use std::os::unix::fs::OpenOptionsExt;
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    require(file.metadata()?.is_file(), "expected regular file")?;
    Ok(file)
}
fn directory(path: &Path) -> io::Result<()> {
    require(
        path.symlink_metadata()?.is_dir(),
        "expected directory without symlink",
    )
}
fn seal(file: File) -> io::Result<()> {
    let mut mode = file.metadata()?.permissions();
    mode.set_readonly(true);
    file.set_permissions(mode)?;
    file.sync_all()
}
fn image(src: &Path, expected: &str, dest: Option<&Path>) -> io::Result<()> {
    digest(expected)?;
    let mut input = regular(src)?;
    let mut buf = vec![0; 128 * 1024];
    input.read_exact(&mut buf[..2048])?;
    let word = |i| u32::from_le_bytes(buf[i..i + 4].try_into().unwrap());
    let mut blocks = word(1028) as u64;
    if word(1120) & 0x80 != 0 {
        blocks |= (word(1360) as u64) << 32;
    }
    let log = word(1048);
    require(
        buf[1080..1082] == [0x53, 0xef] && log <= 6 && blocks > 0,
        "expected raw ext filesystem header",
    )?;
    let length = input.metadata()?.len();
    require(blocks <= length / (1024_u64 << log), "truncated filesystem")?;
    let mut output = dest.map(File::create_new).transpose()?;
    let mut hash = Sha256::new();
    let mut n = 2048;
    while n != 0 {
        hash.update(&buf[..n]);
        if let Some(out) = output.as_mut() {
            out.write_all(&buf[..n])?;
        }
        n = input.read(&mut buf)?;
    }
    require(
        format!("{:x}", hash.finalize()) == expected,
        "image SHA-256 mismatch",
    )?;
    if let Some(out) = output {
        seal(out)?;
    }
    Ok(())
}
fn read_manifest(src: &Path, id: &str) -> io::Result<(Manifest, Vec<u8>)> {
    directory(src)?;
    let mut data = Vec::new();
    regular(&src.join("manifest.json"))?
        .take(16385)
        .read_to_end(&mut data)?;
    require(
        data.len() <= 16384 && format!("{:x}", Sha256::digest(&data)) == id,
        "oversized manifest or SHA-256 mismatch",
    )?;
    let manifest: Manifest = serde_json::from_slice(&data)?;
    require(
        manifest.format == 1 && manifest.arch == "x86_64",
        "unsupported format or architecture",
    )?;
    digest(&manifest.system_sha256)?;
    digest(&manifest.vendor_sha256)?;
    Ok((manifest, data))
}

fn inspect(src: &Path, id: &str, dest: Option<&Path>) -> io::Result<()> {
    let (manifest, data) = read_manifest(src, id)?;
    for (name, expected) in [
        ("system.img", manifest.system_sha256),
        ("vendor.img", manifest.vendor_sha256),
    ] {
        image(
            &src.join(name),
            &expected,
            dest.map(|d| d.join(name)).as_deref(),
        )
        .map_err(|e| io::Error::new(e.kind(), format!("{name}: {e}")))?;
    }
    if let Some(dir) = dest {
        let mut file = File::create_new(dir.join("manifest.json"))?;
        file.write_all(&data)?;
        seal(file)?;
        File::open(dir)?.sync_all()?;
    }
    Ok(())
}
pub fn verify(root: &Path, id: &str) -> io::Result<()> {
    digest(id)?;
    directory(root)?;
    inspect(&root.join(id), id, None)
}
pub fn stage(root: &Path, src: &Path, id: &str) -> io::Result<()> {
    digest(id)?;
    fs::create_dir_all(root)?;
    directory(root)?;
    let target = root.join(id);
    if target.try_exists()? {
        return verify(root, id);
    }
    let tmp = tempfile::tempdir_in(root)?;
    inspect(src, id, Some(tmp.path()))?;
    fs::rename(tmp.path(), target)?;
    File::open(root)?.sync_all()
}

// A transport for developer-supplied, independently pinned image sets.
// No redirects, curl configuration files or manifest-provided paths.
fn download(
    base: &str,
    name: &str,
    dir: &Path,
    limit: u64,
    progress: &mut impl FnMut(&str, u64),
) -> io::Result<()> {
    use std::process::{Command, Stdio};
    let mut file = File::create_new(dir.join(name))?;
    let mut child = Command::new("curl")
        .args([
            "--disable",
            "--proto",
            "=https",
            "--globoff",
            "--location",
            "--max-redirs",
            "0",
            "--fail",
            "--silent",
            "--connect-timeout",
            "20",
            "--speed-limit",
            "1024",
            "--speed-time",
            "60",
            "--max-time",
            "7200",
            "--url",
        ])
        .arg(format!("{base}/{name}"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut stream = child.stdout.take().unwrap();
    let result = (|| -> io::Result<()> {
        let mut buf = vec![0; 128 * 1024];
        let mut bytes = 0;
        let mut last = 0;
        progress(name, 0);
        loop {
            let n = stream.read(&mut buf)?;
            if n == 0 {
                break;
            }
            bytes += n as u64;
            require(bytes <= limit, "download exceeds size limit")?;
            file.write_all(&buf[..n])?;
            if bytes - last >= 8 * 1024 * 1024 {
                progress(name, bytes);
                last = bytes;
            }
        }
        progress(name, bytes);
        Ok(())
    })();
    drop(stream);
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    result?;
    if !status.success() {
        return Err(io::Error::other(format!(
            "HTTPS transfer failed for {name} ({status})"
        )));
    }
    Ok(())
}

pub fn fetch(
    root: &Path,
    base: &str,
    id: &str,
    mut progress: impl FnMut(&str, u64),
) -> io::Result<()> {
    digest(id)?;
    let base = base.trim_end_matches('/');
    let host = base
        .strip_prefix("https://")
        .unwrap_or("")
        .split('/')
        .next()
        .unwrap_or("");
    require(
        !host.is_empty()
            && !base.contains(['@', '?', '#', '\\'])
            && !base.chars().any(|c| c.is_whitespace() || c.is_control()),
        "expected HTTPS directory without credentials, query or fragment",
    )?;
    fs::create_dir_all(root)?;
    directory(root)?;
    if root.join(id).try_exists()? {
        return verify(root, id);
    }
    let tmp = tempfile::tempdir_in(root)?;
    let dir = tmp.path();
    download(base, "manifest.json", dir, 16384, &mut progress)?;
    let (manifest, _) = read_manifest(dir, id)?;
    for (name, expected) in [
        ("system.img", manifest.system_sha256),
        ("vendor.img", manifest.vendor_sha256),
    ] {
        download(base, name, dir, 16 << 30, &mut progress)?;
        let path = dir.join(name);
        image(&path, &expected, None)
            .map_err(|e| io::Error::new(e.kind(), format!("{name}: {e}")))?;
        seal(regular(&path)?)?;
    }
    seal(regular(&dir.join("manifest.json"))?)?;
    File::open(dir)?.sync_all()?;
    fs::rename(dir, root.join(id))?;
    File::open(root)?.sync_all()
}
