use crate::controller::refresh;
use crate::state::AppState;
use slint::{ComponentHandle, Weak};
use std::sync::{Arc, Mutex};
use voicenote_core::JoplinImportStrategy;
use voicenote_infra::{export_jex_archive, export_plain_markdown_dir, import_jex_archive};
use voicenote_ui::MainWindow;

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
            s.config.bump_config_rev(&s.device_id);
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_export_jex(move || {
        let chosen = voicenote_platform::pick_save_file(
            "Экспорт базы в формат Joplin (.jex)",
            "voicenote_export.jex",
            "Joplin Archive (*.jex)",
            "*.jex",
            "jex",
        );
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
                    s.set_toast("Экспорт Joplin (.jex) завершён", None);
                }
                Err(err) => s.set_toast(format!("Ошибка экспорта .jex: {err}"), None),
            }
        }
        refresh(&st, &weak);
    });

    let st = state.clone();
    let weak = ui.as_weak();
    ui.on_import_jex(move || {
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
    ui.on_open_internal_link(move |target_id| {
        if let Ok(mut s) = st.lock() {
            let tid = target_id.to_string();
            if s.store.list_notes().iter().any(|n| n.id == tid) {
                s.selected_note_id = Some(tid);
                s.set_toast("Переход по внутренней ссылке :/<id>", None);
            } else {
                s.set_toast("Связанный объект не найден среди заметок", None);
            }
        }
        refresh(&st, &weak);
    });
}
