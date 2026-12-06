use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum FsError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Path escapes base directory boundary: {0}")]
    PathEscape(String),
    #[error("Database schema v{found} is newer than supported v{supported}; upgrade VoiceNote first")]
    DowngradeBlocked { found: u32, supported: u32 },
    #[error("UserData created by newer VoiceNote v{found} (current v{current}); upgrade VoiceNote first")]
    AppDowngradeBlocked { found: String, current: String },
}

/// Safely resolves a relative sub-path strictly inside `base_dir`, blocking traversal (`..`, prefixes, root).
pub fn resolve_confined_path(base_dir: &Path, relative: &Path) -> Result<PathBuf, FsError> {
    let mut normalized = PathBuf::new();
    for comp in relative.components() {
        match comp {
            Component::Normal(part) => normalized.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(FsError::PathEscape(relative.display().to_string()));
            }
        }
    }
    Ok(base_dir.join(normalized))
}

/// Writes bytes atomically via a temporary sibling file (`sync_all` + `rename`).
pub fn write_atomic(target: &Path, data: &[u8]) -> Result<(), FsError> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp_name = format!(
        ".{}.tmp",
        target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("voicenote")
    );
    let tmp_path = target.with_file_name(tmp_name);
    {
        let mut file = File::create(&tmp_path)?;
        file.write_all(data)?;
        file.sync_all()?;
    }
    if target.exists() {
        let _ = fs::remove_file(target);
    }
    fs::rename(&tmp_path, target)?;
    Ok(())
}

pub fn load_json_or_default<T: DeserializeOwned + Default>(path: &Path) -> Result<T, FsError> {
    if !path.exists() {
        return Ok(T::default());
    }
    let raw = fs::read_to_string(path)?;
    Ok(serde_json::from_str(&raw)?)
}

pub fn save_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<(), FsError> {
    let json = serde_json::to_vec_pretty(value)?;
    write_atomic(path, &json)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionMeta {
    pub app_version: String,
    pub schema_version: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchemaCompatibility {
    FreshInstall,
    UpToDate,
    NeedsBackupAndUpgrade,
}

fn parse_semver_tuple(ver: &str) -> Option<(u32, u32, u32)> {
    let clean = ver.trim().trim_start_matches('v').split('-').next()?;
    let mut parts = clean.split('.').filter_map(|p| p.parse::<u32>().ok());
    Some((parts.next()?, parts.next().unwrap_or(0), parts.next().unwrap_or(0)))
}

/// Guards against launching an older binary over newer data and signals when an upgrade auto-backup is needed.
pub fn check_schema_compatibility(
    meta_path: &Path,
    current_app_version: &str,
    supported_schema_version: u32,
) -> Result<SchemaCompatibility, FsError> {
    if !meta_path.exists() {
        return Ok(SchemaCompatibility::FreshInstall);
    }
    let raw = fs::read_to_string(meta_path)?;
    let stored: VersionMeta = serde_json::from_str(&raw)?;
    if stored.schema_version > supported_schema_version {
        return Err(FsError::DowngradeBlocked {
            found: stored.schema_version,
            supported: supported_schema_version,
        });
    }
    if let (Some(found_ver), Some(cur_ver)) = (
        parse_semver_tuple(&stored.app_version),
        parse_semver_tuple(current_app_version),
    ) {
        if found_ver > cur_ver {
            return Err(FsError::AppDowngradeBlocked {
                found: stored.app_version,
                current: current_app_version.to_string(),
            });
        }
    }
    if stored.schema_version < supported_schema_version
        || stored.app_version != current_app_version
    {
        return Ok(SchemaCompatibility::NeedsBackupAndUpgrade);
    }
    Ok(SchemaCompatibility::UpToDate)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_parent_directory_traversal() {
        let base = Path::new("/tmp/voicenote_base");
        assert!(resolve_confined_path(base, Path::new("../evil.txt")).is_err());
        let ok = resolve_confined_path(base, Path::new("blobs/a.enc")).unwrap();
        assert_eq!(ok, base.join("blobs/a.enc"));
    }
}
