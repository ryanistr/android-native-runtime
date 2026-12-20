use crate::error::PackageError;
use crate::signature::{extract_apk_signature, verify_matching_signature};
use application_storage::layout::validate_safe_segment;
use module_engine::zip_extract::{extract_zip_bytes_safe, validate_zip_bytes, ZipLimits};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use tempfile::TempDir;
use translation_cache::sha256_hex;

/// Represents a native shared library (`lib/<abi>/*.so`) inside an APK or split APK.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeLibEntry {
    /// Archive-relative path, e.g. `lib/arm64-v8a/libgame.so`.
    pub path: String,
    /// ABI directory, e.g. `arm64-v8a`.
    pub abi: String,
    /// Lowercase SHA-256 hex digest of the `.so` bytes.
    pub sha256: String,
    /// Uncompressed size in bytes.
    pub size: u64,
}

/// Parsed metadata from a single APK or split APK.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedApk {
    pub package_name: String,
    pub version_name: String,
    pub version_code: i64,
    pub abis: Vec<String>,
    pub primary_abi: String,
    pub native_libs: Vec<NativeLibEntry>,
    pub sig_sha256: String,
    pub is_split: bool,
    pub split_name: Option<String>,
}

/// Parsed base + split APK bundle (or `.xapk` / `.apks` bundle).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedAppBundle {
    pub base: ParsedApk,
    pub splits: Vec<ParsedApk>,
    pub merged_abis: Vec<String>,
    pub primary_abi: String,
    pub merged_native_libs: BTreeMap<String, NativeLibEntry>,
}

