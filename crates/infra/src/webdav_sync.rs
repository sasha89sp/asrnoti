use crate::crypto::{CryptoError, CryptoVault};
use crate::table_sync::{sync_tables_chunked, TableSyncOutcome};
use crate::vault_manager::{
    decode_integrity_from_header, encode_integrity_into_header, VaultHeader,
};
use crate::webdav_blobs::{
    read_remote_vault_header, sync_blobs, sync_vault_meta, upload_vault_header,
};
use crate::webdav_client::{WebDavClient, WebDavError};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use thiserror::Error;
use voicenote_core::{
    compute_integrity_summary_full, merge_notes, merge_portable_configs, ConfigMergeOutcome,
    IntegritySummary, MergeOutcome, Note, Notebook, PortableSyncConfig, Sheet, SyncState,
    WebDavConfig, Workbook,
};

const LEASE_PATH: &str = "locks/sync.lease";
const CONFIG_OBJECT_ID: &str = "app_config";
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
    Config(PortableSyncConfig),
    Tombstone { id: String, deleted_at_ms: i64 },
}

#[derive(Debug, Clone)]
pub struct ConflictRecord {
    pub local: Note,
    pub remote: Note,
}

#[derive(Debug, Clone, Default)]
pub struct TableSyncPayload {
    pub workbooks: Vec<voicenote_core::Workbook>,
    pub sheets: Vec<voicenote_core::Sheet>,
    pub profiles: Vec<voicenote_core::AiParsingProfile>,
    pub custom_commands: Vec<voicenote_core::AiCustomCommand>,
}

#[derive(Debug, Clone, Default)]
pub struct SyncOutcome {
    pub new_rev: u64,
    pub pushed_notes: usize,
    pub pulled_notes: usize,
    pub pulled_notebooks: usize,
    pub synced_blobs: usize,
    pub pushed_config: bool,
    pub pulled_config: bool,
    pub updated_config: Option<PortableSyncConfig>,
    pub adopted_vault_meta: Option<Vec<u8>>,
    pub deleted_note_ids: Vec<String>,
    pub updated_notes: Vec<Note>,
    pub updated_notebooks: Vec<Notebook>,
    pub conflicts: Vec<ConflictRecord>,
    pub table_sync: TableSyncOutcome,
    pub remote_integrity: Option<IntegritySummary>,
    pub synced_integrity: Option<IntegritySummary>,
}

/// Fetches only the remote `db/vault.meta` integrity summary without mutating WebDAV.
pub fn fetch_remote_integrity(
    config: &WebDavConfig,
    password: &str,
    proxy_url: &str,
    vault: Option<&CryptoVault>,
) -> Result<Option<IntegritySummary>, SyncError> {
    let client = WebDavClient::new(config, password, proxy_url)?;
    let Some(header) = read_remote_vault_header(&client)? else {
        return Ok(None);
    };
    Ok(decode_integrity_from_header(&header, vault))
}

/// Runs bidirectional WebDAV synchronization with lock/lease protection, AES-256-GCM E2EE (`<uuid>.enc`),
/// binary `blobs/` sync, per-sheet table chunks (`sheet_<uuid>.enc`), `db/vault.meta` sharing, tombstones, and deterministic `rev`/`seq` merging.
#[allow(clippy::too_many_arguments)]
pub fn run_bidirectional_sync(
    config: &WebDavConfig,
    password: &str,
    proxy_url: &str,
    device_id: &str,
    local_rev: u64,
    local_config: &PortableSyncConfig,
    local_notebooks: &[Notebook],
    local_notes: &[Note],
    local_tombstones: &[(String, i64)],
    local_tables: &TableSyncPayload,
    blobs_dir: &Path,
    local_vault_meta: Option<&[u8]>,
    vault: Option<&CryptoVault>,
) -> Result<SyncOutcome, SyncError> {
    let client = WebDavClient::new(config, password, proxy_url)?;
    client.ensure_dir("")?;
    client.ensure_dir("objects")?;
    client.ensure_dir("locks")?;

    let adopted_vault_meta = sync_vault_meta(&client, local_vault_meta)?;
    if config.e2ee_enabled && vault.is_none() {
        if let Some(meta) = adopted_vault_meta {
            return Ok(SyncOutcome {
                new_rev: local_rev.max(1),
                adopted_vault_meta: Some(meta),
                ..Default::default()
            });
        }
        return Err(SyncError::VaultLocked);
    }

    acquire_lease(&client, device_id)?;
    let result = sync_inner(
        &client,
        config.e2ee_enabled,
        local_rev,
        local_config,
        local_notebooks,
        local_notes,
        local_tombstones,
        local_tables,
        blobs_dir,
        local_vault_meta,
        adopted_vault_meta,
        vault,
    );
    let _ = client.delete(LEASE_PATH);
    result
}

