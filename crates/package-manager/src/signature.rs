use crate::error::PackageError;
use module_engine::zip_extract::{extract_zip_bytes_safe, validate_zip_bytes, ZipLimits};
use runtime_core::policy::{AntiCheatPolicyGate, PolicyAction};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use tempfile::TempDir;
use translation_cache::sha256_hex;

/// Extracted APK signing identity and verification metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApkSignatureInfo {
    pub sig_sha256: String,
    pub source: String,
    pub verified: bool,
}

/// Enforces `AntiCheatPolicyGate` to ensure original APK signatures are preserved
/// and never mutated or re-signed.
pub fn ensure_signature_preservation_allowed() -> Result<(), PackageError> {
    AntiCheatPolicyGate::evaluate(PolicyAction::AuthorizedRootOp)?;
    Ok(())
}

/// Explicitly rejects any attempt to mutate or re-sign an APK signature (`ExitCode::PolicyViolation = 3`).
pub fn reject_signature_mutation() -> Result<(), PackageError> {
    AntiCheatPolicyGate::evaluate(PolicyAction::SignatureModification)?;
    Ok(())
}

/// Extracts and verifies the APK signature from raw APK bytes.
///
/// - Validates the ZIP structure using `module_engine::zip_extract::validate_zip_bytes`
///   (blocking path traversal, absolute paths, and symlinks with `ExitCode::PolicyViolation`).
/// - If `META-INF/MANIFEST.MF` contains `SHA-256-Digest` entries (hex or base64), verifies that
///   archive entries match their declared digests; any mismatch returns `PackageError::PolicyViolation`.
/// - Derives `sig_sha256` from `META-INF/*.RSA` / `*.DSA` / `*.EC` / `CERT.SF` / `APK Sig Block 42`,
///   or falls back to the SHA-256 of the `META-INF/` signature block or archive bytes if unsigned.
pub fn extract_apk_signature(apk_bytes: &[u8]) -> Result<ApkSignatureInfo, PackageError> {
    ensure_signature_preservation_allowed()?;

    let limits = ZipLimits::default();
    let _entries = validate_zip_bytes(apk_bytes, &limits)?;

    let tmp = TempDir::new()?;
    extract_zip_bytes_safe(apk_bytes, tmp.path(), &limits)?;

    // Check META-INF/MANIFEST.MF integrity if present
    let manifest_mf = tmp.path().join("META-INF").join("MANIFEST.MF");
    if manifest_mf.is_file() {
        verify_manifest_mf_digests(&manifest_mf, tmp.path())?;
    }

    // Look for v1 certificate files in META-INF/
    let meta_inf = tmp.path().join("META-INF");
    if meta_inf.is_dir() {
        let mut cert_files = Vec::new();
        for entry in fs::read_dir(&meta_inf)? {
            let entry = entry?;
            let path = entry.path();
            if path.is_file() {
                if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                    let upper = ext.to_ascii_uppercase();
                    if upper == "RSA" || upper == "DSA" || upper == "EC" {
                        cert_files.push(path);
                    }
                }
            }
        }
        cert_files.sort();
        if let Some(cert_path) = cert_files.first() {
            let cert_bytes = fs::read(cert_path)?;
            let sig_sha256 = sha256_hex(&cert_bytes);
            return Ok(ApkSignatureInfo {
                sig_sha256,
                source: cert_path
                    .file_name()
                    .map(|n| format!("META-INF/{}", n.to_string_lossy()))
                    .unwrap_or_else(|| "META-INF/CERT".to_string()),
                verified: true,
            });
        }

        // Fallback to CERT.SF / SIGNATURE.SF if no .RSA/.DSA/.EC file
        for sf_name in ["CERT.SF", "SIGNATURE.SF"] {
            let sf_path = meta_inf.join(sf_name);
            if sf_path.is_file() {
                let sf_bytes = fs::read(&sf_path)?;
                return Ok(ApkSignatureInfo {
                    sig_sha256: sha256_hex(&sf_bytes),
                    source: format!("META-INF/{sf_name}"),
                    verified: true,
                });
            }
        }
    }

    // Check for APK Signature Scheme v2/v3 magic ("APK Sig Block 42")
    if let Some(block_sig) = find_apk_sig_block_v2(apk_bytes) {
        return Ok(ApkSignatureInfo {
            sig_sha256: sha256_hex(block_sig),
            source: "APK_SIG_BLOCK_V2".to_string(),
            verified: true,
        });
    }

    // Unsigned / synthetic test APK fallback: hash the full archive bytes
    Ok(ApkSignatureInfo {
        sig_sha256: sha256_hex(apk_bytes),
        source: "archive_sha256".to_string(),
        verified: false,
    })
}

/// Verifies that `actual_sig` matches `expected_sig`. Returns `ExitCode::PolicyViolation` (3) on mismatch.
pub fn verify_matching_signature(
    expected_sig: &str,
    actual_sig: &str,
    context: &str,
) -> Result<(), PackageError> {
    if expected_sig != actual_sig {
        return Err(PackageError::PolicyViolation(format!(
            "APK signature mismatch ({context}): expected '{expected_sig}', got '{actual_sig}'"
        )));
    }
    Ok(())
}

