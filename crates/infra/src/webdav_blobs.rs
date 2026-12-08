use crate::atomic_fs::{resolve_confined_path, write_atomic};
use crate::crypto::CryptoVault;
use crate::webdav_client::WebDavClient;
use crate::webdav_sync::SyncError;
use std::collections::HashSet;
use std::fs;
use std::path::Path;
use voicenote_core::Note;

use crate::vault_manager::VaultHeader;

const REMOTE_VAULT_META_PATH: &str = "db/vault.meta";

/// Synchronizes `db/vault.meta` header so a second device can adopt the remote E2EE header.
pub fn sync_vault_meta(
    client: &WebDavClient,
    local_meta_bytes: Option<&[u8]>,
) -> Result<Option<Vec<u8>>, SyncError> {
    client.ensure_dir("db")?;
    let remote = client.get_bytes(REMOTE_VAULT_META_PATH)?;
    match (remote, local_meta_bytes) {
        (None, Some(local)) if !local.is_empty() => {
            client.put_bytes(REMOTE_VAULT_META_PATH, local)?;
            Ok(None)
        }
        (Some(remote_bytes), None) => Ok(Some(remote_bytes)),
        (Some(remote_bytes), Some(local)) if local.is_empty() => Ok(Some(remote_bytes)),
        _ => Ok(None),
    }
}

/// Reads and parses the cloud `db/vault.meta` manifest if present.
pub fn read_remote_vault_header(client: &WebDavClient) -> Result<Option<VaultHeader>, SyncError> {
    let Some(raw) = client.get_bytes(REMOTE_VAULT_META_PATH)? else {
        return Ok(None);
    };
    Ok(serde_json::from_slice::<VaultHeader>(&raw).ok())
}

/// Uploads an updated `VaultHeader` (including integrity digest) to `db/vault.meta`.
pub fn upload_vault_header(client: &WebDavClient, header: &VaultHeader) -> Result<Vec<u8>, SyncError> {
    client.ensure_dir("db")?;
    let bytes = serde_json::to_vec_pretty(header)?;
    client.put_bytes(REMOTE_VAULT_META_PATH, &bytes)?;
    Ok(bytes)
}

/// Synchronizes referenced encrypted audio/attachment blobs inside remote `blobs/`.
/// Plaintext local WAVs are encrypted on-the-fly before upload when `e2ee` is enabled.
pub fn sync_blobs(
    client: &WebDavClient,
    blobs_dir: &Path,
    notes: &[Note],
    e2ee: bool,
    vault: Option<&CryptoVault>,
) -> Result<usize, SyncError> {
    client.ensure_dir("blobs")?;
    let remote_files: HashSet<String> = client.list_files("blobs")?.into_iter().collect();

    let mut needed: HashSet<String> = HashSet::new();
    for note in notes {
        if let Some(blob) = &note.audio_blob_id {
            if !blob.trim().is_empty() {
                needed.insert(blob.clone());
            }
        }
        for res in &note.resources {
            if !res.encrypted_blob_path.trim().is_empty() {
                needed.insert(res.encrypted_blob_path.clone());
            }
        }
    }

    let mut synced = 0usize;
    for blob_name in &needed {
        let Ok(local_path) = resolve_confined_path(blobs_dir, Path::new(blob_name)) else {
            continue;
        };
        let remote_rel = format!("blobs/{blob_name}");

        if local_path.is_file() && !remote_files.contains(blob_name) {
            if let Ok(raw) = fs::read(&local_path) {
                let payload = if e2ee && raw.len() >= 4 && &raw[0..4] == b"RIFF" {
                    let v = vault.ok_or(SyncError::VaultLocked)?;
                    v.encrypt_bytes(&raw)?
                } else {
                    raw
                };
                client.put_bytes(&remote_rel, &payload)?;
                synced += 1;
            }
        } else if !local_path.is_file() && remote_files.contains(blob_name) {
            if let Some(remote_bytes) = client.get_bytes(&remote_rel)? {
                if write_atomic(&local_path, &remote_bytes).is_ok() {
                    synced += 1;
                }
            }
        }
    }

    Ok(synced)
}