#[allow(clippy::too_many_arguments)]
fn sync_inner(
    client: &WebDavClient,
    e2ee: bool,
    local_rev: u64,
    local_config: &PortableSyncConfig,
    local_notebooks: &[Notebook],
    local_notes: &[Note],
    local_tombstones: &[(String, i64)],
    local_tables: &TableSyncPayload,
    blobs_dir: &Path,
    local_vault_meta: Option<&[u8]>,
    adopted_vault_meta: Option<Vec<u8>>,
    vault: Option<&CryptoVault>,
) -> Result<SyncOutcome, SyncError> {
    let mut outcome = SyncOutcome {
        new_rev: local_rev.max(1),
        adopted_vault_meta,
        ..Default::default()
    };

    let remote_files = client.list_files("objects")?;
    let mut remote_notes: HashMap<String, Note> = HashMap::new();
    let mut remote_notebooks: HashMap<String, Notebook> = HashMap::new();
    let mut remote_tombstones: HashMap<String, i64> = HashMap::new();
    let mut remote_config: Option<PortableSyncConfig> = None;

    for file_name in &remote_files {
        if file_name.starts_with("wb_")
            || file_name.starts_with("sheet_")
            || file_name.starts_with("aiprofile_")
            || file_name.starts_with("aicmd_")
        {
            continue;
        }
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
                SyncEnvelope::Config(cfg) => {
                    remote_config = Some(cfg);
                }
                SyncEnvelope::Tombstone { id, deleted_at_ms } => {
                    remote_tombstones
                        .entry(id)
                        .and_modify(|prev| *prev = (*prev).max(deleted_at_ms))
                        .or_insert(deleted_at_ms);
                }
            }
        }
    }

    // 0. Propagate local permanent-deletion tombstones to WebDAV
    let mut tomb_map: HashMap<String, i64> = remote_tombstones.clone();
    for (tid, l_ts) in local_tombstones {
        let should_push_tomb = remote_tombstones.get(tid).map(|r_ts| *l_ts > *r_ts).unwrap_or(true);
        if should_push_tomb {
            upload_envelope(
                client,
                e2ee,
                vault,
                &format!("tomb_{tid}"),
                &SyncEnvelope::Tombstone {
                    id: tid.clone(),
                    deleted_at_ms: *l_ts,
                },
            )?;
            let _ = client.delete(&format!("objects/{tid}.enc"));
            let _ = client.delete(&format!("objects/{tid}.json"));
        }
        tomb_map
            .entry(tid.clone())
            .and_modify(|prev| *prev = (*prev).max(*l_ts))
            .or_insert(*l_ts);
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

    // 2. Deterministic rev/seq merge for notes + tombstone enforcement
    let mut handled_ids = HashSet::new();
    let mut active_notes_for_blobs: Vec<Note> = Vec::new();

    for l_note in local_notes {
        handled_ids.insert(l_note.id.clone());
        if let Some(&del_ts) = tomb_map.get(&l_note.id) {
            if del_ts >= l_note.user_updated_time {
                outcome.deleted_note_ids.push(l_note.id.clone());
                continue;
            }
        }
        active_notes_for_blobs.push(l_note.clone());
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
                    active_notes_for_blobs.push(accepted.clone());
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
            if let Some(&del_ts) = tomb_map.get(&id) {
                if del_ts >= r_note.user_updated_time {
                    continue;
                }
            }
            r_note.sync_state = SyncState::Synced;
            r_note.is_conflict = false;
            active_notes_for_blobs.push(r_note.clone());
            outcome.updated_notes.push(r_note);
            outcome.pulled_notes += 1;
        }
    }

    // 3. Deterministic config_rev counter merge for portable settings
    match remote_config {
        Some(r_cfg) => match merge_portable_configs(local_config, &r_cfg) {
            ConfigMergeOutcome::AcceptRemote(accepted) => {
                outcome.updated_config = Some(accepted);
                outcome.pulled_config = true;
            }
            ConfigMergeOutcome::KeepLocal if local_config != &r_cfg => {
                upload_envelope(
                    client,
                    e2ee,
                    vault,
                    CONFIG_OBJECT_ID,
                    &SyncEnvelope::Config(local_config.clone()),
                )?;
                outcome.pushed_config = true;
            }
            ConfigMergeOutcome::KeepLocal => {}
        },
        None if local_config.config_rev > 0 => {
            upload_envelope(
                client,
                e2ee,
                vault,
                CONFIG_OBJECT_ID,
                &SyncEnvelope::Config(local_config.clone()),
            )?;
            outcome.pushed_config = true;
        }
        None => {}
    }

    // 4. Sync referenced encrypted binary blobs (audio & resources)
    outcome.synced_blobs = sync_blobs(client, blobs_dir, &active_notes_for_blobs, e2ee, vault)?;

    // 4b. Sync table workbooks, per-sheet deflate+E2EE chunks, and AI parsing profiles
    outcome.table_sync = sync_tables_chunked(
        client,
        &remote_files,
        e2ee,
        vault,
        &local_tables.workbooks,
        &local_tables.sheets,
        &local_tables.profiles,
        &local_tables.custom_commands,
    )?;

    // 5. Compute deterministic post-sync integrity summary & persist to cloud db/vault.meta
    let mut final_nb_map: HashMap<String, Notebook> = local_notebooks
        .iter()
        .map(|nb| (nb.id.clone(), nb.clone()))
        .collect();
    for nb in &outcome.updated_notebooks {
        final_nb_map.insert(nb.id.clone(), nb.clone());
    }
    let deleted_set: HashSet<&str> = outcome.deleted_note_ids.iter().map(|s| s.as_str()).collect();
    let mut final_note_map: HashMap<String, Note> = local_notes
        .iter()
        .filter(|n| !deleted_set.contains(n.id.as_str()))
        .map(|n| (n.id.clone(), n.clone()))
        .collect();
    for n in &outcome.updated_notes {
        if !deleted_set.contains(n.id.as_str()) {
            final_note_map.insert(n.id.clone(), n.clone());
        }
    }
    let merged_nbs: Vec<Notebook> = final_nb_map.into_values().collect();
    let merged_notes: Vec<Note> = final_note_map.into_values().collect();
    let mut final_wb_map: HashMap<String, Workbook> = local_tables
        .workbooks
        .iter()
        .map(|w| (w.id.clone(), w.clone()))
        .collect();
    for w in &outcome.table_sync.updated_workbooks {
        final_wb_map.insert(w.id.clone(), w.clone());
    }
    let mut final_sh_map: HashMap<String, Sheet> = local_tables
        .sheets
        .iter()
        .map(|sh| (sh.id.clone(), sh.clone()))
        .collect();
    for sh in &outcome.table_sync.updated_sheets {
        final_sh_map.insert(sh.id.clone(), sh.clone());
    }
    let merged_wbs: Vec<Workbook> = final_wb_map.into_values().collect();
    let merged_sheets: Vec<Sheet> = final_sh_map.into_values().collect();
    let summary = compute_integrity_summary_full(&merged_nbs, &merged_notes, &merged_wbs, &merged_sheets);

    let mut header = read_remote_vault_header(client)?
        .or_else(|| {
            local_vault_meta.and_then(|b| serde_json::from_slice::<VaultHeader>(b).ok())
        })
        .unwrap_or_default();
    header.rev = header.rev.max(outcome.new_rev);
    header.updated_at_ms = Utc::now().timestamp_millis();
    encode_integrity_into_header(&mut header, &summary, if e2ee { vault } else { None });
    let _ = upload_vault_header(client, &header);

    outcome.synced_integrity = Some(summary.clone());
    outcome.remote_integrity = Some(summary);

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
