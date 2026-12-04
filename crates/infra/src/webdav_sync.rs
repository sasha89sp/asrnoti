use crate::crypto::{CryptoError, CryptoVault};
use crate::webdav_client::{WebDavClient, WebDavError};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use thiserror::Error;
use voicenote_core::{merge_notes, MergeOutcome, Note, Notebook, SyncState, WebDavConfig};

const LEASE_PATH: &str = "locks/sync.lease";
const LEASE_TTL_MS: i64 = 120_000;

#[derive(Debug, Error)]
pub enum SyncError {
    #[error("Ошибка WebDAV: {0}")]
    WebDav(#[from] WebDavError),
    #[error("Ошибка шифрования/расшифровки: {0}")]
    Crypto(#[from] CryptoError),
    #[error("Ошибка сериализации синхронизации: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Включено E2EE, но хранилище заблокировано — введите мастер-пароль")]
    VaultLocked,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SyncLease {
    device_id: String,
    acquired_at_ms: i64,
    expires_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind")]
enum SyncEnvelope {
    Note(Note),
    Notebook(Notebook),
}

#[derive(Debug, Clone)]
pub struct ConflictRecord {
    pub local: Note,
    pub remote: Note,
}

#[derive(Debug, Clone, Default)]
pub struct SyncOutcome {
    pub new_rev: u64,
    pub pushed_notes: usize,
    pub pulled_notes: usize,
    pub pulled_notebooks: usize,
    pub updated_notes: Vec<Note>,
    pub updated_notebooks: Vec<Notebook>,
    pub conflicts: Vec<ConflictRecord>,
}

/// Runs bidirectional WebDAV synchronization with lock/lease protection, AES-256-GCM E2EE (`<uuid>.enc`),
/// and deterministic `rev`/`seq` merging via `voicenote_core::merge_notes`.
pub fn run_bidirectional_sync(
    config: &WebDavConfig,
    password: &str,
    proxy_url: &str,
    device_id: &str,
    local_rev: u64,
    local_notebooks: &[Notebook],
    local_notes: &[Note],
    vault: Option<&CryptoVault>,
) -> Result<SyncOutcome, SyncError> {
    if config.e2ee_enabled && vault.is_none() {
        return Err(SyncError::VaultLocked);
    }

    let client = WebDavClient::new(config, password, proxy_url)?;
    client.ensure_dir("")?;
    client.ensure_dir("objects")?;
    client.ensure_dir("locks")?;

    acquire_lease(&client, device_id)?;
    let result = sync_inner(
        &client,
        config.e2ee_enabled,
        local_rev,
        local_notebooks,
        local_notes,
        vault,
    );
    let _ = client.delete(LEASE_PATH);
    result
}

fn sync_inner(
    client: &WebDavClient,
    e2ee: bool,
    local_rev: u64,
    local_notebooks: &[Notebook],
    local_notes: &[Note],
    vault: Option<&CryptoVault>,
) -> Result<SyncOutcome, SyncError> {
    let mut outcome = SyncOutcome {
        new_rev: local_rev.max(1),
        ..Default::default()
    };

    let remote_files = client.list_files("objects")?;
    let mut remote_notes: HashMap<String, Note> = HashMap::new();
    let mut remote_notebooks: HashMap<String, Notebook> = HashMap::new();

    for file_name in &remote_files {
        if !file_name.ends_with(".enc") && !file_name.ends_with(".json") {
            continue;
        }
        let rel = format!("objects/{file_name}");
        let Some(raw) = client.get_bytes(&rel)? else {
            continue;
        };
        let plain = if e2ee || file_name.ends_with(".enc") {
            let v = vault.ok_or(SyncError::VaultLocked)?;
            v.decrypt_bytes(&raw)?
        } else {
            raw
        };
        if let Ok(env) = serde_json::from_slice::<SyncEnvelope>(&plain) {
            match env {
                SyncEnvelope::Note(n) => {
                    outcome.new_rev = outcome.new_rev.max(n.rev);
                    remote_notes.insert(n.id.clone(), n);
                }
                SyncEnvelope::Notebook(nb) => {
                    outcome.new_rev = outcome.new_rev.max(nb.rev);
                    remote_notebooks.insert(nb.id.clone(), nb);
                }
            }
        }
    }

    // 1. Merge notebooks (pull newer remote, push newer local)
    let local_nb_map: HashMap<&str, &Notebook> =
        local_notebooks.iter().map(|nb| (nb.id.as_str(), nb)).collect();
    for (id, r_nb) in &remote_notebooks {
        let should_pull = match local_nb_map.get(id.as_str()) {
            None => true,
            Some(l_nb) => r_nb.user_updated_time > l_nb.user_updated_time,
        };
        if should_pull {
            outcome.updated_notebooks.push(r_nb.clone());
            outcome.pulled_notebooks += 1;
        }
    }
    for l_nb in local_notebooks {
        let needs_push = match remote_notebooks.get(&l_nb.id) {
            None => true,
            Some(r_nb) => l_nb.user_updated_time > r_nb.user_updated_time,
        };
        if needs_push {
            upload_envelope(client, e2ee, vault, &l_nb.id, &SyncEnvelope::Notebook(l_nb.clone()))?;
        }
    }

    // 2. Deterministic rev/seq merge for notes
    let mut handled_ids = std::collections::HashSet::new();

    for l_note in local_notes {
        handled_ids.insert(l_note.id.clone());
        match remote_notes.get(&l_note.id) {
            None => {
                let mut pushed = l_note.clone();
                outcome.new_rev = outcome.new_rev.saturating_add(1);
                pushed.rev = outcome.new_rev;
                pushed.sync_state = SyncState::Synced;
                upload_envelope(client, e2ee, vault, &pushed.id, &SyncEnvelope::Note(pushed.clone()))?;
                outcome.updated_notes.push(pushed);
                outcome.pushed_notes += 1;
            }
            Some(r_note) => match merge_notes(l_note, r_note) {
                MergeOutcome::KeepLocal => {
                    if l_note.sync_state == SyncState::PendingUpload {
                        let mut pushed = l_note.clone();
                        outcome.new_rev = outcome.new_rev.saturating_add(1);
                        pushed.rev = outcome.new_rev;
                        pushed.sync_state = SyncState::Synced;
                        upload_envelope(
                            client,
                            e2ee,
                            vault,
                            &pushed.id,
                            &SyncEnvelope::Note(pushed.clone()),
                        )?;
                        outcome.updated_notes.push(pushed);
                        outcome.pushed_notes += 1;
                    }
                }
                MergeOutcome::AcceptRemote(accepted) => {
                    outcome.updated_notes.push(accepted);
                    outcome.pulled_notes += 1;
                }
                MergeOutcome::Conflict { local, remote } => {
                    outcome.updated_notes.push(local.clone());
                    outcome.conflicts.push(ConflictRecord { local, remote });
                }
            },
        }
    }

    for (id, mut r_note) in remote_notes {
        if !handled_ids.contains(&id) {
            r_note.sync_state = SyncState::Synced;
            r_note.is_conflict = false;
            outcome.updated_notes.push(r_note);
            outcome.pulled_notes += 1;
        }
    }

    Ok(outcome)
}

fn upload_envelope(
    client: &WebDavClient,
    e2ee: bool,
    vault: Option<&CryptoVault>,
    object_id: &str,
    envelope: &SyncEnvelope,
) -> Result<(), SyncError> {
    let serialized = serde_json::to_vec(envelope)?;
    let (ext, payload) = if e2ee {
        let v = vault.ok_or(SyncError::VaultLocked)?;
        ("enc", v.encrypt_bytes(&serialized)?)
    } else {
        ("json", serialized)
    };
    client.put_bytes(&format!("objects/{object_id}.{ext}"), &payload)?;
    Ok(())
}

fn acquire_lease(client: &WebDavClient, device_id: &str) -> Result<(), SyncError> {
    let now = Utc::now().timestamp_millis();
    if let Some(existing_raw) = client.get_bytes(LEASE_PATH)? {
        if let Ok(lease) = serde_json::from_slice::<SyncLease>(&existing_raw) {
            if lease.device_id != device_id && lease.expires_at_ms > now {
                return Err(SyncError::WebDav(WebDavError::LeaseLocked(lease.device_id)));
            }
        }
    }
    let lease = SyncLease {
        device_id: device_id.to_string(),
        acquired_at_ms: now,
        expires_at_ms: now + LEASE_TTL_MS,
    };
    let bytes = serde_json::to_vec(&lease)?;
    client.put_bytes(LEASE_PATH, &bytes)?;
    Ok(())
}
