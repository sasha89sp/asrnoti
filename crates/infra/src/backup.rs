use crate::atomic_fs::{resolve_confined_path, write_atomic, FsError};
use crate::crypto::{CryptoError, CryptoVault};
use crate::storage::{BackupManifest, NoteStore, StorageError, CURRENT_SCHEMA_VERSION};
use crate::webdav_client::{WebDavClient, WebDavError};
use chrono::{Local, Utc};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use thiserror::Error;
use voicenote_core::WebDavConfig;

const VNBAK_MAGIC: &[u8; 6] = b"VNBAK1";

#[derive(Debug, Error)]
pub enum BackupError {
    #[error("Filesystem error: {0}")]
    Fs(#[from] FsError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Storage error: {0}")]
    Storage(#[from] StorageError),
    #[error("Crypto error: {0}")]
    Crypto(#[from] CryptoError),
    #[error("WebDAV error: {0}")]
    WebDav(#[from] WebDavError),
    #[error("Serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Некорректный формат архива .vnbak")]
    InvalidArchive,
    #[error("Для расшифровки этого .vnbak требуется разблокировать хранилище (мастер-пароль)")]
    VaultLocked,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BackupPayload {
    schema_version: u32,
    created_at_ms: i64,
    encrypted: bool,
    db_snapshot_bytes: Vec<u8>,
    config_json: Option<Vec<u8>>,
    vault_meta_json: Option<Vec<u8>>,
}

/// Creates a consistent SQLite snapshot (`VACUUM INTO`), bundles config & vault metadata,
/// encrypts with AES-256-GCM when unlocked, writes atomically to `UserData/backups/`, and rotates old backups.
pub fn create_vnbak_backup(
    store: &dyn NoteStore,
    backups_dir: &Path,
    config_path: &Path,
    vault_meta_path: &Path,
    vault: Option<&CryptoVault>,
    max_local_backups: usize,
) -> Result<BackupManifest, BackupError> {
    fs::create_dir_all(backups_dir)?;
    let stamp = Local::now().format("%Y%m%d_%H%M%S");
    let file_name = format!("voicenote_{stamp}.vnbak");
    let tmp_db = backups_dir.join(format!(".snapshot_{stamp}.db"));

    store.snapshot_to(&tmp_db)?;
    let db_bytes = fs::read(&tmp_db)?;
    let _ = fs::remove_file(&tmp_db);

    let config_json = fs::read(config_path).ok();
    let vault_meta_json = fs::read(vault_meta_path).ok();
    let created_at_ms = Utc::now().timestamp_millis();

    let inner = BackupPayload {
        schema_version: CURRENT_SCHEMA_VERSION,
        created_at_ms,
        encrypted: vault.is_some(),
        db_snapshot_bytes: db_bytes,
        config_json,
        vault_meta_json,
    };
    let serialized = serde_json::to_vec(&inner)?;

    let (flags, body) = match vault {
        Some(v) => (1u8, v.encrypt_bytes(&serialized)?),
        None => (0u8, serialized),
    };

    let mut archive = Vec::with_capacity(VNBAK_MAGIC.len() + 1 + body.len());
    archive.extend_from_slice(VNBAK_MAGIC);
    archive.push(flags);
    archive.extend_from_slice(&body);

    let dest = resolve_confined_path(backups_dir, Path::new(&file_name))?;
    write_atomic(&dest, &archive)?;
    rotate_backups(backups_dir, max_local_backups.max(1))?;

    Ok(BackupManifest {
        file_name,
        created_at_ms,
        size_bytes: archive.len() as u64,
        uploaded_to_webdav: false,
        schema_version: CURRENT_SCHEMA_VERSION,
    })
}

/// Lists existing `.vnbak` backups in `UserData/backups/`, sorted newest first.
pub fn list_vnbak_backups(backups_dir: &Path) -> Vec<BackupManifest> {
    let Ok(entries) = fs::read_dir(backups_dir) else {
        return Vec::new();
    };
    let mut items: Vec<BackupManifest> = entries
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            if path.extension().and_then(|x| x.to_str()) != Some("vnbak") {
                return None;
            }
            let meta = e.metadata().ok()?;
            let modified_ms = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            Some(BackupManifest {
                file_name: e.file_name().to_string_lossy().to_string(),
                created_at_ms: modified_ms,
                size_bytes: meta.len(),
                uploaded_to_webdav: false,
                schema_version: CURRENT_SCHEMA_VERSION,
            })
        })
        .collect();
    items.sort_by(|a, b| b.file_name.cmp(&a.file_name));
    items
}

/// Verifies, decrypts, and restores a `.vnbak` snapshot atomically into `db_path`, `config_path`, and `vault_meta_path`.
pub fn restore_vnbak_backup(
    backups_dir: &Path,
    file_name: &str,
    db_path: &Path,
    config_path: &Path,
    vault_meta_path: &Path,
    vault: Option<&CryptoVault>,
) -> Result<u32, BackupError> {
    let source = resolve_confined_path(backups_dir, Path::new(file_name))?;
    let raw = fs::read(&source)?;
    if raw.len() <= VNBAK_MAGIC.len() + 1 || &raw[..VNBAK_MAGIC.len()] != VNBAK_MAGIC {
        return Err(BackupError::InvalidArchive);
    }
    let encrypted_flag = raw[VNBAK_MAGIC.len()];
    let body = &raw[VNBAK_MAGIC.len() + 1..];

    let plaintext = if encrypted_flag == 1 {
        let Some(v) = vault else {
            return Err(BackupError::VaultLocked);
        };
        v.decrypt_bytes(body)?
    } else {
        body.to_vec()
    };

    let payload: BackupPayload = serde_json::from_slice(&plaintext)?;
    if payload.db_snapshot_bytes.is_empty() {
        return Err(BackupError::InvalidArchive);
    }

    remove_sqlite_sidecars(db_path);
    write_atomic(db_path, &payload.db_snapshot_bytes)?;
    remove_sqlite_sidecars(db_path);
    if let Some(cfg) = &payload.config_json {
        write_atomic(config_path, cfg)?;
    }
    if let Some(meta) = &payload.vault_meta_json {
        write_atomic(vault_meta_path, meta)?;
    }
    Ok(payload.schema_version)
}

fn remove_sqlite_sidecars(db_path: &Path) {
    for suffix in ["-wal", "-shm"] {
        let mut os = db_path.as_os_str().to_os_string();
        os.push(suffix);
        let sidecar = PathBuf::from(os);
        if sidecar.exists() {
            let _ = fs::remove_file(&sidecar);
        }
    }
}

/// Uploads a `.vnbak` file to WebDAV (`backups/<file_name>`) and rotates remote backups.
pub fn upload_vnbak_to_webdav(
    backups_dir: &Path,
    file_name: &str,
    config: &WebDavConfig,
    password: &str,
    proxy_url: &str,
) -> Result<(), BackupError> {
    let source = resolve_confined_path(backups_dir, Path::new(file_name))?;
    let bytes = fs::read(&source)?;
    let client = WebDavClient::new(config, password, proxy_url)?;
    client.ensure_dir("")?;
    client.ensure_dir("backups")?;
    client.put_bytes(&format!("backups/{file_name}"), &bytes)?;

    let keep = usize::from(config.backup_retention_count.max(1));
    if let Ok(mut remote_files) = client.list_files("backups") {
        remote_files.retain(|f| f.ends_with(".vnbak"));
        remote_files.sort();
        while remote_files.len() > keep {
            if let Some(oldest) = remote_files.first().cloned() {
                let _ = client.delete(&format!("backups/{oldest}"));
                remote_files.remove(0);
            }
        }
    }
    Ok(())
}

fn rotate_backups(backups_dir: &Path, keep: usize) -> Result<(), BackupError> {
    let mut files: Vec<PathBuf> = fs::read_dir(backups_dir)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|x| x.to_str()) == Some("vnbak"))
        .collect();
    files.sort();
    while files.len() > keep {
        if let Some(oldest) = files.first().cloned() {
            let _ = fs::remove_file(oldest);
            files.remove(0);
        }
    }
    Ok(())
}