#[derive(Debug, Deserialize)]
struct AnrManifestJson {
    package_name: Option<String>,
    package: Option<String>,
    version_name: Option<String>,
    version_code: Option<i64>,
    abi: Option<String>,
    abis: Option<Vec<String>>,
    split_name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct XapkInfoJson {
    package_name: Option<String>,
    version_name: Option<String>,
    #[serde(default)]
    version_code: Option<serde_json::Value>,
    #[serde(default)]
    split_apks: Vec<XapkSplitEntry>,
}

#[derive(Debug, Deserialize)]
struct XapkSplitEntry {
    file: String,
    id: Option<String>,
}

/// Parses a single APK file from disk.
pub fn parse_apk_file(path: &Path) -> Result<ParsedApk, PackageError> {
    let bytes = fs::read(path)?;
    parse_apk_bytes(&bytes)
}

/// Parses a single APK from raw ZIP bytes.
pub fn parse_apk_bytes(apk_bytes: &[u8]) -> Result<ParsedApk, PackageError> {
    let limits = ZipLimits::default();
    let _entries = validate_zip_bytes(apk_bytes, &limits)?;
    let sig_info = extract_apk_signature(apk_bytes)?;

    let tmp = TempDir::new()?;
    extract_zip_bytes_safe(apk_bytes, tmp.path(), &limits)?;

    let (package_name, version_name, version_code, mut declared_abis, split_name) =
        extract_manifest_metadata(tmp.path())?;

    validate_safe_segment(&package_name, "package_name")?;

    let mut native_libs = Vec::new();
    let mut abi_set = BTreeSet::new();
    for abi in declared_abis.drain(..) {
        if !abi.trim().is_empty() {
            abi_set.insert(abi);
        }
    }

    let lib_root = tmp.path().join("lib");
    if lib_root.is_dir() {
        collect_native_libs(&lib_root, tmp.path(), &mut native_libs, &mut abi_set)?;
    }
    native_libs.sort_by(|a, b| a.path.cmp(&b.path));

    let abis: Vec<String> = abi_set.into_iter().collect();
    let primary_abi = choose_primary_abi(&abis);
    let is_split = split_name.is_some();

    Ok(ParsedApk {
        package_name,
        version_name,
        version_code,
        abis,
        primary_abi,
        native_libs,
        sig_sha256: sig_info.sig_sha256,
        is_split,
        split_name,
    })
}

/// Parses a base APK + optional split APKs (or a `.xapk` / `.apks` bundle) from disk paths.
/// Enforces matching package names and matching `sig_sha256` across all splits (`ExitCode::PolicyViolation = 3`).
pub fn parse_app_bundle(apk_paths: &[&Path]) -> Result<ParsedAppBundle, PackageError> {
    if apk_paths.is_empty() {
        return Err(PackageError::Validation(
            "at least one APK path is required".to_string(),
        ));
    }

    // Support single .xapk / .apks container archive if it contains nested *.apk files
    if apk_paths.len() == 1 {
        let path = apk_paths[0];
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        if ext == "xapk" || ext == "apks" {
            return parse_xapk_or_apks_archive(path);
        }
    }

    let base = parse_apk_file(apk_paths[0])?;
    let mut splits = Vec::with_capacity(apk_paths.len().saturating_sub(1));

    for split_path in &apk_paths[1..] {
        let split = parse_apk_file(split_path)?;
        if split.package_name != base.package_name {
            return Err(PackageError::Validation(format!(
                "split APK package '{}' does not match base package '{}'",
                split.package_name, base.package_name
            )));
        }
        verify_matching_signature(
            &base.sig_sha256,
            &split.sig_sha256,
            &format!("split '{}'", split_path.display()),
        )?;
        splits.push(split);
    }

    Ok(assemble_bundle(base, splits))
}

fn parse_xapk_or_apks_archive(archive_path: &Path) -> Result<ParsedAppBundle, PackageError> {
    let bytes = fs::read(archive_path)?;
    let limits = ZipLimits::default();
    let _entries = validate_zip_bytes(&bytes, &limits)?;

    let tmp = TempDir::new()?;
    extract_zip_bytes_safe(&bytes, tmp.path(), &limits)?;

    let info_json = if tmp.path().join("info.json").is_file() {
        let raw = fs::read_to_string(tmp.path().join("info.json"))?;
        Some(serde_json::from_str::<XapkInfoJson>(&raw)?)
    } else {
        None
    };

    let mut nested_apks = Vec::new();
    collect_nested_apks(tmp.path(), &mut nested_apks)?;
    nested_apks.sort();

    if nested_apks.is_empty() {
        return Err(PackageError::Validation(format!(
            "archive '{}' contains no nested APK files",
            archive_path.display()
        )));
    }

    // Put base.apk first if present
    if let Some(pos) = nested_apks.iter().position(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.eq_ignore_ascii_case("base.apk"))
            .unwrap_or(false)
    }) {
        nested_apks.swap(0, pos);
    }

    let mut parsed = Vec::with_capacity(nested_apks.len());
    for apk_path in &nested_apks {
        let mut p = parse_apk_file(apk_path)?;
        if let Some(ref info) = info_json {
            if let Some(ref pkg) = info.package_name {
                if p.package_name.is_empty() {
                    p.package_name = pkg.clone();
                }
            }
            if let Some(ref vname) = info.version_name {
                if p.version_name == "0.0.0" {
                    p.version_name = vname.clone();
                }
            }
            if let Some(ref vc) = info.version_code {
                if p.version_code == 1 {
                    if let Some(n) = vc.as_i64().or_else(|| vc.as_str().and_then(|s| s.parse().ok())) {
                        p.version_code = n;
                    }
                }
            }
            if let Some(fname) = apk_path.file_name().and_then(|n| n.to_str()) {
                if let Some(entry) = info.split_apks.iter().find(|s| s.file == fname) {
                    if entry.id.as_deref() != Some("base") && p.split_name.is_none() {
                        p.split_name = entry.id.clone();
                        p.is_split = true;
                    }
                }
            }
        }
        parsed.push(p);
    }

    let base = parsed.remove(0);
    for split in &parsed {
        if split.package_name != base.package_name {
            return Err(PackageError::Validation(format!(
                "nested split APK package '{}' does not match base package '{}'",
                split.package_name, base.package_name
            )));
        }
        verify_matching_signature(&base.sig_sha256, &split.sig_sha256, "nested split APK")?;
    }

    Ok(assemble_bundle(base, parsed))
}

