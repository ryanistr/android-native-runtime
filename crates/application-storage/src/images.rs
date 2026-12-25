//! Stage a pinned pair without mounting or executing either image.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::Path,
};

pub const BOOT_BLOCKER: &str =
    "ANR has no local Android boot backend yet. Staging images cannot start Android.";

pub const ACTIVE_POINTER: &str = "active.json";
pub const LAST_GOOD_POINTER: &str = "last_good.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenerationPointer {
    pub id: String,
    pub activated: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    format: u32,
    arch: String,
    system_sha256: String,
    vendor_sha256: String,
}

fn read_pointer(root: &Path, name: &str) -> io::Result<Option<GenerationPointer>> {
    directory(root)?;
    let path = root.join(name);
    if !path.try_exists()? {
        return Ok(None);
    }
    let mut data = Vec::new();
    regular(&path)?.take(4097).read_to_end(&mut data)?;
    require(data.len() <= 4096, "oversized generation pointer")?;
    let pointer: GenerationPointer = serde_json::from_slice(&data)?;
    digest(&pointer.id)?;
    Ok(Some(pointer))
}

fn write_pointer(root: &Path, name: &str, pointer: &GenerationPointer) -> io::Result<()> {
    digest(&pointer.id)?;
    fs::create_dir_all(root)?;
    directory(root)?;
    let data = serde_json::to_vec(pointer)?;
    let mut tmp = tempfile::NamedTempFile::new_in(root)?;
    tmp.write_all(&data)?;
    tmp.as_file().sync_all()?;
    let target = root.join(name);
    tmp.persist(&target).map_err(|e| e.error)?;
    File::open(root)?.sync_all()
}

pub fn read_active(root: &Path) -> io::Result<Option<GenerationPointer>> {
    read_pointer(root, ACTIVE_POINTER)
}

pub fn read_last_good(root: &Path) -> io::Result<Option<GenerationPointer>> {
    read_pointer(root, LAST_GOOD_POINTER)
}

/// Atomically point `active.json` at a verified staged image pair.
/// Keeps `activated: false` until live health probes pass.
pub fn set_active(root: &Path, id: &str) -> io::Result<GenerationPointer> {
    verify(root, id)?;
    if let Some(current) = read_active(root)? {
        if current.activated && current.id != id {
            write_pointer(root, LAST_GOOD_POINTER, &current)?;
        }
    }
    let pointer = GenerationPointer {
        id: id.to_string(),
        activated: false,
    };
    write_pointer(root, ACTIVE_POINTER, &pointer)?;
    Ok(pointer)
}

/// Record that live health probes passed for the active generation.
pub fn mark_active_healthy(root: &Path, id: &str) -> io::Result<GenerationPointer> {
    verify(root, id)?;
    let current = read_active(root)?
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no active generation"))?;
    require(current.id == id, "active generation id mismatch")?;
    let healthy = GenerationPointer {
        id: id.to_string(),
        activated: true,
    };
    write_pointer(root, ACTIVE_POINTER, &healthy)?;
    write_pointer(root, LAST_GOOD_POINTER, &healthy)?;
    Ok(healthy)
}