fn find_apk_sig_block_v2(data: &[u8]) -> Option<&[u8]> {
    const MAGIC: &[u8; 16] = b"APK Sig Block 42";
    const EOCD_SIG: [u8; 4] = [0x50, 0x4b, 0x05, 0x06];
    if data.len() < 22 {
        return None;
    }
    let min_eocd = data.len().saturating_sub(22 + 65535);
    let mut eocd_pos = None;
    for pos in (min_eocd..=data.len() - 22).rev() {
        if data[pos..pos + 4] == EOCD_SIG {
            let comment_len = u16::from_le_bytes([data[pos + 20], data[pos + 21]]) as usize;
            if pos + 22 + comment_len == data.len() {
                eocd_pos = Some(pos);
                break;
            }
        }
    }
    let eocd_pos = eocd_pos?;
    let cd_offset = u32::from_le_bytes([
        data[eocd_pos + 16],
        data[eocd_pos + 17],
        data[eocd_pos + 18],
        data[eocd_pos + 19],
    ]) as usize;
    if cd_offset < 32 || cd_offset > eocd_pos {
        return None;
    }
    if &data[cd_offset - 16..cd_offset] != MAGIC {
        return None;
    }
    let footer_size = u64::from_le_bytes(data[cd_offset - 24..cd_offset - 16].try_into().ok()?);
    let footer_size_usize = usize::try_from(footer_size).ok()?;
    let block_start = cd_offset.checked_sub(8)?.checked_sub(footer_size_usize)?;
    if block_start + 8 > cd_offset - 24 {
        return None;
    }
    let header_size = u64::from_le_bytes(data[block_start..block_start + 8].try_into().ok()?);
    if header_size != footer_size {
        return None;
    }
    Some(&data[block_start..cd_offset])
}

fn validate_manifest_rel_path(rel_name: &str) -> Result<(), PackageError> {
    if rel_name.is_empty()
        || rel_name.starts_with('/')
        || rel_name.starts_with('\\')
        || rel_name.contains('\\')
        || rel_name.contains('\0')
    {
        return Err(PackageError::PolicyViolation(format!(
            "APK tampered: unsafe path '{rel_name}' in MANIFEST.MF"
        )));
    }
    for comp in Path::new(rel_name).components() {
        match comp {
            std::path::Component::Normal(_) => {}
            _ => {
                return Err(PackageError::PolicyViolation(format!(
                    "APK tampered: traversal or non-relative path '{rel_name}' in MANIFEST.MF"
                )));
            }
        }
    }
    Ok(())
}

fn decode_base64_bytes(input: &str) -> Option<Vec<u8>> {
    fn val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let cleaned: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if cleaned.is_empty() || cleaned.len() % 4 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity((cleaned.len() / 4) * 3);
    for (idx, chunk) in cleaned.chunks_exact(4).enumerate() {
        let is_last = idx + 1 == cleaned.len() / 4;
        let a = val(chunk[0])?;
        let b = val(chunk[1])?;
        out.push((a << 2) | (b >> 4));
        if chunk[2] == b'=' {
            if !is_last || chunk[3] != b'=' {
                return None;
            }
            break;
        }
        let c = val(chunk[2])?;
        out.push((b << 4) | (c >> 2));
        if chunk[3] == b'=' {
            if !is_last {
                return None;
            }
            break;
        }
        let d = val(chunk[3])?;
        out.push((c << 6) | d);
    }
    Some(out)
}

fn verify_manifest_mf_digests(manifest_path: &Path, root: &Path) -> Result<(), PackageError> {
    let raw_content = fs::read_to_string(manifest_path)?;
    // Unfold JAR/APK MANIFEST.MF continuation lines (leading single space)
    let mut unfolded_lines: Vec<String> = Vec::new();
    for line in raw_content.lines() {
        let line = line.trim_end_matches('\r');
        if let Some(cont) = line.strip_prefix(' ') {
            if let Some(last) = unfolded_lines.last_mut() {
                last.push_str(cont);
                continue;
            }
        }
        unfolded_lines.push(line.to_string());
    }

    let mut declared: BTreeMap<String, String> = BTreeMap::new();
    let mut current_name: Option<String> = None;

    for line in unfolded_lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            current_name = None;
            continue;
        }
        if let Some(name) = trimmed.strip_prefix("Name:") {
            let rel = name.trim().to_string();
            validate_manifest_rel_path(&rel)?;
            current_name = Some(rel);
        } else if let Some(hex) = trimmed.strip_prefix("SHA-256-Digest-Hex:") {
            if let Some(ref name) = current_name {
                declared.insert(name.clone(), hex.trim().to_ascii_lowercase());
            }
        } else if let Some(b64) = trimmed.strip_prefix("SHA-256-Digest:") {
            if let Some(ref name) = current_name {
                let bytes = decode_base64_bytes(b64.trim()).ok_or_else(|| {
                    PackageError::PolicyViolation(format!(
                        "APK tampered: invalid base64 SHA-256-Digest for '{name}'"
                    ))
                })?;
                if bytes.len() != 32 {
                    return Err(PackageError::PolicyViolation(format!(
                        "APK tampered: invalid SHA-256-Digest length for '{name}'"
                    )));
                }
                let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
                declared.insert(name.clone(), hex);
            }
        }
    }

    for (rel_name, expected_hex) in declared {
        validate_manifest_rel_path(&rel_name)?;
        let file_path = root.join(&rel_name);
        if !file_path.is_file() {
            return Err(PackageError::PolicyViolation(format!(
                "APK tampered: entry '{rel_name}' listed in MANIFEST.MF is missing"
            )));
        }
        let bytes = fs::read(&file_path)?;
        let actual_hex = sha256_hex(&bytes);
        if actual_hex != expected_hex {
            return Err(PackageError::PolicyViolation(format!(
                "APK tampered: SHA-256 mismatch for '{rel_name}' (expected {expected_hex}, got {actual_hex})"
            )));
        }
    }

    Ok(())
}