fn assemble_bundle(base: ParsedApk, splits: Vec<ParsedApk>) -> ParsedAppBundle {
    let mut abi_set = BTreeSet::new();
    let mut merged_native_libs = BTreeMap::new();

    for abi in &base.abis {
        abi_set.insert(abi.clone());
    }
    for lib in &base.native_libs {
        merged_native_libs.insert(lib.path.clone(), lib.clone());
    }

    for split in &splits {
        for abi in &split.abis {
            abi_set.insert(abi.clone());
        }
        for lib in &split.native_libs {
            merged_native_libs.insert(lib.path.clone(), lib.clone());
        }
    }

    let merged_abis: Vec<String> = abi_set.into_iter().collect();
    let primary_abi = choose_primary_abi(&merged_abis);

    ParsedAppBundle {
        base,
        splits,
        merged_abis,
        primary_abi,
        merged_native_libs,
    }
}

fn collect_nested_apks(dir: &Path, out: &mut Vec<std::path::PathBuf>) -> Result<(), PackageError> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            collect_nested_apks(&path, out)?;
        } else if path.is_file() {
            if path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("apk"))
                .unwrap_or(false)
            {
                out.push(path);
            }
        }
    }
    Ok(())
}

fn collect_native_libs(
    dir: &Path,
    apk_root: &Path,
    out: &mut Vec<NativeLibEntry>,
    abi_set: &mut BTreeSet<String>,
) -> Result<(), PackageError> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            collect_native_libs(&path, apk_root, out, abi_set)?;
        } else if path.is_file() {
            let rel = path
                .strip_prefix(apk_root)
                .map_err(|e| PackageError::Validation(e.to_string()))?;
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            let parts: Vec<&str> = rel_str.split('/').collect();
            if parts.len() >= 3 && parts[0] == "lib" && rel_str.ends_with(".so") {
                let abi = parts[1].to_string();
                abi_set.insert(abi.clone());
                let bytes = fs::read(&path)?;
                out.push(NativeLibEntry {
                    path: rel_str,
                    abi,
                    sha256: sha256_hex(&bytes),
                    size: bytes.len() as u64,
                });
            }
        }
    }
    Ok(())
}

fn choose_primary_abi(abis: &[String]) -> String {
    if abis.iter().any(|a| a == "arm64-v8a") {
        "arm64-v8a".to_string()
    } else if let Some(first) = abis.first() {
        first.clone()
    } else {
        "arm64-v8a".to_string()
    }
}

fn extract_manifest_metadata(
    root: &Path,
) -> Result<(String, String, i64, Vec<String>, Option<String>), PackageError> {
    // 1. Prefer anr-manifest.json if present
    let anr_manifest = root.join("anr-manifest.json");
    if anr_manifest.is_file() {
        let raw = fs::read_to_string(&anr_manifest)?;
        let parsed: AnrManifestJson = serde_json::from_str(&raw)?;
        let pkg = parsed
            .package_name
            .or(parsed.package)
            .ok_or_else(|| PackageError::Validation("anr-manifest.json missing package_name".into()))?;
        let vname = parsed.version_name.unwrap_or_else(|| "1.0.0".to_string());
        let vcode = parsed.version_code.unwrap_or(1);
        let mut abis = parsed.abis.unwrap_or_default();
        if let Some(a) = parsed.abi {
            abis.push(a);
        }
        return Ok((pkg, vname, vcode, abis, parsed.split_name));
    }

    // 2. Try XAPK info.json
    let info_json = root.join("info.json");
    if info_json.is_file() {
        let raw = fs::read_to_string(&info_json)?;
        let parsed: XapkInfoJson = serde_json::from_str(&raw)?;
        let pkg = parsed
            .package_name
            .ok_or_else(|| PackageError::Validation("info.json missing package_name".into()))?;
        let vname = parsed.version_name.unwrap_or_else(|| "1.0.0".to_string());
        let vcode = parsed
            .version_code
            .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
            .unwrap_or(1);
        return Ok((pkg, vname, vcode, Vec::new(), None));
    }

    // 3. Try AndroidManifest.xml (plain text XML or binary AXML)
    let xml_path = root.join("AndroidManifest.xml");
    if xml_path.is_file() {
        let bytes = fs::read(&xml_path)?;
        return parse_android_manifest_bytes(&bytes);
    }

    Err(PackageError::Validation(
        "APK missing AndroidManifest.xml, anr-manifest.json, and info.json".to_string(),
    ))
}