/// Atomically roll `active.json` back to `last_good.json`, keeping `activated: false`
/// until live health probes pass on the restored generation.
pub fn rollback(root: &Path) -> io::Result<GenerationPointer> {
    let last_good = read_last_good(root)?
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no last_good generation"))?;
    verify(root, &last_good.id)?;
    let restored = GenerationPointer {
        id: last_good.id,
        activated: false,
    };
    write_pointer(root, ACTIVE_POINTER, &restored)?;
    Ok(restored)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_ext_image(path: &Path) -> String {
        let mut buf = vec![0u8; 4096];
        // blocks = 1 at offset 1028
        buf[1028..1032].copy_from_slice(&1u32.to_le_bytes());
        // log = 0 at offset 1048 (1024-byte blocks)
        buf[1048..1052].copy_from_slice(&0u32.to_le_bytes());
        // ext magic 0xEF53 at offset 1080
        buf[1080..1082].copy_from_slice(&[0x53, 0xef]);
        fs::write(path, &buf).unwrap();
        format!("{:x}", Sha256::digest(&buf))
    }

    fn stage_pair(root: &Path, salt: u8) -> String {
        let src = tempfile::tempdir().unwrap();
        let sys_sha = make_ext_image(&src.path().join("system.img"));
        let mut ven = vec![salt; 4096];
        ven[1028..1032].copy_from_slice(&1u32.to_le_bytes());
        ven[1048..1052].copy_from_slice(&0u32.to_le_bytes());
        ven[1080..1082].copy_from_slice(&[0x53, 0xef]);
        fs::write(src.path().join("vendor.img"), &ven).unwrap();
        let ven_sha = format!("{:x}", Sha256::digest(&ven));

        let manifest = serde_json::json!({
            "format": 1,
            "arch": "x86_64",
            "system_sha256": sys_sha,
            "vendor_sha256": ven_sha,
        });
        let data = serde_json::to_vec(&manifest).unwrap();
        fs::write(src.path().join("manifest.json"), &data).unwrap();
        let id = format!("{:x}", Sha256::digest(&data));
        stage(root, src.path(), &id).unwrap();
        id
    }

    #[test]
    fn generation_pointer_stays_unactivated_and_supports_rollback() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        assert_eq!(read_active(root).unwrap(), None);
        assert_eq!(read_last_good(root).unwrap(), None);

        let id1 = stage_pair(root, 1);
        let id2 = stage_pair(root, 2);

        // Initial activation keeps activated: false
        let p1 = set_active(root, &id1).unwrap();
        assert_eq!(p1, GenerationPointer { id: id1.clone(), activated: false });
        assert_eq!(read_active(root).unwrap(), Some(p1));
        assert_eq!(read_last_good(root).unwrap(), None);

        // Mark healthy promotes both active and last_good
        let h1 = mark_active_healthy(root, &id1).unwrap();
        assert_eq!(h1, GenerationPointer { id: id1.clone(), activated: true });
        assert_eq!(read_last_good(root).unwrap(), Some(h1.clone()));

        // Switching to id2 preserves id1 in last_good and keeps id2 unactivated
        let p2 = set_active(root, &id2).unwrap();
        assert_eq!(p2, GenerationPointer { id: id2.clone(), activated: false });
        assert_eq!(read_last_good(root).unwrap(), Some(h1));

        // Rollback restores id1 with activated: false
        let rb = rollback(root).unwrap();
        assert_eq!(rb, GenerationPointer { id: id1.clone(), activated: false });
        assert_eq!(read_active(root).unwrap(), Some(rb));
    }

    #[test]
    fn rollback_without_last_good_fails() {
        let dir = tempfile::tempdir().unwrap();
        let err = rollback(dir.path()).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn mark_active_healthy_rejects_mismatched_id() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let id1 = stage_pair(root, 1);
        let id2 = stage_pair(root, 2);
        set_active(root, &id1).unwrap();
        let err = mark_active_healthy(root, &id2).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn local_import_lists_and_deactivates_generations() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let src = tempfile::tempdir().unwrap();
        let make = |salt: u8| {
            let mut buf = vec![salt; 4096];
            buf[1028..1032].copy_from_slice(&1u32.to_le_bytes());
            buf[1048..1052].copy_from_slice(&0u32.to_le_bytes());
            buf[1080..1082].copy_from_slice(&[0x53, 0xef]);
            fs::write(src.path().join("system.img"), &buf).unwrap();
            let sys = format!("{:x}", Sha256::digest(&buf));
            buf[0] = salt.wrapping_add(9);
            fs::write(src.path().join("vendor.img"), &buf).unwrap();
            let ven = format!("{:x}", Sha256::digest(&buf));
            let manifest = serde_json::to_vec(&serde_json::json!({
                "format": 1,
                "arch": "x86_64",
                "system_sha256": sys,
                "vendor_sha256": ven,
            }))
            .unwrap();
            fs::write(src.path().join("manifest.json"), &manifest).unwrap();
            format!("{:x}", Sha256::digest(&manifest))
        };
        let id1 = make(1);
        assert_eq!(manifest_id(src.path()).unwrap(), id1);
        let imported = import_local(root, src.path()).unwrap();
        assert_eq!(imported, id1);
        let id2 = make(2);
        assert_eq!(import_local(root, src.path()).unwrap(), id2);
        let mut listed = generations(root).unwrap();
        listed.sort();
        let mut expect = vec![id1.clone(), id2];
        expect.sort();
        assert_eq!(listed, expect);
        set_active(root, &id1).unwrap();
        deactivate(root).unwrap();
        assert_eq!(read_active(root).unwrap(), None);
        deactivate(root).unwrap();
    }

    #[test]
    fn release_fetch_rejects_insecure_or_ambiguous_bases() {
        let dir = tempfile::tempdir().unwrap();
        for base in [
            "http://example.com/images",
            "https://user:pw@example.com/images",
            "https://example.com/images?token=1",
            "https://example.com/images#frag",
        ] {
            assert!(fetch_release(dir.path(), base, |_, _| {}).is_err(), "{base}");
        }
    }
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

