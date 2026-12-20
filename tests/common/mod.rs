#![allow(dead_code)]

use module_engine::zip_extract::crc32;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use tempfile::TempDir;

pub struct TestHarness {
    pub _root: TempDir,
    pub data_home: PathBuf,
    pub runtime_dir: PathBuf,
}

impl TestHarness {
    pub fn new() -> Self {
        let root = TempDir::new().expect("create tempdir");
        let data_home = root.path().join("xdg_data");
        let runtime_dir = root.path().join("xdg_runtime");
        fs::create_dir_all(&data_home).unwrap();
        fs::create_dir_all(&runtime_dir).unwrap();
        Self {
            _root: root,
            data_home,
            runtime_dir,
        }
    }

    pub fn anr_bin() -> &'static str {
        env!("CARGO_BIN_EXE_anr")
    }

    pub fn run_anr(&self, args: &[&str]) -> Output {
        Command::new(Self::anr_bin())
            .args(args)
            .env("XDG_DATA_HOME", &self.data_home)
            .env("XDG_RUNTIME_DIR", &self.runtime_dir)
            .env_remove("ANR_DATA_DIR")
            .output()
            .expect("failed to execute anr binary")
    }

    pub fn run_anr_json(&self, args: &[&str]) -> (i32, Value, String) {
        let mut full_args = vec!["--json"];
        full_args.extend_from_slice(args);
        let out = self.run_anr(&full_args);
        let code = out.status.code().unwrap_or(-1);
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        let stderr = String::from_utf8_lossy(&out.stderr).to_string();
        let val = if !stdout.trim().is_empty() {
            serde_json::from_str(&stdout).unwrap_or_else(|e| {
                panic!("invalid JSON on stdout ({e}):\nstdout={stdout}\nstderr={stderr}")
            })
        } else if !stderr.trim().is_empty() {
            serde_json::from_str(&stderr).unwrap_or(Value::Null)
        } else {
            Value::Null
        };
        (code, val, stderr)
    }

    pub fn work_path(&self, rel: &str) -> PathBuf {
        self._root.path().join(rel)
    }
}

impl Drop for TestHarness {
    fn drop(&mut self) {
        // Ensure any spawned daemon in this isolated runtime_dir is stopped cleanly
        let _ = self.run_anr(&["policy-service", "stop"]);
    }
}

pub fn build_zip_with_modes(entries: &[(&str, &[u8], u32)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut cd = Vec::new();
    for (name, data, unix_mode) in entries {
        let local_off = out.len() as u32;
        let name_bytes = name.as_bytes();
        let crc = crc32(data);
        let size = data.len() as u32;

        // Local File Header
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);

        // Central Directory Header
        cd.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        cd.extend_from_slice(&0x031Eu16.to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&crc.to_le_bytes());
        cd.extend_from_slice(&size.to_le_bytes());
        cd.extend_from_slice(&size.to_le_bytes());
        cd.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&(unix_mode << 16).to_le_bytes());
        cd.extend_from_slice(&local_off.to_le_bytes());
        cd.extend_from_slice(name_bytes);
    }

    let cd_off = out.len() as u32;
    let cd_size = cd.len() as u32;
    out.extend_from_slice(&cd);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_off.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

pub fn build_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let with_modes: Vec<(&str, &[u8], u32)> =
        entries.iter().map(|(n, d)| (*n, *d, 0o100644)).collect();
    build_zip_with_modes(&with_modes)
}

mod sign;
pub fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
    fs::write(path, build_zip(entries)).unwrap();
    if path.extension().is_some_and(|e| e == "apk") {
        sign::sign(path, path.to_string_lossy().contains("tampered"));
    }
}