fn parse_android_manifest_bytes(
    bytes: &[u8],
) -> Result<(String, String, i64, Vec<String>, Option<String>), PackageError> {
    // Check for binary AXML header (RES_XML_TYPE = 0x0003 little-endian)
    if bytes.len() >= 8 && bytes[0] == 0x03 && bytes[1] == 0x00 {
        let strings = extract_axml_strings(bytes);
        if let Some((pkg, vname, vcode, split_name)) = parse_axml_manifest_element(bytes, &strings) {
            return Ok((pkg, vname, vcode, Vec::new(), split_name));
        }
        let pkg = strings
            .iter()
            .find(|s| is_valid_android_package_name(s))
            .cloned()
            .ok_or_else(|| {
                PackageError::Validation(
                    "unable to locate package name in binary AndroidManifest.xml".to_string(),
                )
            })?;
        let vname = strings
            .iter()
            .find(|s| s.chars().any(|c| c.is_ascii_digit()) && s.contains('.'))
            .cloned()
            .unwrap_or_else(|| "1.0.0".to_string());
        return Ok((pkg, vname, 1, Vec::new(), None));
    }

    let text = std::str::from_utf8(bytes).map_err(|_| {
        PackageError::Validation("AndroidManifest.xml is neither valid UTF-8 XML nor binary AXML".into())
    })?;

    let pkg = extract_xml_attr(text, "package").ok_or_else(|| {
        PackageError::Validation("AndroidManifest.xml missing 'package' attribute".into())
    })?;
    let vname = extract_xml_attr(text, "android:versionName")
        .or_else(|| extract_xml_attr(text, "versionName"))
        .unwrap_or_else(|| "1.0.0".to_string());
    let vcode = extract_xml_attr(text, "android:versionCode")
        .or_else(|| extract_xml_attr(text, "versionCode"))
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(1);
    let split_name = extract_xml_attr(text, "split");

    Ok((pkg, vname, vcode, Vec::new(), split_name))
}

