use crate::error::ModuleError;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Parsed metadata from a conventional `module.prop` file (F-29).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleProp {
    pub id: String,
    pub name: String,
    pub version: String,
    pub version_code: i64,
    pub author: String,
    pub description: String,
    pub dependencies: Vec<String>,
    pub conflicts: Vec<String>,
    pub min_api: Option<u32>,
    pub max_api: Option<u32>,
}

/// Validates that a module identifier is safe for filesystem and database keys.
pub fn validate_module_id(id: &str) -> Result<(), ModuleError> {
    if id.is_empty()
        || id == "."
        || id == ".."
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-')
    {
        return Err(ModuleError::Validation(format!(
            "invalid module id '{id}': must be non-empty and contain only [A-Za-z0-9._-]"
        )));
    }
    Ok(())
}

fn parse_id_list(raw: &str) -> Result<Vec<String>, ModuleError> {
    let mut out = Vec::new();
    for token in raw.split(|c: char| c == ',' || c.is_ascii_whitespace()) {
        let trimmed = token.trim();
        if trimmed.is_empty() {
            continue;
        }
        validate_module_id(trimmed)?;
        if !out.iter().any(|existing| existing == trimmed) {
            out.push(trimmed.to_string());
        }
    }
    Ok(out)
}

impl ModuleProp {
    pub fn from_file(path: &Path) -> Result<Self, ModuleError> {
        let content = fs::read_to_string(path).map_err(|e| {
            ModuleError::Validation(format!(
                "failed to read module.prop at '{}': {e}",
                path.display()
            ))
        })?;
        Self::parse(&content)
    }

    pub fn parse(content: &str) -> Result<Self, ModuleError> {
        let mut map = BTreeMap::new();
        for (idx, raw_line) in content.lines().enumerate() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                return Err(ModuleError::Validation(format!(
                    "malformed module.prop line {}: missing '='",
                    idx + 1
                )));
            };
            let key = k.trim();
            let val = v.trim();
            if key.is_empty() {
                return Err(ModuleError::Validation(format!(
                    "malformed module.prop line {}: empty key",
                    idx + 1
                )));
            }
            map.insert(key.to_string(), val.to_string());
        }

        let id = map
            .get("id")
            .cloned()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| ModuleError::Validation("module.prop missing required 'id'".into()))?;
        validate_module_id(&id)?;

        let name = map
            .get("name")
            .cloned()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| ModuleError::Validation("module.prop missing required 'name'".into()))?;

        let version = map
            .get("version")
            .cloned()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                ModuleError::Validation("module.prop missing required 'version'".into())
            })?;

        let version_code_str = map
            .get("versionCode")
            .map(|s| s.as_str())
            .ok_or_else(|| {
                ModuleError::Validation("module.prop missing required 'versionCode'".into())
            })?;
        let version_code: i64 = version_code_str.parse().map_err(|_| {
            ModuleError::Validation(format!("invalid versionCode '{version_code_str}'"))
        })?;
        if version_code < 0 {
            return Err(ModuleError::Validation(format!(
                "versionCode must be non-negative, got {version_code}"
            )));
        }

        let author = map.get("author").cloned().unwrap_or_default();
        let description = map.get("description").cloned().unwrap_or_default();

        let dependencies = match map.get("dependencies") {
            Some(raw) => parse_id_list(raw)?,
            None => Vec::new(),
        };
        let conflicts = match map.get("conflicts") {
            Some(raw) => parse_id_list(raw)?,
            None => Vec::new(),
        };

        let min_api = match map.get("min_api").or_else(|| map.get("minApi")) {
            Some(raw) if !raw.is_empty() => Some(raw.parse::<u32>().map_err(|_| {
                ModuleError::Validation(format!("invalid min_api '{raw}'"))
            })?),
            _ => None,
        };
        let max_api = match map.get("max_api").or_else(|| map.get("maxApi")) {
            Some(raw) if !raw.is_empty() => Some(raw.parse::<u32>().map_err(|_| {
                ModuleError::Validation(format!("invalid max_api '{raw}'"))
            })?),
            _ => None,
        };

        if let (Some(min_v), Some(max_v)) = (min_api, max_api) {
            if min_v > max_v {
                return Err(ModuleError::Validation(format!(
                    "min_api ({min_v}) cannot exceed max_api ({max_v})"
                )));
            }
        }

        Ok(Self {
            id,
            name,
            version,
            version_code,
            author,
            description,
            dependencies,
            conflicts,
            min_api,
            max_api,
        })
    }
}

/// Discovered layout of an unpacked module directory (F-29).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleStructure {
    pub root: PathBuf,
    pub has_system: bool,
    pub has_customize_sh: bool,
    pub has_post_fs_data_sh: bool,
    pub has_service_sh: bool,
    pub has_system_prop: bool,
    pub has_uninstall_sh: bool,
    pub is_disabled: bool,
    pub is_removed: bool,
    pub system_files: Vec<PathBuf>,
}

impl ModuleStructure {
    pub fn inspect(module_dir: &Path) -> Result<Self, ModuleError> {
        if !module_dir.is_dir() {
            return Err(ModuleError::Validation(format!(
                "module directory '{}' does not exist",
                module_dir.display()
            )));
        }

        let prop_path = module_dir.join("module.prop");
        if !prop_path.is_file() {
            return Err(ModuleError::Validation(format!(
                "module directory '{}' is missing module.prop",
                module_dir.display()
            )));
        }

        let system_dir = module_dir.join("system");
        let has_system = system_dir.is_dir();
        let mut system_files = Vec::new();
        if has_system {
            collect_system_files(&system_dir, &system_dir, &mut system_files)?;
            system_files.sort();
        }

        Ok(Self {
            root: module_dir.to_path_buf(),
            has_system,
            has_customize_sh: module_dir.join("customize.sh").is_file(),
            has_post_fs_data_sh: module_dir.join("post-fs-data.sh").is_file(),
            has_service_sh: module_dir.join("service.sh").is_file(),
            has_system_prop: module_dir.join("system.prop").is_file(),
            has_uninstall_sh: module_dir.join("uninstall.sh").is_file(),
            is_disabled: module_dir.join("disable").exists(),
            is_removed: module_dir.join("remove").exists(),
            system_files,
        })
    }
}

fn collect_system_files(
    base: &Path,
    dir: &Path,
    out: &mut Vec<PathBuf>,
) -> Result<(), ModuleError> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let meta = fs::symlink_metadata(entry.path())?;
        if meta.file_type().is_symlink() {
            return Err(ModuleError::PolicyViolation(format!(
                "symlink forbidden inside module system/: '{}'",
                entry.path().display()
            )));
        }
        if meta.is_dir() {
            collect_system_files(base, &entry.path(), out)?;
        } else if meta.is_file() {
            let rel = entry
                .path()
                .strip_prefix(base)
                .map_err(|e| ModuleError::Validation(e.to_string()))?
                .to_path_buf();
            out.push(rel);
        }
    }
    Ok(())
}
