use crate::error::PackageError;
use crate::apk::apk_limits;
use module_engine::zip_extract::validate_zip_bytes;
use runtime_core::policy::{AntiCheatPolicyGate, PolicyAction};
use serde::{Deserialize, Serialize};
use std::fs;
use tempfile::TempDir;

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

/// Verify the exact bytes against Android API 24+ signing rules. This checks
/// signer continuity, not whether the first signer is the official publisher.
pub fn extract_apk_signature(apk_bytes: &[u8]) -> Result<ApkSignatureInfo, PackageError> {
    ensure_signature_preservation_allowed()?;
    validate_zip_bytes(apk_bytes, &apk_limits())?;
    let tmp = TempDir::new()?;
    let path = tmp.path().join("input.apk");
    fs::write(&path,apk_bytes)?;
    let out = std::process::Command::new("apksigner")
        .args(["verify","--min-sdk-version","24","--print-certs"])
        .arg(path).env("LC_ALL","C").output()
        .map_err(|e|PackageError::PolicyViolation(format!("apksigner unavailable ({e})")))?;
    let report = String::from_utf8_lossy(&out.stdout);
    let mut digests = report.lines().filter_map(|line| {
        if let Some(rest) = line.strip_prefix("Signer #") {
            let (id, digest) = rest.split_once(" certificate SHA-256 digest: ")?;
            return (id == "1").then_some(digest).or(Some(""));
        }
        let (prefix, digest) = line.split_once(" certificate SHA-256 digest: ")?;
        (prefix.ends_with("Signer:") || prefix.ends_with("Signer")).then_some(digest)
    });
    if let Some(digest) = digests.next() {
        if out.status.success() && digests.next().is_none() && digest.len()==64 && digest.bytes().all(|b|b.is_ascii_hexdigit()) {
            return Ok(ApkSignatureInfo{sig_sha256:digest.to_ascii_lowercase(),source:"apksigner".into(),verified:true});
        }
    }
    Err(PackageError::PolicyViolation("expected a valid APK with a single verified signer".into()))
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