fn parse_axml_manifest_element(
    bytes: &[u8],
    strings: &[String],
) -> Option<(String, String, i64, Option<String>)> {
    if bytes.len() < 8 {
        return None;
    }
    let root_header_size = u16::from_le_bytes([bytes[2], bytes[3]]) as usize;
    let file_size = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    let end = file_size.min(bytes.len());
    let mut off = root_header_size.max(8);

    let mut resource_ids: Vec<u32> = Vec::new();
    let mut pkg: Option<String> = None;
    let mut vname: Option<String> = None;
    let mut vcode: Option<i64> = None;
    let mut split_name: Option<String> = None;

    while off + 8 <= end {
        let chunk_type = u16::from_le_bytes([bytes[off], bytes[off + 1]]);
        let header_size = u16::from_le_bytes([bytes[off + 2], bytes[off + 3]]) as usize;
        let chunk_size = u32::from_le_bytes([
            bytes[off + 4],
            bytes[off + 5],
            bytes[off + 6],
            bytes[off + 7],
        ]) as usize;
        if chunk_size < 8 || off + chunk_size > end {
            break;
        }
        let chunk_end = off + chunk_size;

        if chunk_type == 0x0180 {
            // RES_XML_RESOURCE_MAP_TYPE
            let mut p = off + header_size.max(8);
            while p + 4 <= chunk_end {
                resource_ids.push(u32::from_le_bytes([
                    bytes[p],
                    bytes[p + 1],
                    bytes[p + 2],
                    bytes[p + 3],
                ]));
                p += 4;
            }
        } else if chunk_type == 0x0102 {
            // RES_XML_START_ELEMENT_TYPE
            let ext_off = off + header_size.max(16);
            if ext_off + 20 <= chunk_end {
                let elem_name_idx = u32::from_le_bytes([
                    bytes[ext_off + 4],
                    bytes[ext_off + 5],
                    bytes[ext_off + 6],
                    bytes[ext_off + 7],
                ]) as usize;
                let elem_name = strings.get(elem_name_idx).map(|s| s.as_str()).unwrap_or("");
                if elem_name == "manifest" {
                    let attr_start =
                        u16::from_le_bytes([bytes[ext_off + 8], bytes[ext_off + 9]]) as usize;
                    let attr_size =
                        u16::from_le_bytes([bytes[ext_off + 10], bytes[ext_off + 11]]) as usize;
                    let attr_count =
                        u16::from_le_bytes([bytes[ext_off + 12], bytes[ext_off + 13]]) as usize;
                    let attrs_base = ext_off + attr_start;
                    let step = attr_size.max(20);
                    for i in 0..attr_count {
                        let a = attrs_base + i * step;
                        if a + 20 > chunk_end {
                            break;
                        }
                        let name_idx = u32::from_le_bytes([
                            bytes[a + 4],
                            bytes[a + 5],
                            bytes[a + 6],
                            bytes[a + 7],
                        ]) as usize;
                        let raw_val_idx = u32::from_le_bytes([
                            bytes[a + 8],
                            bytes[a + 9],
                            bytes[a + 10],
                            bytes[a + 11],
                        ]) as usize;
                        let data_type = bytes[a + 15];
                        let data = u32::from_le_bytes([
                            bytes[a + 16],
                            bytes[a + 17],
                            bytes[a + 18],
                            bytes[a + 19],
                        ]);

                        let attr_name = strings.get(name_idx).map(|s| s.as_str()).unwrap_or("");
                        let res_id = resource_ids.get(name_idx).copied().unwrap_or(0);

                        let str_val = if raw_val_idx != 0xFFFF_FFFF {
                            strings.get(raw_val_idx).cloned()
                        } else if data_type == 0x03 {
                            strings.get(data as usize).cloned()
                        } else {
                            None
                        };

                        if attr_name == "package" {
                            pkg = str_val;
                        } else if attr_name == "versionCode" || res_id == 0x0101_021b {
                            if data_type == 0x10 || data_type == 0x11 {
                                vcode = Some((data as i32) as i64);
                            } else if let Some(ref s) = str_val {
                                if let Ok(v) = s.parse::<i64>() {
                                    vcode = Some(v);
                                }
                            }
                        } else if attr_name == "versionName" || res_id == 0x0101_021c {
                            vname = str_val;
                        } else if attr_name == "split" {
                            split_name = str_val;
                        }
                    }
                    break;
                }
            }
        }

        off = chunk_end;
    }

    let pkg = pkg?;
    Some((
        pkg,
        vname.unwrap_or_else(|| "1.0.0".to_string()),
        vcode.unwrap_or(1),
        split_name,
    ))
}

