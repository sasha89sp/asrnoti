use chrono::Utc;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use voicenote_core::{generate_joplin_id, AiCustomCommand, AiParsingProfile, Sheet, Workbook};

use crate::crypto::CryptoVault;
use crate::webdav_client::WebDavClient;
use crate::webdav_sync::SyncError;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind")]
enum TableSyncChunk {
    Workbook(Workbook),
    Sheet { sheet: Sheet, origin: String },
    AiProfile(AiParsingProfile),
    AiCustomCmd(AiCustomCommand),
}

#[derive(Debug, Clone, Default)]
pub struct TableSyncOutcome {
    pub updated_workbooks: Vec<Workbook>,
    pub updated_sheets: Vec<Sheet>,
    pub updated_profiles: Vec<AiParsingProfile>,
    pub updated_custom_commands: Vec<AiCustomCommand>,
    pub pushed_sheets: usize,
    pub pulled_sheets: usize,
    pub sheet_conflicts: usize,
}

fn encode_chunk(chunk: &TableSyncChunk, e2ee: bool, vault: Option<&CryptoVault>) -> Result<(String, Vec<u8>), SyncError> {
    let raw_json = serde_json::to_vec(chunk)?;
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
    let _ = enc.write_all(&raw_json);
    let compressed = enc.finish().unwrap_or(raw_json);
    if e2ee {
        let v = vault.ok_or(SyncError::VaultLocked)?;
        Ok(("enc".into(), v.encrypt_bytes(&compressed)?))
    } else {
        Ok(("zlib".into(), compressed))
    }
}

fn decode_chunk(bytes: &[u8], is_enc: bool, vault: Option<&CryptoVault>) -> Result<Option<TableSyncChunk>, SyncError> {
    let plain = if is_enc {
        let v = vault.ok_or(SyncError::VaultLocked)?;
        v.decrypt_bytes(bytes)?
    } else {
        bytes.to_vec()
    };
    let mut dec = ZlibDecoder::new(plain.as_slice());
    let mut json_buf = Vec::new();
    let payload = if dec.read_to_end(&mut json_buf).is_ok() && !json_buf.is_empty() {
        json_buf
    } else {
        plain
    };
    Ok(serde_json::from_slice::<TableSyncChunk>(&payload).ok())
}

fn device_platform_label() -> &'static str {
    #[cfg(target_os = "android")]
    { "Android" }
    #[cfg(target_os = "windows")]
    { "Windows" }
    #[cfg(not(any(target_os = "android", target_os = "windows")))]
    { "Desktop" }
}

