//! Clipboard image paste into notes (E2EE Joplin Resource) and Note export to PDF.

use crate::action_history_controller::record_notes_action;
use crate::controller::refresh;
use crate::state::AppState;
use chrono::Local;
use slint::Weak;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use voicenote_core::{
    generate_joplin_id, html_to_markdown, html_to_plain_text, is_rich_html_worth_converting,
    strip_markdown_to_plain_text, Resource,
};
use voicenote_infra::{export_note_to_pdf, write_atomic};
use voicenote_platform::{
    copy_text_to_clipboard, open_file_in_shell, pick_save_file, read_clipboard_image_png,
    read_rich_clipboard_payload,
};
use voicenote_ui::MainWindow;

/// Prepares note clipboard paste without permanently clobbering the OS clipboard:
/// - `mode == "smart"`: attaches clipboard image (`true` -> skip `inp.paste()`), or converts
///   `CF_HTML` to clean GFM Markdown temporarily in clipboard.
/// - `mode == "plain"`: strips HTML and Markdown syntax down to bare readable text + punctuation.
/// Call `finish_paste_restore` immediately after `TextInput.paste()` to restore the original clipboard.
pub fn prepare_paste_mode(
    state: &Arc<Mutex<AppState>>,
    weak: &Weak<MainWindow>,
    mode: &str,
) -> bool {
    if mode != "plain" && try_paste_clipboard_image(state, weak) {
        return true;
    }
    let payload = read_rich_clipboard_payload();
    let replacement = if mode == "plain" {
        let stripped = if let Some(raw_txt) = payload.text.as_deref().filter(|t| !t.trim().is_empty()) {
            strip_markdown_to_plain_text(raw_txt)
        } else if let Some(html) = payload.html.as_deref() {
            html_to_plain_text(html)
        } else {
            String::new()
        };
        if !stripped.is_empty() && Some(stripped.as_str()) != payload.text.as_deref() {
            Some(stripped)
        } else {
            None
        }
    } else if let Some(html) = payload.html.as_deref() {
        if is_rich_html_worth_converting(html, payload.text.as_deref()) {
            let md = html_to_markdown(html);
            if !md.trim().is_empty() && Some(md.as_str()) != payload.text.as_deref() {
                Some(md)
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };

    if let Some(next_text) = replacement {
        let orig = payload.text.unwrap_or_default();
        if let Ok(mut s) = state.lock() {
            s.saved_clipboard_before_md = Some(orig);
            s.last_undo_snapshot_at = None;
        }
        let _ = copy_text_to_clipboard(&next_text);
    } else if let Ok(mut s) = state.lock() {
        s.saved_clipboard_before_md = None;
    }
    false
}

/// Restores the original clipboard text if `prepare_paste_mode` replaced it temporarily.
pub fn finish_paste_restore(state: &Arc<Mutex<AppState>>) {
    let orig = state
        .lock()
        .ok()
        .and_then(|mut s| s.saved_clipboard_before_md.take());
    if let Some(prev) = orig {
        let _ = copy_text_to_clipboard(&prev);
    }
}

/// Checks the OS clipboard for an image; if present, encrypts and attaches it to the active note
/// as a Joplin Resource (`res_<id>.enc`, `image/png`) and inserts `![Снимок](:/<id>)`.
/// Returns `true` if an image was pasted, or `false` so normal text paste runs instead.
pub fn try_paste_clipboard_image(
    state: &Arc<Mutex<AppState>>,
    weak: &Weak<MainWindow>,
) -> bool {
    let Some(png_bytes) = read_clipboard_image_png() else {
        return false;
    };
    if png_bytes.is_empty() {
        return false;
    }

    let pasted = if let Ok(mut s) = state.lock() {
        let Some(mut note) = s.selected_note() else {
            return false;
        };
        let res_id = generate_joplin_id();
        let filename = format!("clipboard_{}.png", Local::now().format("%Y%m%d_%H%M%S"));
        let blob_name = format!("res_{res_id}.enc");
        let dest = s.platform.paths().blobs_dir.join(&blob_name);
        let stored = match s.vault_manager.vault() {
            Some(v) => match v.encrypt_bytes(&png_bytes) {
                Ok(enc) => enc,
                Err(err) => {
                    s.set_toast(format!("Ошибка шифрования изображения: {err}"), None);
                    return true;
                }
            },
            None => png_bytes.clone(),
        };
        if let Err(err) = write_atomic(&dest, &stored) {
            s.set_toast(format!("Ошибка сохранения изображения: {err}"), None);
            return true;
        }

        let before = note.clone();
        crate::history_sync::push_note_local_snapshot(&mut s, &before);
        note.resources.push(Resource {
            id: res_id.clone(),
            title: filename.clone(),
            mime: "image/png".into(),
            filename: filename.clone(),
            size_bytes: png_bytes.len() as u64,
            encrypted_blob_path: blob_name,
        });
        if !note.body_smart.ends_with('\n') && !note.body_smart.is_empty() {
            note.body_smart.push('\n');
        }
        note.body_smart.push_str(&format!("\n![Снимок](:/{res_id})\n"));
        note.touch();
        let after = note.clone();
        let _ = s.store.upsert_note(note);
        record_notes_action(
            &mut s,
            format!("Вставка изображения «{filename}»"),
            vec![before],
            vec![after],
            vec![],
        );
        s.mark_note_mutated();
        s.push_log(format!("Вставлено изображение из буфера обмена: {filename}"));
        s.set_toast("Изображение вставлено из буфера", None);
        true
    } else {
        false
    };

    if pasted {
        refresh(state, weak);
    }
    pasted
}

/// Exports the currently selected note to a multi-page A4 PDF document.
pub fn export_selected_note_pdf(state: &Arc<Mutex<AppState>>, weak: &Weak<MainWindow>) {
    let payload = if let Ok(mut s) = state.lock() {
        if let Some(note) = s.selected_note() {
            let folder_name = s
                .store
                .list_notebooks()
                .into_iter()
                .find(|f| f.id == note.folder_id)
                .map(|f| f.title)
                .unwrap_or_default();
            let fallback_dir = s.platform.paths().backups_dir.join("pdf_export");
            Some((note, folder_name, fallback_dir))
        } else {
            s.set_toast("Нет заметки для экспорта в PDF", None);
            None
        }
    } else {
        None
    };

    let Some((note, folder_name, fallback_dir)) = payload else {
        refresh(state, weak);
        return;
    };

    let safe_name: String = note
        .title
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' || c == ' ' {
                c
            } else {
                '_'
            }
        })
        .collect::<String>()
        .trim()
        .replace(' ', "_");
    let fname = format!(
        "{}.pdf",
        if safe_name.is_empty() {
            note.id.as_str()
        } else {
            safe_name.as_str()
        }
    );

    let chosen = pick_save_file(
        "Экспорт заметки в PDF",
        &fname,
        "Документ PDF (*.pdf)",
        "*.pdf",
        "pdf",
    );
    let dest: PathBuf = match chosen {
        Some(p) => p,
        None if cfg!(target_os = "windows") => return,
        None => fallback_dir.join(&fname),
    };

    if let Ok(mut s) = state.lock() {
        match export_note_to_pdf(&note, &folder_name, &dest) {
            Ok(()) => {
                s.push_log(format!("Заметка экспортирована в PDF: {}", dest.display()));
                if cfg!(target_os = "android") {
                    let src_str = dest.to_string_lossy().to_string();
                    if voicenote_platform::android::trigger_android_saf_save(
                        &src_str,
                        &fname,
                        "application/pdf",
                    ) {
                        s.set_toast("Выберите папку Android для сохранения PDF", None);
                        drop(s);
                        refresh(state, weak);
                        return;
                    }
                }
                s.set_toast(format!("PDF сохранён: {}", dest.display()), None);
                let _ = open_file_in_shell(&dest);
            }
            Err(err) => s.set_toast(err, None),
        }
    }
    refresh(state, weak);
}
