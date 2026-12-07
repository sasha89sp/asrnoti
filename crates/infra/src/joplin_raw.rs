use crate::atomic_fs::{resolve_confined_path, write_atomic};
use crate::crypto::CryptoVault;
use crate::joplin_format::{
    parse_joplin_raw, serialize_note_raw, serialize_note_tag_raw, serialize_notebook_raw,
    serialize_resource_raw, serialize_tag_raw, JoplinItem,
};
use crate::joplin_io::{apply_parsed_joplin_bundle, load_resource_bytes, JoplinIoError};
use crate::storage::NoteStore;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::Path;
use voicenote_core::{generate_joplin_id, ImportReport, JoplinImportStrategy, Resource};

const MAX_RAW_FILE_BYTES: u64 = 100 * 1024 * 1024;

/// Exports the full Joplin-compatible database into a Joplin RAW directory
/// (`<id>.md` metadata/items at top level + binary attachments in `resources/<id>`).
pub fn export_joplin_raw_dir(
    store: &dyn NoteStore,
    blobs_dir: &Path,
    dest_dir: &Path,
    vault: Option<&CryptoVault>,
) -> Result<ImportReport, JoplinIoError> {
    fs::create_dir_all(dest_dir)?;
    let resources_dir = dest_dir.join("resources");
    fs::create_dir_all(&resources_dir)?;
    let mut report = ImportReport::default();

    for nb in store.list_notebooks() {
        let raw = serialize_notebook_raw(&nb);
        let path = resolve_confined_path(dest_dir, Path::new(&format!("{}.md", nb.id)))?;
        write_atomic(&path, raw.as_bytes())?;
        report.folders_created += 1;
    }

    let mut tag_ids: BTreeMap<String, String> = BTreeMap::new();
    for note in store.list_notes().into_iter().filter(|n| !n.is_trashed) {
        let raw = serialize_note_raw(&note);
        let note_path = resolve_confined_path(dest_dir, Path::new(&format!("{}.md", note.id)))?;
        write_atomic(&note_path, raw.as_bytes())?;
        report.inserted += 1;

        for tag in &note.tags {
            let tid = tag_ids
                .entry(tag.clone())
                .or_insert_with(generate_joplin_id)
                .clone();
            let nt_id = generate_joplin_id();
            let nt_raw = serialize_note_tag_raw(&nt_id, &note.id, &tid);
            let nt_path = resolve_confined_path(dest_dir, Path::new(&format!("{nt_id}.md")))?;
            write_atomic(&nt_path, nt_raw.as_bytes())?;
        }

        for res in &note.resources {
            let res_raw = serialize_resource_raw(res);
            let res_meta_path =
                resolve_confined_path(dest_dir, Path::new(&format!("{}.md", res.id)))?;
            write_atomic(&res_meta_path, res_raw.as_bytes())?;
            if let Some(blob) = load_resource_bytes(blobs_dir, res, vault) {
                let blob_path = resolve_confined_path(&resources_dir, Path::new(&res.id))?;
                write_atomic(&blob_path, &blob)?;
                report.resources_imported += 1;
            }
        }
    }

    for (title, tid) in &tag_ids {
        let tag_raw = serialize_tag_raw(tid, title);
        let tag_path = resolve_confined_path(dest_dir, Path::new(&format!("{tid}.md")))?;
        write_atomic(&tag_path, tag_raw.as_bytes())?;
    }

    Ok(report)
}

/// Imports a Joplin RAW directory (`*.md` + optional `resources/<id>` blobs)
/// with symlink protection, size bounds, and the user's chosen conflict strategy.
pub fn import_joplin_raw_dir(
    store: &mut dyn NoteStore,
    blobs_dir: &Path,
    src_dir: &Path,
    strategy: JoplinImportStrategy,
    vault: Option<&CryptoVault>,
) -> Result<ImportReport, JoplinIoError> {
    let mut parsed_notebooks = Vec::new();
    let mut parsed_notes = Vec::new();
    let mut parsed_resources: HashMap<String, Resource> = HashMap::new();
    let mut resource_blobs: HashMap<String, Vec<u8>> = HashMap::new();
    let mut tags: HashMap<String, String> = HashMap::new();
    let mut note_tags: Vec<(String, String)> = Vec::new();

    for entry_res in fs::read_dir(src_dir)? {
        let entry = entry_res?;
        let meta = fs::symlink_metadata(entry.path())?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            continue;
        }
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("md") {
            continue;
        }
        if meta.len() > MAX_RAW_FILE_BYTES {
            return Err(JoplinIoError::OversizedEntry(path.display().to_string()));
        }
        if let Ok(text) = fs::read_to_string(&path) {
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

    let resources_dir = src_dir.join("resources");
    if resources_dir.is_dir() {
        for entry_res in fs::read_dir(&resources_dir)? {
            let entry = entry_res?;
            let meta = fs::symlink_metadata(entry.path())?;
            if meta.file_type().is_symlink() || !meta.is_file() {
                continue;
            }
            if meta.len() > MAX_RAW_FILE_BYTES {
                return Err(JoplinIoError::OversizedEntry(
                    entry.path().display().to_string(),
                ));
            }
            let fname = entry.file_name().to_string_lossy().to_string();
            let clean_id = fname.split('.').next().unwrap_or(&fname).to_string();
            if !clean_id.is_empty() {
                if let Ok(bytes) = fs::read(entry.path()) {
                    resource_blobs.insert(clean_id, bytes);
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
