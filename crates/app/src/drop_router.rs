use crate::presenter::project_to_ui;
use crate::state::AppState;
use slint::{ComponentHandle, Weak};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use voicenote_core::{AiTargetKind, ScopeFilter};
use voicenote_infra::{import_jex_archive, AiAttachmentInput, AiPanelContextMode};
use voicenote_ui::{CodingState, MainWindow};

const MAX_AI_DROP_FILE_BYTES: u64 = 20 * 1024 * 1024;

/// Detects accurate attachment MIME types for dropped files instead of defaulting to JPEG.
pub fn detect_attachment_mime(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "pdf" => "application/pdf",
        "csv" => "text/csv",
        "tsv" => "text/tab-separated-values",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "xls" => "application/vnd.ms-excel",
        "json" => "application/json",
        "xml" => "application/xml",
        "yaml" | "yml" => "text/yaml",
        "md" | "markdown" => "text/markdown",
        "txt" | "log" | "rs" | "py" | "js" | "ts" | "tsx" | "jsx" | "toml" | "sql"
        | "html" | "css" | "slint" | "sh" | "ps1" | "bat" | "c" | "cpp" | "h" | "hpp"
        | "java" | "kt" | "go" => "text/plain",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "flac" => "audio/flac",
        _ => "application/octet-stream",
    }
}

pub fn is_ai_studio_active(s: &AppState) -> bool {
    s.active_scope == ScopeFilter::AiStudio || s.ai_panel.open
}

/// Attaches a dropped file directly to the AI Studio attachment tray (up to 5 files / 20 MB each).
pub fn attach_dropped_file_to_ai_studio(s: &mut AppState, path: &Path) -> Result<String, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("Не удалось открыть файл: {e}"))?;
    if !meta.is_file() {
        return Err("Перетащите файл или папку".into());
    }
    if meta.len() > MAX_AI_DROP_FILE_BYTES {
        return Err("Файл слишком большой для вложения в ИИ-Студию (максимум 20 МБ)".into());
    }
    if s.ai_panel.attachments.len() >= 5 {
        return Err("В ИИ-Студии максимум 5 вложений за запрос".into());
    }
    let bytes = std::fs::read(path).map_err(|e| format!("Ошибка чтения файла: {e}"))?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file")
        .to_string();
    let mime_type = detect_attachment_mime(path).to_string();
    s.ai_panel.attachments.push(AiAttachmentInput {
        file_name: file_name.clone(),
        mime_type,
        bytes,
    });
    Ok(file_name)
}

pub fn handle_dropped_folder(
    dir: PathBuf,
    window: &MainWindow,
    state: &Arc<Mutex<AppState>>,
) {
    if let Ok(mut s) = state.lock() {
        let dir_str = dir.to_string_lossy().to_string();
        s.config.ai_coding.workspace_path = dir_str.clone();
        s.ai_panel.context_mode = AiPanelContextMode::Coding;
        s.ai_panel.active_target = AiTargetKind::CodingWorkspace;
        crate::ai_panel_controller::open_ai_studio_from_sidebar(&mut s);
        let _ = voicenote_infra::save_json_atomic(&s.platform.paths().config_path, &s.config);
        crate::coding_context::refresh_local_workspace_tree(&mut s);
        window
            .global::<CodingState>()
            .set_workspace_path_input(dir_str.clone().into());
        let fname = dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&dir_str);
        s.set_toast(format!("Папка «{fname}» открыта в ИИ-Студии (Код)"), None);
        s.push_log(format!("Drag & Drop папки в ИИ-Студию: {dir_str}"));
        project_to_ui(&s, window);
    }
}