fn extract_xml_attr(xml: &str, attr_name: &str) -> Option<String> {
    for quote in ['"', '\''] {
        let needle = format!("{attr_name}={quote}");
        let mut search_from = 0;
        while let Some(rel_pos) = xml[search_from..].find(&needle) {
            let pos = search_from + rel_pos;
            let boundary_ok = pos == 0 || xml.as_bytes()[pos - 1].is_ascii_whitespace();
            if boundary_ok {
                let rest = &xml[pos + needle.len()..];
                if let Some(end) = rest.find(quote) {
                    return Some(rest[..end].to_string());
                }
            }
            search_from = pos + needle.len();
        }
    }
    None
}

fn read_axml_varint_u8(bytes: &[u8], pos: &mut usize) -> Option<usize> {
    let first = *bytes.get(*pos)? as usize;
    *pos += 1;
    if (first & 0x80) != 0 {
        let second = *bytes.get(*pos)? as usize;
        *pos += 1;
        Some(((first & 0x7f) << 8) | second)
    } else {
        Some(first)
    }
}

fn extract_axml_strings(bytes: &[u8]) -> Vec<String> {
    // Parse ResStringPool chunk if present at offset 8 (RES_STRING_POOL_TYPE = 0x0001)
    let mut out = Vec::new();
    if bytes.len() < 36 {
        return out;
    }
    let pool_type = u16::from_le_bytes([bytes[8], bytes[9]]);
    if pool_type != 0x0001 {
        return out;
    }
    let header_size = u16::from_le_bytes([bytes[10], bytes[11]]) as usize;
    let chunk_size = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) as usize;
    let string_count = u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]) as usize;
    let flags = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]);
    let strings_start = u32::from_le_bytes([bytes[28], bytes[29], bytes[30], bytes[31]]) as usize;
    let is_utf8 = (flags & (1 << 8)) != 0;

    let pool_base = 8usize;
    let pool_end = (pool_base + chunk_size).min(bytes.len());
    let offsets_start = pool_base + header_size;

    for i in 0..string_count {
        let off_pos = offsets_start + i * 4;
        if off_pos + 4 > pool_end {
            break;
        }
        let rel_off = u32::from_le_bytes([
            bytes[off_pos],
            bytes[off_pos + 1],
            bytes[off_pos + 2],
            bytes[off_pos + 3],
        ]) as usize;
        let str_pos = pool_base + strings_start + rel_off;
        if str_pos + 2 > pool_end {
            continue;
        }
        if is_utf8 {
            let mut p = str_pos;
            if read_axml_varint_u8(bytes, &mut p).is_none() {
                continue;
            }
            let Some(byte_len) = read_axml_varint_u8(bytes, &mut p) else {
                continue;
            };
            if p + byte_len <= pool_end {
                if let Ok(s) = std::str::from_utf8(&bytes[p..p + byte_len]) {
                    out.push(s.to_string());
                }
            }
        } else {
            let first = u16::from_le_bytes([bytes[str_pos], bytes[str_pos + 1]]) as usize;
            let (char_len, p) = if (first & 0x8000) != 0 {
                if str_pos + 4 > pool_end {
                    continue;
                }
                let second = u16::from_le_bytes([bytes[str_pos + 2], bytes[str_pos + 3]]) as usize;
                (((first & 0x7fff) << 16) | second, str_pos + 4)
            } else {
                (first, str_pos + 2)
            };
            let byte_len = char_len * 2;
            if p + byte_len <= pool_end {
                let u16s: Vec<u16> = bytes[p..p + byte_len]
                    .chunks_exact(2)
                    .map(|c| u16::from_le_bytes([c[0], c[1]]))
                    .collect();
                if let Ok(s) = String::from_utf16(&u16s) {
                    out.push(s);
                }
            }
        }
    }
    out
}

fn is_valid_android_package_name(s: &str) -> bool {
    if !s.contains('.') || s.starts_with('.') || s.ends_with('.') || s.contains("..") {
        return false;
    }
    s.split('.').all(|seg| {
        !seg.is_empty()
            && seg
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}
