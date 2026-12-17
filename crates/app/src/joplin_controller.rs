use crate::controller::refresh;
use crate::note_actions::{open_resource_by_id, share_selected_note};
use crate::state::AppState;
use slint::ComponentHandle;
use std::sync::{Arc, Mutex};
use voicenote_core::{JoplinImportStrategy, Language, ScopeFilter};
use voicenote_infra::{
    export_jex_archive, export_joplin_raw_dir, export_plain_markdown_dir, import_jex_archive,
    import_joplin_raw_dir, import_markdown_files,
};
use voicenote_ui::MainWindow;

pub fn import_markdown_paths(
    s: &mut AppState,
    paths: &[std::path::PathBuf],
    source_label: &str,
) {
    let folder_id = s
        .active_folder
        .clone()
        .unwrap_or_else(|| s.default_folder_id());
    let before_notes = s.store.list_notes();
    let before_nbs = s.store.list_notebooks();
    let en = s.config.language == Language::En;
    match import_markdown_files(s.store.as_mut(), paths, &folder_id) {
        Ok((rep, first_id)) => {
            crate::history_sync::record_bulk_import_diff(
                s,
                source_label.to_string(),
                &before_notes,
                &before_nbs,
            );
            if !matches!(s.active_scope, ScopeFilter::All | ScopeFilter::AiStudio) {
                s.active_scope = ScopeFilter::All;
                s.active_tag = None;
            }
            if let Some(nid) = first_id {
                crate::editor_controller::select_note(s, &nid);
            }
            let msg = if en {
                format!("Markdown import (.md): {} notes added", rep.inserted)
            } else {
                format!("Импорт Markdown (.md): добавлено заметок — {}", rep.inserted)
            };
            s.joplin_report_text = msg.clone();
            s.mark_note_mutated();
            s.push_log(msg.clone());
            s.set_toast(msg, None);
        }
        Err(err) => {
            let msg = if en {
                format!("Markdown import error: {err}")
            } else {
                format!("Ошибка импорта .md: {err}")
            };
            s.joplin_report_text = msg.clone();
            s.set_toast(msg, None);
        }
    }
}