/// Synchronizes workbooks, individual compressed per-sheet chunks (`objects/sheet_<uuid>.enc`),
/// and AI parsing profiles independently via WebDAV, resolving divergent edits by creating
/// a safe sibling tab `<Имя листа> (Конфликт Android/Windows)`.
#[allow(clippy::too_many_arguments)]
pub fn sync_tables_chunked(
    client: &WebDavClient,
    remote_files: &[String],
    e2ee: bool,
    vault: Option<&CryptoVault>,
    local_workbooks: &[Workbook],
    local_sheets: &[Sheet],
    local_profiles: &[AiParsingProfile],
    local_custom_commands: &[AiCustomCommand],
) -> Result<TableSyncOutcome, SyncError> {
    let mut out = TableSyncOutcome::default();
    let mut remote_wbs: HashMap<String, Workbook> = HashMap::new();
    let mut remote_sheets: HashMap<String, (Sheet, String)> = HashMap::new();
    let mut remote_profiles: HashMap<String, AiParsingProfile> = HashMap::new();
    let mut remote_cmds: HashMap<String, AiCustomCommand> = HashMap::new();

    for file_name in remote_files {
        let is_table_obj = file_name.starts_with("wb_")
            || file_name.starts_with("sheet_")
            || file_name.starts_with("aiprofile_")
            || file_name.starts_with("aicmd_");
        if !is_table_obj {
            continue;
        }
        let Some(raw) = client.get_bytes(&format!("objects/{file_name}"))? else {
            continue;
        };
        let is_enc = e2ee || file_name.ends_with(".enc");
        if let Some(chunk) = decode_chunk(&raw, is_enc, vault)? {
            match chunk {
                TableSyncChunk::Workbook(wb) => { remote_wbs.insert(wb.id.clone(), wb); }
                TableSyncChunk::Sheet { sheet, origin } => { remote_sheets.insert(sheet.id.clone(), (sheet, origin)); }
                TableSyncChunk::AiProfile(p) => { remote_profiles.insert(p.id.clone(), p); }
                TableSyncChunk::AiCustomCmd(c) => { remote_cmds.insert(c.id.clone(), c); }
            }
        }
    }

    // 1. Workbooks
    let local_wb_map: HashMap<&str, &Workbook> = local_workbooks.iter().map(|w| (w.id.as_str(), w)).collect();
    for (id, r_wb) in &remote_wbs {
        let pull = match local_wb_map.get(id.as_str()) {
            None => true,
            Some(l_wb) => r_wb.rev > l_wb.rev || (r_wb.rev == l_wb.rev && r_wb.updated_at > l_wb.updated_at),
        };
        if pull {
            out.updated_workbooks.push(r_wb.clone());
        }
    }
    for l_wb in local_workbooks {
        let push = match remote_wbs.get(&l_wb.id) {
            None => true,
            Some(r_wb) => l_wb.rev > r_wb.rev || (l_wb.rev == r_wb.rev && l_wb.updated_at > r_wb.updated_at),
        };
        if push {
            let (ext, data) = encode_chunk(&TableSyncChunk::Workbook(l_wb.clone()), e2ee, vault)?;
            client.put_bytes(&format!("objects/wb_{}.{ext}", l_wb.id), &data)?;
        }
    }

    // 2. Per-sheet chunks with conflict-safe sibling tab creation
    let mut seen_sheets = HashSet::new();
    let origin_tag = device_platform_label().to_string();
    for l_sheet in local_sheets {
        seen_sheets.insert(l_sheet.id.clone());
        match remote_sheets.get(&l_sheet.id) {
            None => {
                let (ext, data) = encode_chunk(
                    &TableSyncChunk::Sheet { sheet: l_sheet.clone(), origin: origin_tag.clone() },
                    e2ee,
                    vault,
                )?;
                client.put_bytes(&format!("objects/sheet_{}.{ext}", l_sheet.id), &data)?;
                out.pushed_sheets += 1;
            }
            Some((r_sheet, r_origin)) => {
                if l_sheet.cells == r_sheet.cells && l_sheet.name == r_sheet.name && l_sheet.deleted_at == r_sheet.deleted_at {
                    continue;
                }
                if r_sheet.rev > l_sheet.rev {
                    out.updated_sheets.push(r_sheet.clone());
                    out.pulled_sheets += 1;
                } else if l_sheet.rev > r_sheet.rev {
                    let (ext, data) = encode_chunk(
                        &TableSyncChunk::Sheet { sheet: l_sheet.clone(), origin: origin_tag.clone() },
                        e2ee,
                        vault,
                    )?;
                    client.put_bytes(&format!("objects/sheet_{}.{ext}", l_sheet.id), &data)?;
                    out.pushed_sheets += 1;
                } else if l_sheet.updated_at != r_sheet.updated_at {
                    // Divergent edit at the same rev -> preserve remote as a safe sibling conflict tab!
                    let mut conflict_copy = r_sheet.clone();
                    conflict_copy.id = generate_joplin_id();
                    let label = if r_origin.is_empty() { "Облако" } else { r_origin.as_str() };
                    conflict_copy.name = format!("{} (Конфликт {})", r_sheet.name, label);
                    conflict_copy.position = l_sheet.position + 1;
                    conflict_copy.rev = 1;
                    conflict_copy.updated_at = Utc::now().to_rfc3339();
                    out.updated_sheets.push(conflict_copy.clone());
                    let (ext, data) = encode_chunk(
                        &TableSyncChunk::Sheet { sheet: conflict_copy, origin: origin_tag.clone() },
                        e2ee,
                        vault,
                    )?;
                    client.put_bytes(&format!("objects/sheet_{}.{ext}", out.updated_sheets.last().map(|s| s.id.as_str()).unwrap_or("")), &data)?;
                    let mut bumped = l_sheet.clone();
                    bumped.rev = bumped.rev.saturating_add(1);
                    let (ext2, data2) = encode_chunk(
                        &TableSyncChunk::Sheet { sheet: bumped.clone(), origin: origin_tag.clone() },
                        e2ee,
                        vault,
                    )?;
                    client.put_bytes(&format!("objects/sheet_{}.{ext2}", bumped.id), &data2)?;
                    out.updated_sheets.push(bumped);
                    out.sheet_conflicts += 1;
                }
            }
        }
    }
    for (id, (r_sheet, _)) in remote_sheets {
        if !seen_sheets.contains(&id) {
            out.updated_sheets.push(r_sheet);
            out.pulled_sheets += 1;
        }
    }

    // 3. AI Parsing Profiles
    let local_p_map: HashMap<&str, &AiParsingProfile> = local_profiles.iter().map(|p| (p.id.as_str(), p)).collect();
    for (id, r_p) in &remote_profiles {
        let pull = match local_p_map.get(id.as_str()) {
            None => true,
            Some(l_p) => r_p.rev > l_p.rev || (r_p.rev == l_p.rev && r_p.updated_at > l_p.updated_at),
        };
        if pull {
            out.updated_profiles.push(r_p.clone());
        }
    }
    for l_p in local_profiles {
        let push = match remote_profiles.get(&l_p.id) {
            None => true,
            Some(r_p) => l_p.rev > r_p.rev || (l_p.rev == r_p.rev && l_p.updated_at > r_p.updated_at),
        };
        if push {
            let (ext, data) = encode_chunk(&TableSyncChunk::AiProfile(l_p.clone()), e2ee, vault)?;
            client.put_bytes(&format!("objects/aiprofile_{}.{ext}", l_p.id), &data)?;
        }
    }

    // 4. AI Studio Custom Commands (★)
    let local_c_map: HashMap<&str, &AiCustomCommand> = local_custom_commands.iter().map(|c| (c.id.as_str(), c)).collect();
    for (id, r_c) in &remote_cmds {
        let pull = match local_c_map.get(id.as_str()) {
            None => true,
            Some(l_c) => r_c.rev > l_c.rev || (r_c.rev == l_c.rev && r_c.updated_at > l_c.updated_at),
        };
        if pull {
            out.updated_custom_commands.push(r_c.clone());
        }
    }
    for l_c in local_custom_commands {
        let push = match remote_cmds.get(&l_c.id) {
            None => true,
            Some(r_c) => l_c.rev > r_c.rev || (l_c.rev == r_c.rev && l_c.updated_at > r_c.updated_at),
        };
        if push {
            let (ext, data) = encode_chunk(&TableSyncChunk::AiCustomCmd(l_c.clone()), e2ee, vault)?;
            client.put_bytes(&format!("objects/aicmd_{}.{ext}", l_c.id), &data)?;
        }
    }

    Ok(out)
}