pub fn handle_dropped_jex_file(
    path: PathBuf,
    window: &MainWindow,
    state: &Arc<Mutex<AppState>>,
) {
    if let Ok(mut s) = state.lock() {
        if is_ai_studio_active(&s) {
            match attach_dropped_file_to_ai_studio(&mut s, &path) {
                Ok(name) => s.set_toast(format!("Файл «{name}» добавлен в ИИ-Студию"), None),
                Err(err) => s.set_toast(err, None),
            }
            project_to_ui(&s, window);
            return;
        }
        let strategy = s.config.joplin_import_strategy;
        let blobs = s.platform.paths().blobs_dir.clone();
        let vault = s.vault_manager.vault_arc();
        let before_notes = s.store.list_notes();
        let before_nbs = s.store.list_notebooks();
        match import_jex_archive(s.store.as_mut(), &blobs, &path, strategy, vault.as_deref()) {
            Ok(rep) => {
                let msg = format!(
                    "Drag & Drop .jex: +{} заметок, +{} вложений",
                    rep.inserted, rep.resources_imported
                );
                crate::history_sync::record_bulk_import_diff(
                    &mut s,
                    "Импорт .jex (Drop)".into(),
                    &before_notes,
                    &before_nbs,
                );
                s.joplin_report_text = msg.clone();
                s.mark_note_mutated_deferred();
                s.push_log(msg.clone());
                s.set_toast(msg, None);
            }
            Err(err) => s.set_toast(format!("Ошибка .jex: {err}"), None),
        }
        project_to_ui(&s, window);
    }
}

pub fn handle_dropped_markdown_file(
    path: PathBuf,
    window: &MainWindow,
    state: &Arc<Mutex<AppState>>,
) {
    if let Ok(mut s) = state.lock() {
        if is_ai_studio_active(&s) {
            match attach_dropped_file_to_ai_studio(&mut s, &path) {
                Ok(name) => s.set_toast(format!("Файл «{name}» добавлен в ИИ-Студию"), None),
                Err(err) => s.set_toast(err, None),
            }
            project_to_ui(&s, window);
            return;
        }
        crate::joplin_controller::import_markdown_paths(&mut s, &[path], "Импорт .md (Drop)");
        project_to_ui(&s, window);
    }
}

pub fn handle_dropped_generic_file(
    path: PathBuf,
    window: &MainWindow,
    state: &Arc<Mutex<AppState>>,
    weak: &Weak<MainWindow>,
) {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let route = state.lock().ok().map(|s| {
        if is_ai_studio_active(&s) {
            "ai"
        } else if matches!(ext.as_str(), "md" | "markdown") {
            "md"
        } else if s.active_scope == ScopeFilter::Tables
            && matches!(ext.as_str(), "xlsx" | "xlsm" | "xls" | "ods" | "csv" | "tsv")
        {
            "tables"
        } else {
            "note"
        }
    });
    match route {
        Some("ai") => {
            if let Ok(mut s) = state.lock() {
                match attach_dropped_file_to_ai_studio(&mut s, &path) {
                    Ok(name) => {
                        s.set_toast(format!("Файл «{name}» добавлен в ИИ-Студию"), None);
                        s.push_log(format!("Drag & Drop файла в ИИ-Студию: {name}"));
                    }
                    Err(err) => s.set_toast(err, None),
                }
                project_to_ui(&s, window);
            }
        }
        Some("md") => {
            handle_dropped_markdown_file(path, window, state);
        }
        Some("tables") => {
            crate::table_io_controller::import_table_from_path(state, weak, path);
        }
        _ => {
            if let Ok(mut s) = state.lock() {
                crate::note_actions::attach_file_to_selected(&mut s, &path);
                project_to_ui(&s, window);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_mime_accurately_for_studio_drops() {
        assert_eq!(detect_attachment_mime(Path::new("shot.PNG")), "image/png");
        assert_eq!(detect_attachment_mime(Path::new("doc.pdf")), "application/pdf");
        assert_eq!(detect_attachment_mime(Path::new("main.rs")), "text/plain");
        assert_eq!(
            detect_attachment_mime(Path::new("budget.xlsx")),
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
        );
        assert_eq!(detect_attachment_mime(Path::new("archive.bin")), "application/octet-stream");
    }
}
