use crate::presenter_editor::project_selected_editor;
use crate::presenter_lists::project_note_cards_only;
use crate::state::AppState;
use slint::{ComponentHandle, Weak};
use std::sync::{Arc, Mutex};
use voicenote_ui::MainWindow;

/// Fast editor-only UI refresh used when switching notes, typing, or changing preview mode.
/// Skips heavy backups/models/tables/local-LLM disk scans and full vault integrity hashing.
pub fn refresh_editor_fast(
    state: &Arc<Mutex<AppState>>,
    weak: &Weak<MainWindow>,
    update_cards: bool,
) {
    if let (Ok(mut s), Some(w)) = (state.lock(), weak.upgrade()) {
        let t0 = std::time::Instant::now();
        project_selected_editor(&s, &w);
        if update_cards {
            project_note_cards_only(&s, &w);
        }
        w.set_can_undo_action(s.action_history.can_undo());
        w.set_can_redo_action(s.action_history.can_redo());
        w.set_action_undo_count(s.action_history.undo_count() as i32);
        w.set_toast_message(s.toast_message.clone().into());
        w.set_toast_undoable(s.pending_undo.is_some());
        s.bottleneck.record_if_slow(
            "Быстрое обновление редактора",
            t0.elapsed().as_millis() as u64,
        );
    }
}

/// Recomputes vault integrity only when deferred mutations have settled (prevents lag on keystrokes).
pub fn flush_deferred_integrity(s: &mut AppState, idle_threshold_ms: u128) -> bool {
    if !s.integrity_dirty {
        return false;
    }
    let ready = s
        .last_note_mutation_at
        .map(|t| t.elapsed().as_millis() >= idle_threshold_ms)
        .unwrap_or(true);
    if !ready {
        return false;
    }
    s.integrity_dirty = false;
    s.recompute_local_integrity();
    true
}
