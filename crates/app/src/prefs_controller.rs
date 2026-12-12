use crate::controller::refresh;
use crate::state::AppState;
use chrono::Utc;
use slint::ComponentHandle;
use std::sync::{Arc, Mutex};
use voicenote_core::{generate_joplin_id, Note, NoteRevision};
use voicenote_infra::save_json_atomic;
use voicenote_platform::copy_text_to_clipboard;
use voicenote_ui::{AppPrefsState, DiagnosticsState, MainWindow};

const AUTO_REVISION_INTERVAL_MS: i64 = 10 * 60 * 1000;

/// Binds `AppPrefsState` global callbacks (independent Tasks visibility toggles and
/// Joplin-style version history retention period).
pub fn bind_app_prefs_callbacks(ui: &MainWindow, state: &Arc<Mutex<AppState>>) {
    let g = ui.global::<AppPrefsState>();
    let weak = ui.as_weak();

    let (st, w) = (state.clone(), weak.clone());
    g.on_set_show_tasks_in_all_notes(move |show| {
        if let Ok(mut s) = st.lock() {
            s.config.show_tasks_in_all_notes = show;
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
            s.set_toast(
                if show {
                    "Задачи показаны во «Всех заметках»"
                } else {
                    "Задачи скрыты из «Всех заметок» (доступны в «Задачи»)"
                },
                None,
            );
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_set_show_tasks_in_notebooks(move |show| {
        if let Ok(mut s) = st.lock() {
            s.config.show_tasks_in_notebooks = show;
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
            s.set_toast(
                if show {
                    "Задачи показаны внутри обычных блокнотов"
                } else {
                    "Задачи скрыты из обычных блокнотов"
                },
                None,
            );
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_set_revision_retention_days(move |days| {
        if let Ok(mut s) = st.lock() {
            let clamped = days.clamp(7, 3650) as u16;
            s.config.revision_retention_days = clamped;
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
            let _ = s.store.prune_revisions_older_than(clamped);
            s.set_toast(format!("История версий заметок: хранение {clamped} дн."), None);
        }
        refresh(&st, &w);
    });

    let diag = ui.global::<DiagnosticsState>();
    let (st, w) = (state.clone(), weak.clone());
    diag.on_copy_bottleneck_report(move || {
        if let Ok(mut s) = st.lock() {
            s.refresh_diagnostics();
            let report = s.bottleneck.format_report();
            let _ = copy_text_to_clipboard(&report);
            s.set_toast("Отчёт анализатора скопирован в буфер", None);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    diag.on_reset_bottleneck_stats(move || {
        if let Ok(mut s) = st.lock() {
            s.refresh_diagnostics();
            s.bottleneck.reset();
            s.set_toast("Пиковые значения и журнал медленных операций сброшены", None);
        }
        refresh(&st, &w);
    });
}

/// Joplin-style version history snapshot: captures a full note snapshot every 10 minutes
/// during regular edits (or immediately when `force == true`, e.g. before AI edits/rollbacks),
/// deduplicating identical consecutive snapshots and pruning revisions older than `revision_retention_days`.
pub fn maybe_snapshot_note_revision(s: &mut AppState, note: &Note, origin: &str, force: bool) {
    let now_ms = Utc::now().timestamp_millis();
    if !force {
        if let Some(&last_ts) = s.last_revision_at.get(&note.id) {
            if now_ms.saturating_sub(last_ts) < AUTO_REVISION_INTERVAL_MS {
                return;
            }
        }
    }
    if note.title.trim().is_empty() && note.body_smart.trim().is_empty() {
        return;
    }
    if let Some(latest) = s.store.list_revisions(&note.id).first() {
        if latest.title == note.title && latest.body == note.body_smart {
            s.last_revision_at.insert(note.id.clone(), now_ms);
            return;
        }
    }
    let rev = NoteRevision {
        id: generate_joplin_id(),
        note_id: note.id.clone(),
        title: note.title.clone(),
        body: note.body_smart.clone(),
        created_at: now_ms,
        origin: origin.to_string(),
    };
    if s.store.add_revision(rev).is_ok() {
        s.last_revision_at.insert(note.id.clone(), now_ms);
        let _ = s.store.prune_revisions_older_than(s.config.revision_retention_days);
    }
}
