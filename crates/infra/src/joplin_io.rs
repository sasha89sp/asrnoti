use crate::atomic_fs::{resolve_confined_path, write_atomic, FsError};
use crate::crypto::{CryptoError, CryptoVault};
use crate::joplin_format::{
    parse_joplin_raw, serialize_note_raw, serialize_note_tag_raw, serialize_notebook_raw,
    serialize_resource_raw, serialize_tag_raw, JoplinItem,
};
use crate::storage::{NoteStore, StorageError};
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use tar::{Archive, Builder, Header};
use thiserror::Error;
use voicenote_core::{
    extract_internal_links, generate_joplin_id, plan_joplin_import, ImportAction, ImportReport,
    JoplinImportStrategy, Note, Notebook, Resource,
};

const MAX_TAR_ENTRY_BYTES: u64 = 100 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum JoplinIoError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Filesystem confinement error: {0}")]
    Fs(#[from] FsError),
    #[error("Storage error: {0}")]
    Storage(#[from] StorageError),
    #[error("Crypto error: {0}")]
    Crypto(#[from] CryptoError),
    #[error("Небезопасный путь внутри архива .jex: {0}")]
    UnsafeArchiveEntry(String),
    #[error("Файл в архиве .jex превышает лимит 100 МБ: {0}")]
    OversizedEntry(String),
}

/// Exports the full Joplin-compatible database (notebooks, notes, tags, note-tags, and `resources/<id>`)
/// into a standard `.jex` TAR archive.
pub fn export_jex_archive(
    store: &dyn NoteStore,
    blobs_dir: &Path,
    dest_jex_path: &Path,
    vault: Option<&CryptoVault>,
) -> Result<ImportReport, JoplinIoError> {
    if let Some(parent) = dest_jex_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp_path = dest_jex_path.with_extension("jex.tmp");
    let file = File::create(&tmp_path)?;
    let mut builder = Builder::new(file);
    let mut report = ImportReport::default();

    let notebooks = store.list_notebooks();
    for nb in &notebooks {
        let raw = serialize_notebook_raw(nb);
        append_tar_bytes(&mut builder, &format!("{}.md", nb.id), raw.as_bytes())?;
        report.folders_created += 1;
    }

    let mut tag_ids: BTreeMap<String, String> = BTreeMap::new();
    let notes = store.list_notes();
    for note in notes.iter().filter(|n| !n.is_trashed) {
        let raw = serialize_note_raw(note);
        append_tar_bytes(&mut builder, &format!("{}.md", note.id), raw.as_bytes())?;
        report.inserted += 1;

        for tag in &note.tags {
            let tid = tag_ids
                .entry(tag.clone())
                .or_insert_with(generate_joplin_id)
                .clone();
            let nt_id = generate_joplin_id();
            let nt_raw = serialize_note_tag_raw(&nt_id, &note.id, &tid);
            append_tar_bytes(&mut builder, &format!("{nt_id}.md"), nt_raw.as_bytes())?;
        }

        for res in &note.resources {
            let res_raw = serialize_resource_raw(res);
            append_tar_bytes(&mut builder, &format!("{}.md", res.id), res_raw.as_bytes())?;
            if let Some(blob) = load_resource_bytes(blobs_dir, res, vault) {
                append_tar_bytes(&mut builder, &format!("resources/{}", res.id), &blob)?;
                report.resources_imported += 1;
            }
        }
    }

    for (title, tid) in &tag_ids {
        let tag_raw = serialize_tag_raw(tid, title);
        append_tar_bytes(&mut builder, &format!("{tid}.md"), tag_raw.as_bytes())?;
    }

    builder.finish()?;
    drop(builder);
    if dest_jex_path.exists() {
        let _ = fs::remove_file(dest_jex_path);
    }
    fs::rename(&tmp_path, dest_jex_path)?;
    Ok(report)
}

/// Imports a Joplin `.jex` TAR archive with strict Zip-Slip/symlink protection and chosen conflict strategy.
pub fn import_jex_archive(
    store: &mut dyn NoteStore,
    blobs_dir: &Path,
    jex_path: &Path,
    strategy: JoplinImportStrategy,
    vault: Option<&CryptoVault>,
) -> Result<ImportReport, JoplinIoError> {
    let file = File::open(jex_path)?;
    let mut archive = Archive::new(file);

    let mut parsed_notebooks = Vec::new();
    let mut parsed_notes = Vec::new();
    let mut parsed_resources: HashMap<String, Resource> = HashMap::new();
    let mut resource_blobs: HashMap<String, Vec<u8>> = HashMap::new();
    let mut tags: HashMap<String, String> = HashMap::new();
    let mut note_tags: Vec<(String, String)> = Vec::new();

    for entry_res in archive.entries()? {
        let entry = entry_res?;
        let entry_type = entry.header().entry_type();
        if entry_type.is_symlink() || entry_type.is_hard_link() {
            return Err(JoplinIoError::UnsafeArchiveEntry("symlink/hardlink".into()));
        }
        let path_str = entry.path()?.to_string_lossy().replace('\\', "/");
        validate_tar_rel_path(&path_str)?;
        if entry.size() > MAX_TAR_ENTRY_BYTES {
            return Err(JoplinIoError::OversizedEntry(path_str));
        }

        let mut bytes = Vec::with_capacity(entry.size().min(1024 * 1024) as usize);
        entry.take(MAX_TAR_ENTRY_BYTES + 1).read_to_end(&mut bytes)?;

        if let Some(res_id) = path_str.strip_prefix("resources/") {
            let clean_id = res_id.split('.').next().unwrap_or(res_id).to_string();
            if !clean_id.is_empty() {
                resource_blobs.insert(clean_id, bytes);
            }
        } else if path_str.ends_with(".md") {
            if let Ok(text) = String::from_utf8(bytes) {
                if let Some(item) = parse_joplin_raw(&text) {
                    match item {
                        JoplinItem::Notebook(nb) => parsed_notebooks.push(nb),
                        JoplinItem::Note(n) => parsed_notes.push(n),
                        JoplinItem::Resource(r) => {
                            parsed_resources.insert(r.id.clone(), r);
                        }
                        JoplinItem::Tag { id, title } => {
                            tags.insert(id, title);
                        }
                        JoplinItem::NoteTag { note_id, tag_id } => {
                            note_tags.push((note_id, tag_id));
                        }
                    }
                }
            }
        }
    }

    apply_parsed_joplin_bundle(
        store,
        blobs_dir,
        strategy,
        vault,
        parsed_notebooks,
        parsed_notes,
        parsed_resources,
        resource_blobs,
        tags,
        note_tags,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_parsed_joplin_bundle(
    store: &mut dyn NoteStore,
    blobs_dir: &Path,
    strategy: JoplinImportStrategy,
    vault: Option<&CryptoVault>,
    parsed_notebooks: Vec<Notebook>,
    mut parsed_notes: Vec<Note>,
    mut parsed_resources: HashMap<String, Resource>,
    resource_blobs: HashMap<String, Vec<u8>>,
    tags: HashMap<String, String>,
    note_tags: Vec<(String, String)>,
) -> Result<ImportReport, JoplinIoError> {
    let mut report = ImportReport::default();
    fs::create_dir_all(blobs_dir)?;

    for (res_id, bytes) in resource_blobs {
        let blob_name = format!("res_{res_id}.enc");
        let dest = resolve_confined_path(blobs_dir, Path::new(&blob_name))?;
        let stored = match vault {
            Some(v) => v.encrypt_bytes(&bytes)?,
            None => bytes,
        };
        write_atomic(&dest, &stored)?;
        if let Some(res) = parsed_resources.get_mut(&res_id) {
            res.encrypted_blob_path = blob_name;
        }
        report.resources_imported += 1;
    }

    let import_folder_id = if strategy == JoplinImportStrategy::SeparateFolder {
        let nb = Notebook::new("Импорт Joplin", None, false);
        let id = nb.id.clone();
        store.upsert_notebook(nb)?;
        report.folders_created += 1;
        Some(id)
    } else {
        None
    };

    let existing_nbs: HashMap<String, Notebook> = store
        .list_notebooks()
        .into_iter()
        .map(|nb| (nb.id.clone(), nb))
        .collect();
    for nb in parsed_notebooks {
        if !existing_nbs.contains_key(&nb.id) {
            store.upsert_notebook(nb)?;
            report.folders_created += 1;
        }
    }

    let fallback_folder = import_folder_id.clone().unwrap_or_else(|| {
        store
            .list_notebooks()
            .first()
            .map(|n| n.id.clone())
            .unwrap_or_default()
    });

    let existing_notes: HashMap<String, Note> = store
        .list_notes()
        .into_iter()
        .map(|n| (n.id.clone(), n))
        .collect();

    for note in &mut parsed_notes {
        for (nid, tid) in &note_tags {
            if nid == &note.id {
                if let Some(title) = tags.get(tid) {
                    if !note.tags.contains(title) {
                        note.tags.push(title.clone());
                    }
                }
            }
        }
        for (_label, linked_id) in extract_internal_links(&note.body_smart) {
            if let Some(res) = parsed_resources.get(&linked_id) {
                if !note.resources.iter().any(|r| r.id == res.id) {
                    note.resources.push(res.clone());
                }
            }
        }
        if note.folder_id.is_empty() {
            note.folder_id = fallback_folder.clone();
        }
        let existing = existing_notes.get(&note.id);
        match plan_joplin_import(strategy, existing, note) {
            ImportAction::SkipDuplicate => report.skipped += 1,
            ImportAction::OverwriteExisting => {
                store.upsert_note(note.clone())?;
                report.updated += 1;
            }
            ImportAction::InsertNew => {
                store.upsert_note(note.clone())?;
                report.inserted += 1;
            }
            ImportAction::InsertInSeparateFolder => {
                let mut cloned = note.clone();
                if let Some(fid) = &import_folder_id {
                    cloned.folder_id = fid.clone();
                }
                if existing.is_some() {
                    cloned.id = generate_joplin_id();
                }
                store.upsert_note(cloned)?;
                report.inserted += 1;
            }
        }
    }

    Ok(report)
}

/// Exports non-trashed notes as readable `.md` files into `dest_dir` when explicitly opted in by the user.
pub fn export_plain_markdown_dir(
    store: &dyn NoteStore,
    dest_dir: &Path,
) -> Result<usize, JoplinIoError> {
    fs::create_dir_all(dest_dir)?;
    let mut exported = 0usize;
    for note in store.list_notes().into_iter().filter(|n| !n.is_trashed) {
        let safe_name: String = note
            .title
            .chars()
            .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
            .take(48)
            .collect();
        let short_id: String = note.id.chars().take(8).collect();
        let file_name = format!("{}_{}.md", safe_name.trim_matches('_'), short_id);
        let path = resolve_confined_path(dest_dir, Path::new(&file_name))?;
        let content = format!("# {}\n\n{}\n", note.title, note.body_smart);
        write_atomic(&path, content.as_bytes())?;
        exported += 1;
    }
    Ok(exported)
}

fn append_tar_bytes<W: std::io::Write>(
    builder: &mut Builder<W>,
    rel_path: &str,
    data: &[u8],
) -> Result<(), JoplinIoError> {
    let mut header = Header::new_gnu();
    header.set_size(data.len() as u64);
    header.set_mode(0o644);
    header.set_cksum();
    builder.append_data(&mut header, rel_path, data)?;
    Ok(())
}

fn validate_tar_rel_path(raw: &str) -> Result<(), JoplinIoError> {
    let p = PathBuf::from(raw);
    if p.is_absolute() {
        return Err(JoplinIoError::UnsafeArchiveEntry(raw.to_string()));
    }
    for comp in p.components() {
        if matches!(comp, Component::ParentDir | Component::RootDir | Component::Prefix(_)) {
            return Err(JoplinIoError::UnsafeArchiveEntry(raw.to_string()));
        }
    }
    Ok(())
}

pub(crate) fn load_resource_bytes(
    blobs_dir: &Path,
    res: &Resource,
    vault: Option<&CryptoVault>,
) -> Option<Vec<u8>> {
    if res.encrypted_blob_path.is_empty() {
        return None;
    }
    let path = resolve_confined_path(blobs_dir, Path::new(&res.encrypted_blob_path)).ok()?;
    let raw = fs::read(path).ok()?;
    match vault {
        Some(v) => v.decrypt_bytes(&raw).ok().or(Some(raw)),
        None => Some(raw),
    }
}