/// Computes the generation id (SHA-256 of manifest.json bytes) for a local
/// image directory after validating the manifest schema and image headers.
pub fn manifest_id(src: &Path) -> io::Result<String> {
    directory(src)?;
    let mut data = Vec::new();
    regular(&src.join("manifest.json"))?
        .take(16385)
        .read_to_end(&mut data)?;
    require(data.len() <= 16384, "oversized manifest")?;
    let id = format!("{:x}", Sha256::digest(&data));
    read_manifest(src, &id)?;
    Ok(id)
}

/// Stages a local pair (system.img, vendor.img, manifest.json) without an
/// out-of-band pin; the id is derived from the validated manifest.
pub fn import_local(root: &Path, src: &Path) -> io::Result<String> {
    let id = manifest_id(src)?;
    stage(root, src, &id)?;
    Ok(id)
}

/// Removes the active generation pointer without deleting staged files.
pub fn deactivate(root: &Path) -> io::Result<()> {
    directory(root)?;
    let path = root.join(ACTIVE_POINTER);
    match path.symlink_metadata() {
        Ok(meta) => {
            require(meta.file_type().is_file(), "active pointer is not a regular file")?;
            fs::remove_file(&path)?;
            File::open(root)?.sync_all()?;
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    Ok(())
}

/// Lists staged generation directory names (lowercase SHA-256).
pub fn generations(root: &Path) -> io::Result<Vec<String>> {
    if !root.try_exists()? {
        return Ok(Vec::new());
    }
    directory(root)?;
    let mut ids = Vec::new();
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let meta = fs::symlink_metadata(entry.path())?;
        if !meta.file_type().is_dir() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if digest(&name).is_ok() && entry.path().join("manifest.json").is_file() {
            ids.push(name);
        }
    }
    ids.sort();
    Ok(ids)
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
    download_inner(base, name, dir, limit, false, progress)
}

fn download_inner(
    base: &str,
    name: &str,
    dir: &Path,
    limit: u64,
    allow_redirects: bool,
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
            if allow_redirects { "5" } else { "0" },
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

fn validate_https_base(base: &str) -> io::Result<&str> {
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
    Ok(base)
}

pub fn fetch(
    root: &Path,
    base: &str,
    id: &str,
    mut progress: impl FnMut(&str, u64),
) -> io::Result<()> {
    digest(id)?;
    let base = validate_https_base(base)?;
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

/// Fetches an image generation from a release/asset directory where
/// manifest.json, system.img and vendor.img live side by side. GitHub release
/// asset URLs redirect to their storage host, so HTTPS redirects are allowed
/// here (the manifest itself supplies the image hashes and its own SHA-256 is
/// the generation id). Embedded credentials, query strings, fragments and
/// non-HTTPS URLs remain rejected.
pub fn fetch_release(
    root: &Path,
    base: &str,
    mut progress: impl FnMut(&str, u64),
) -> io::Result<String> {
    let base = validate_https_base(base)?;
    fs::create_dir_all(root)?;
    directory(root)?;
    let tmp = tempfile::tempdir_in(root)?;
    let dir = tmp.path();
    download_inner(base, "manifest.json", dir, 16384, true, &mut progress)?;
    let mut data = Vec::new();
    regular(&dir.join("manifest.json"))?
        .take(16385)
        .read_to_end(&mut data)?;
    require(data.len() <= 16384, "oversized manifest")?;
    let id = format!("{:x}", Sha256::digest(&data));
    digest(&id)?;
    let (manifest, _) = read_manifest(dir, &id)?;
    for (name, expected) in [
        ("system.img", manifest.system_sha256),
        ("vendor.img", manifest.vendor_sha256),
    ] {
        download_inner(base, name, dir, 16 << 30, true, &mut progress)?;
        let path = dir.join(name);
        image(&path, &expected, None)
            .map_err(|e| io::Error::new(e.kind(), format!("{name}: {e}")))?;
        seal(regular(&path)?)?;
    }
    seal(regular(&dir.join("manifest.json"))?)?;
    File::open(dir)?.sync_all()?;
    if root.join(&id).try_exists()? {
        verify(root, &id)?;
    } else {
        fs::rename(dir, root.join(&id))?;
        File::open(root)?.sync_all()?;
    }
    Ok(id)
}