pub fn bind_joplin_callbacks(ui: &MainWindow, state: &Arc<Mutex<AppState>>) {
    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_set_joplin_strategy(move |key| {
        if let Ok(mut s) = st.lock() {
            s.config.joplin_import_strategy = match key.as_str() {
                "skip" => JoplinImportStrategy::SkipExisting,
                "folder" => JoplinImportStrategy::SeparateFolder,
                _ => JoplinImportStrategy::UpdateIfNewer,
            };
            s.bump_config_rev();
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_export_jex(move || {
        let chosen = if cfg!(target_os = "android") {
            None
        } else {
            voicenote_platform::pick_save_file(
                "Экспорт базы в формат Joplin (.jex)",
                "voicenote_export.jex",
                "Joplin Archive (*.jex)",
                "*.jex",
                "jex",
            )
        };
        if let Ok(mut s) = st.lock() {
            let paths = s.platform.paths().clone();
            let dest = match chosen {
                Some(p) => p,
                None if cfg!(target_os = "windows") => return,
                None => paths.backups_dir.join("voicenote_export.jex"),
            };
            match export_jex_archive(
                s.store.as_ref(),
                &paths.blobs_dir,
                &dest,
                s.vault_manager.vault(),
            ) {
                Ok(rep) => {
                    let msg = format!(
                        "Экспорт .jex готов: заметок {}, блокнотов {}, вложений {} → {}",
                        rep.inserted,
                        rep.folders_created,
                        rep.resources_imported,
                        dest.display()
                    );
                    s.joplin_report_text = msg.clone();
                    s.push_log(msg);
                    if cfg!(target_os = "android") {
                        let src_str = dest.to_string_lossy().to_string();
                        if voicenote_platform::android::trigger_android_saf_save(
                            &src_str,
                            "voicenote_export.jex",
                            "application/octet-stream",
                        ) {
                            s.set_toast("Выберите папку Android для сохранения .jex", None);
                        } else {
                            s.set_toast("Экспорт Joplin (.jex) завершён", None);
                        }
                    } else {
                        s.set_toast("Экспорт Joplin (.jex) завершён", None);
                    }
                }
                Err(err) => s.set_toast(format!("Ошибка экспорта .jex: {err}"), None),
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_import_jex(move || {
        if cfg!(target_os = "android") {
            let ok = voicenote_platform::android::trigger_android_saf_open("jex", "*/*");
            if !ok {
                if let Ok(mut s) = st.lock() {
                    s.set_toast("Не удалось открыть Android SAF для импорта .jex", None);
                }
                refresh(&st, &weak);
            }
            return;
        }
        let chosen = voicenote_platform::pick_open_file(
            "Импорт архива Joplin (.jex)",
            "Joplin Archive (*.jex)",
            "*.jex",
        );
        if let Ok(mut s) = st.lock() {
            let paths = s.platform.paths().clone();
            let src = match chosen {
                Some(p) => p,
                None if cfg!(target_os = "windows") => return,
                None => paths.backups_dir.join("voicenote_export.jex"),
            };
            let strategy = s.config.joplin_import_strategy;
            let vault = s.vault_manager.vault_arc();
            let before_notes = s.store.list_notes();
            let before_nbs = s.store.list_notebooks();
            match import_jex_archive(
                s.store.as_mut(),
                &paths.blobs_dir,
                &src,
                strategy,
                vault.as_deref(),
            ) {
                Ok(rep) => {
                    let msg = format!(
                        "Импорт .jex: добавлено {}, обновлено {}, пропущено {}, папок {}, вложений {}",
                        rep.inserted, rep.updated, rep.skipped, rep.folders_created, rep.resources_imported
                    );
                    crate::history_sync::record_bulk_import_diff(&mut s, "Импорт Joplin (.jex)".into(), &before_notes, &before_nbs);
                    s.joplin_report_text = msg.clone();
                    s.mark_note_mutated();
                    s.push_log(msg);
                    s.set_toast("Импорт Joplin (.jex) выполнен", None);
                }
                Err(err) => {
                    let msg = format!("Импорт .jex ({}): {err}", src.display());
                    s.joplin_report_text = msg.clone();
                    s.set_toast(msg, None);
                }
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_export_joplin_raw(move || {
        let chosen = voicenote_platform::pick_folder("Выберите папку для экспорта Joplin RAW");
        if let Ok(mut s) = st.lock() {
            let paths = s.platform.paths().clone();
            let dest = match chosen {
                Some(p) => p,
                None if cfg!(target_os = "windows") => return,
                None => paths.backups_dir.join("joplin_raw_export"),
            };
            match export_joplin_raw_dir(
                s.store.as_ref(),
                &paths.blobs_dir,
                &dest,
                s.vault_manager.vault(),
            ) {
                Ok(rep) => {
                    let msg = format!(
                        "Экспорт Joplin RAW готов: заметок {}, блокнотов {}, вложений {} → {}",
                        rep.inserted,
                        rep.folders_created,
                        rep.resources_imported,
                        dest.display()
                    );
                    s.joplin_report_text = msg.clone();
                    s.push_log(msg);
                    s.set_toast("Экспорт Joplin RAW завершён", None);
                }
                Err(err) => s.set_toast(format!("Ошибка экспорта RAW: {err}"), None),
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_import_joplin_raw(move || {
        let chosen = voicenote_platform::pick_folder("Выберите папку Joplin RAW для импорта");
        if let Ok(mut s) = st.lock() {
            let paths = s.platform.paths().clone();
            let src = match chosen {
                Some(p) => p,
                None if cfg!(target_os = "windows") => return,
                None => paths.backups_dir.join("joplin_raw_export"),
            };
            let strategy = s.config.joplin_import_strategy;
            let vault = s.vault_manager.vault_arc();
            let before_notes = s.store.list_notes();
            let before_nbs = s.store.list_notebooks();
            match import_joplin_raw_dir(
                s.store.as_mut(),
                &paths.blobs_dir,
                &src,
                strategy,
                vault.as_deref(),
            ) {
                Ok(rep) => {
                    let msg = format!(
                        "Импорт RAW: добавлено {}, обновлено {}, пропущено {}, папок {}, вложений {}",
                        rep.inserted, rep.updated, rep.skipped, rep.folders_created, rep.resources_imported
                    );
                    crate::history_sync::record_bulk_import_diff(&mut s, "Импорт Joplin RAW".into(), &before_notes, &before_nbs);
                    s.joplin_report_text = msg.clone();
                    s.mark_note_mutated();
                    s.push_log(msg);
                    s.set_toast("Импорт Joplin RAW выполнен", None);
                }
                Err(err) => {
                    let msg = format!("Импорт RAW ({}): {err}", src.display());
                    s.joplin_report_text = msg.clone();
                    s.set_toast(msg, None);
                }
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_export_plain_md(move || {
        if let Ok(mut s) = st.lock() {
            let dest = s.platform.paths().backups_dir.join("markdown_export");
            match export_plain_markdown_dir(s.store.as_ref(), &dest) {
                Ok(count) => {
                    let msg = format!(
                        "Выгружено открытых .md файлов: {count} → {}",
                        dest.display()
                    );
                    s.joplin_report_text = msg.clone();
                    s.push_log(msg);
                    s.set_toast(format!("Экспортировано {count} .md файлов"), None);
                }
                Err(err) => s.set_toast(format!("Ошибка экспорта .md: {err}"), None),
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_import_plain_md(move || {
        if cfg!(target_os = "android") {
            let ok = voicenote_platform::android::trigger_android_saf_open("md", "*/*");
            if !ok {
                if let Ok(mut s) = st.lock() {
                    s.set_toast("Не удалось открыть Android SAF для импорта .md", None);
                }
                refresh(&st, &weak);
            }
            return;
        }
        let files = voicenote_platform::pick_open_files(
            "Импорт Markdown (.md)",
            "Markdown (*.md;*.markdown)",
            "*.md;*.markdown",
        );
        if files.is_empty() {
            return;
        }
        if let Ok(mut s) = st.lock() {
            import_markdown_paths(&mut s, &files, "Импорт Markdown (.md)");
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_open_internal_link(move |target_id| {
        let mut jumped_to_table = false;
        if let Ok(mut s) = st.lock() {
            let tid = target_id.to_string();
            if crate::global_search_controller::try_open_table_cross_link(&mut s, &tid) {
                jumped_to_table = true;
            } else if s.store.list_notes().iter().any(|n| n.id == tid) {
                crate::editor_controller::select_note(&mut s, &tid);
                s.set_toast("Переход по внутренней ссылке :/<id>", None);
            } else if !open_resource_by_id(&mut s, &tid) {
                s.set_toast("Связанный объект не найден среди таблиц, заметок и вложений", None);
            }
        }
        if jumped_to_table {
            if let Some(w) = weak.upgrade() {
                w.set_in_settings(false);
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_open_resource(move |res_id| {
        if let Ok(mut s) = st.lock() {
            if !open_resource_by_id(&mut s, res_id.as_str()) {
                s.set_toast("Вложение не найдено", None);
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_share_note(move || {
        if let Ok(mut s) = st.lock() {
            share_selected_note(&mut s);
        }
        refresh(&st, &weak);
    });
}
