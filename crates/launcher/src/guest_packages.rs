//! Queries the running Android guest's Package Manager for launchable apps.
use package_manager::PmsPackageEntry;
use std::process::{Command, Stdio};

const INTERNAL_PACKAGES: &[&str] = &["com.android.vending", "com.anr.webui"];

const SCRIPT: &str = r#"export PATH=/system/bin:/vendor/bin
export ANDROID_ROOT=/system ANDROID_DATA=/data ANDROID_ART_ROOT=/apex/com.android.art
export ANDROID_I18N_ROOT=/apex/com.android.i18n ANDROID_TZDATA_ROOT=/apex/com.android.tzdata
export CLASSPATH=/dev/anr-display.jar
while read -r op key value; do
  case "$key" in BOOTCLASSPATH|DEX2OATBOOTCLASSPATH) export "$key=$value";; esac
done < /data/system/environ/classpath
exec app_process /system/bin org.anr.PackageQuery"#;

/// Parses the tab-separated output of `org.anr.PackageQuery`.
pub fn parse_entries(stdout: &str) -> Vec<PmsPackageEntry> {
    let mut entries = Vec::new();
    for line in stdout.lines() {
        let Some(rest) = line.strip_prefix("ANR_PKG\t") else {
            continue;
        };
        let fields: Vec<&str> = rest.split('\t').collect();
        if fields.len() != 6 {
            continue;
        }
        let package_name = fields[0];
        if INTERNAL_PACKAGES.contains(&package_name) {
            continue;
        }
        let Ok(version_code) = fields[1].parse::<i64>() else {
            continue;
        };
        let signature = fields[4];
        if signature.len() != 64 || !signature.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        if fields[5].is_empty() {
            continue;
        }
        entries.push(PmsPackageEntry {
            package_name: package_name.to_string(),
            version_name: fields[2].to_string(),
            version_code,
            apk_path: fields[5].to_string(),
            sig_sha256: signature.to_ascii_lowercase(),
            abi: fields[3].to_string(),
        });
    }
    entries
}

/// Reads launchable apps from a running guest without touching its filesystem.
pub fn query(init_pid: u32) -> Result<Vec<PmsPackageEntry>, String> {
    let output = Command::new("timeout")
        .args(["-k", "1", "15", "nsenter"])
        .args([
            "-t",
            &init_pid.to_string(),
            "-U",
            "-m",
            "-p",
            "-n",
            "-i",
            "-u",
            "--root",
            "--wd=/",
            "-S0",
            "-G0",
            "--",
            "/system/bin/sh",
            "-c",
            SCRIPT,
        ])
        .stdin(Stdio::null())
        .output()
        .map_err(|error| error.to_string())?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        let detail = stderr
            .trim()
            .lines()
            .last()
            .or_else(|| stdout.trim().lines().last())
            .unwrap_or("no output");
        return Err(format!("package query failed: {detail}"));
    }
    Ok(parse_entries(&stdout))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_guest_rows_and_drops_internal_packages() {
        let text = concat!(
            "ANR_PKG\tcom.HoYoverse.hkrpgoversea\t128\t4.8.0\tarm64-v8a\t",
            "cce27d96c3dc9c1e6acd0dd298783536927df36b98763f0952b3e39e0992e035\t",
            "/data/app/base.apk\n",
            "ANR_PKG\tcom.anr.webui\t0\t\tunknown\t",
            "0c31e0e1c2901f84c46f10a88ceaab549d37a5772e5816121bc9b36f819f9c09\t",
            "/data/app/webui/base.apk\n",
            "log line\n",
            "ANR_PKG\tbroken\trow\n",
        );
        let entries = parse_entries(text);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].package_name, "com.HoYoverse.hkrpgoversea");
        assert_eq!(entries[0].version_name, "4.8.0");
        assert_eq!(entries[0].version_code, 128);
        assert_eq!(entries[0].abi, "arm64-v8a");
        assert_eq!(entries[0].apk_path, "/data/app/base.apk");
    }
}
