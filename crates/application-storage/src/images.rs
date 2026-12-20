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
fn inspect(src: &Path, id: &str, dest: Option<&Path>) -> io::Result<()> {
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
