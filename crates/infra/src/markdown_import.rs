use crate::joplin_io::JoplinIoError;
use crate::storage::NoteStore;
use std::fs;
use std::path::{Path, PathBuf};
use voicenote_core::{ImportReport, Note};

const MAX_MARKDOWN_IMPORT_BYTES: u64 = 20 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedMarkdownImport {
    pub title: String,
    pub body: String,
    pub tags: Vec<String>,
}

/// Parses a plain `.md` / `.markdown` document, stripping optional UTF-8 BOM, normalizing CRLF,
/// extracting YAML frontmatter (`title`, `tags`), or falling back to the first `# H1` / file stem.
pub fn parse_plain_markdown_doc(raw: &str, fallback_path: &Path) -> ParsedMarkdownImport {
    let cleaned = raw
        .strip_prefix('\u{feff}')
        .unwrap_or(raw)
        .replace("\r\n", "\n")
        .replace('\r', "\n");

    let (fm_title, tags, body) = extract_yaml_frontmatter(&cleaned);
    let trimmed_body = body.trim_start_matches('\n').to_string();

    let h1_title = trimmed_body
        .lines()
        .find(|l| !l.trim().is_empty())
        .and_then(|first| first.trim().strip_prefix("# "))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let file_stem = fallback_path
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Imported Markdown")
        .to_string();

    let title = fm_title.or(h1_title).unwrap_or(file_stem);

    ParsedMarkdownImport {
        title,
        body: trimmed_body,
        tags,
    }
}

fn extract_yaml_frontmatter(input: &str) -> (Option<String>, Vec<String>, String) {
    let mut lines = input.lines();
    if lines.next().map(str::trim) != Some("---") {
        return (None, Vec::new(), input.to_string());
    }

    let mut fm_lines: Vec<&str> = Vec::new();
    let mut closed = false;
    for line in &mut lines {
        let t = line.trim();
        if t == "---" || t == "..." {
            closed = true;
            break;
        }
        fm_lines.push(line);
    }

    if !closed {
        return (None, Vec::new(), input.to_string());
    }

    let mut title: Option<String> = None;
    let mut tags: Vec<String> = Vec::new();
    let mut in_tags_block = false;

    for line in fm_lines {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if in_tags_block && trimmed.starts_with("- ") {
            let tag = clean_yaml_scalar(trimmed[2..].trim());
            if !tag.is_empty() && !tags.contains(&tag) {
                tags.push(tag);
            }
            continue;
        }
        in_tags_block = false;
        if let Some((k, v)) = trimmed.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim();
            if key == "title" {
                let t = clean_yaml_scalar(val);
                if !t.is_empty() {
                    title = Some(t);
                }
            } else if key == "tags" || key == "tag" {
                if val.is_empty() {
                    in_tags_block = true;
                } else {
                    let inner = val.trim_start_matches('[').trim_end_matches(']');
                    for part in inner.split(',') {
                        let t = clean_yaml_scalar(part.trim());
                        if !t.is_empty() && !tags.contains(&t) {
                            tags.push(t);
                        }
                    }
                }
            }
        }
    }

    let rest: Vec<&str> = lines.collect();
    (title, tags, rest.join("\n"))
}

fn clean_yaml_scalar(raw: &str) -> String {
    let s = raw.trim();
    if (s.starts_with('"') && s.ends_with('"') && s.len() >= 2)
        || (s.starts_with('\'') && s.ends_with('\'') && s.len() >= 2)
    {
        s[1..s.len() - 1].trim().to_string()
    } else {
        s.to_string()
    }
}

/// Imports one or more plain `.md` / `.markdown` files into the chosen `target_folder_id`,
/// returning `(ImportReport, first_created_note_id)`.
pub fn import_markdown_files(
    store: &mut dyn NoteStore,
    paths: &[PathBuf],
    target_folder_id: &str,
) -> Result<(ImportReport, Option<String>), JoplinIoError> {
    let folder_id = if !target_folder_id.trim().is_empty() {
        target_folder_id.to_string()
    } else {
        store
            .list_notebooks()
            .first()
            .map(|n| n.id.clone())
            .unwrap_or_default()
    };

    let mut report = ImportReport::default();
    let mut first_note_id: Option<String> = None;

    for path in paths {
        if !path.is_file() {
            continue;
        }
        let meta = fs::metadata(path)?;
        if meta.len() > MAX_MARKDOWN_IMPORT_BYTES {
            return Err(JoplinIoError::OversizedEntry(
                path.to_string_lossy().to_string(),
            ));
        }
        let bytes = fs::read(path)?;
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let parsed = parse_plain_markdown_doc(&text, path);

        let mut note = Note::new_text(folder_id.clone(), parsed.title, false);
        note.body_smart = parsed.body;
        note.tags = parsed.tags;
        let id = note.id.clone();
        store.upsert_note(note)?;
        if first_note_id.is_none() {
            first_note_id = Some(id);
        }
        report.inserted += 1;
    }

    Ok((report, first_note_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sqlite_store::SqliteNoteStore;
    use voicenote_core::generate_joplin_id;

    #[test]
    fn parses_frontmatter_h1_and_bom_crlf_cleanly() {
        let raw = "\u{feff}---\r\ntitle: \"План релиза\"\r\ntags: [rust, markdown]\r\n---\r\n\r\n# Игнорируемый заголовок\r\nТекст **жирный**";
        let doc = parse_plain_markdown_doc(raw, Path::new("fallback.md"));
        assert_eq!(doc.title, "План релиза");
        assert_eq!(doc.tags, vec!["rust", "markdown"]);
        assert!(doc.body.starts_with("# Игнорируемый заголовок\nТекст **жирный**"));

        let no_fm = "# Тестовый документ Markdown\n\nОсновной текст";
        let doc2 = parse_plain_markdown_doc(no_fm, Path::new("doc.md"));
        assert_eq!(doc2.title, "Тестовый документ Markdown");

        let plain = "Просто заметка без заголовка";
        let doc3 = parse_plain_markdown_doc(plain, Path::new("my_notes.md"));
        assert_eq!(doc3.title, "my_notes");
    }

    #[test]
    fn imports_multiple_markdown_files_into_store() {
        let dir = std::env::temp_dir().join(format!("asrq_md_imp_{}", generate_joplin_id()));
        fs::create_dir_all(&dir).unwrap();
        let f1 = dir.join("first.md");
        let f2 = dir.join("second.markdown");
        fs::write(&f1, "# Первая\n\nКонтент 1").unwrap();
        fs::write(&f2, "---\ntags:\n  - demo\n---\nКонтент 2").unwrap();

        let mut store = SqliteNoteStore::open_in_memory().unwrap();
        let nb = voicenote_core::Notebook::new("Inbox", None, true);
        let nb_id = nb.id.clone();
        store.upsert_notebook(nb).unwrap();

        let (rep, first_id) = import_markdown_files(&mut store, &[f1, f2], &nb_id).unwrap();
        assert_eq!(rep.inserted, 2);
        assert!(first_id.is_some());
        let notes: Vec<_> = store
            .list_notes()
            .into_iter()
            .filter(|n| n.notebook_id == nb_id)
            .collect();
        assert_eq!(notes.len(), 2);
        assert!(notes.iter().any(|n| n.title == "Первая" && n.body_smart.contains("Контент 1")));
        assert!(notes.iter().any(|n| n.title == "second" && n.tags == vec!["demo"]));
        let _ = fs::remove_dir_all(&dir);
    }
}
