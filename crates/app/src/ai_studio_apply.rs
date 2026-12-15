use crate::action_history_controller::record_notes_action;
use crate::ai_studio_context::check_rev_conflicts;
use crate::state::AppState;
use crate::table_controller::{commit_cell_value, mutate_active_sheet};
use crate::todo_scheduler::sync_note_alarm_to_os;
use chrono::Utc;
use voicenote_core::{
    generate_joplin_id, preserve_joplin_links, AiContextItemKind, AiTargetKind, Note, Sheet,
    TableCell, Workbook,
};
use voicenote_infra::{AiPanelResult, DraftTaskItem};

/// Applies the structured AI Studio preview atomically to the chosen Target (`ActiveSheet`,
/// `NewSheet`, `Tasks`, `ActiveNoteFragment`, `ActiveNoteReplace`, `ActiveNoteAppend`, `NewNote`).
/// Enforces `rev`-conflict guard, Joplin `:/id` link shield, 1-step Undo, and auto-resets checkboxes.
pub fn apply_ai_studio_preview(s: &mut AppState) {
    if s.ai_panel.active_target == AiTargetKind::CodingWorkspace && s.coding.pending_plan.is_some() {
        if crate::coding_context::apply_pending_code_plan_local(s) {
            crate::ai_panel_worker::persist_current_session(s);
        }
        return;
    }
    let Some(prev) = s.ai_panel.preview.clone() else {
        return;
    };

    if let Some(conflict) = check_rev_conflicts(s) {
        s.ai_panel.rev_conflict_text = conflict;
        s.set_toast("Обнаружен конфликт версий — нажмите «Пересобрать»", None);
        return;
    }

    let applied = match s.ai_panel.active_target {
        AiTargetKind::ActiveSheet => apply_to_active_sheet(s, &prev),
        AiTargetKind::NewSheet => apply_to_new_sheet(s, &prev),
        AiTargetKind::Tasks => apply_to_tasks(s, &prev),
        AiTargetKind::ActiveNoteFragment => apply_to_note_fragment(s, &prev),
        AiTargetKind::ActiveNoteReplace => apply_to_note_replace(s, &prev),
        AiTargetKind::ActiveNoteAppend => apply_to_note_append(s, &prev),
        AiTargetKind::NewNote => apply_to_new_note(s, &prev),
        AiTargetKind::CodingWorkspace => crate::coding_context::apply_pending_code_plan_local(s),
    };

    if applied {
        // Auto-reset selection checkboxes across notes/tasks & tables after successful Apply
        let active_mid = s.ai_panel.active_preview_msg_id.clone();
        if !active_mid.is_empty() {
            if let Some(m) = s.ai_panel.messages.iter_mut().find(|x| x.id == active_mid) {
                m.tool_status = "applied".into();
            }
            crate::ai_panel_worker::persist_current_session(s);
        }
        s.checked_ids.clear();
        s.ai_panel.notes_selection_mode = false;
        s.tables.clear_selection_checks();
        s.ai_panel.preview = None;
        s.ai_panel.rev_conflict_text.clear();
        s.ai_panel.json_fallback_visible = false;
        s.ai_panel.right_pane_mode = "overview".into();
        s.ai_panel.status_text = "Изменения применены (1 шаг в Истории, Ctrl+Alt+Z).".into();
    }
}

fn encrypt_and_store_receipt_blobs(s: &mut AppState) -> Vec<String> {
    let mut blob_ids = Vec::new();
    for att in s.ai_panel.attachments.drain(..) {
        let ext = att.file_name.rsplit('.').next().unwrap_or("bin");
        let bid = format!("receipt_{}.{ext}", generate_joplin_id());
        let dest = s.platform.paths().blobs_dir.join(&bid);
        let ok = if let Some(v) = s.vault_manager.vault() {
            v.encrypt_bytes(&att.bytes)
                .ok()
                .and_then(|enc| std::fs::write(&dest, enc).ok())
                .is_some()
        } else {
            std::fs::write(&dest, &att.bytes).is_ok()
        };
        if ok {
            blob_ids.push(bid);
        }
    }
    blob_ids
}

fn apply_to_active_sheet(s: &mut AppState, prev: &AiPanelResult) -> bool {
    let mut did_any = false;
    if let Some(formula) = &prev.table_formula {
        let (r, c) = (s.tables.active_row, s.tables.active_col);
        commit_cell_value(s, r, c, formula.clone(), true);
        s.set_toast("Формула вставлена в ячейку (1 шаг Отмены)", None);
        did_any = true;
    }
    if !prev.table_rows.is_empty() {
        let attached_blobs = encrypt_and_store_receipt_blobs(s);
        let count = prev.table_rows.len();
        mutate_active_sheet(s, true, |sh| {
            let mut next_r = sh.max_used_row() + 1;
            for row in &prev.table_rows {
                let dest_r = if row.row_status == "modified" {
                    row.target_row.unwrap_or(next_r)
                } else {
                    let r = next_r;
                    next_r += 1;
                    r
                };
                for (c_idx, val) in row.cells.iter().enumerate() {
                    sh.set_cell(dest_r, c_idx as u16, TableCell::with_raw(val.clone()));
                }
                if !attached_blobs.is_empty() {
                    sh.row_attachments
                        .entry(dest_r)
                        .or_default()
                        .extend(attached_blobs.clone());
                }
            }
        });
        s.set_toast(format!("Применено строк таблицы: {count} (1 шаг Отмены)"), None);
        did_any = true;
    }
    if !did_any && !prev.reply.trim().is_empty() {
        let (r, c) = (s.tables.active_row, s.tables.active_col);
        commit_cell_value(s, r, c, prev.reply.trim().to_string(), true);
        s.set_toast("Текст вставлен в активную ячейку (1 шаг Отмены)", None);
        did_any = true;
    }
    did_any
}

fn apply_to_new_sheet(s: &mut AppState, prev: &AiPanelResult) -> bool {
    let wbs = s.store.list_workbooks();
    let now = Utc::now().to_rfc3339();
    let (wb_id, wb_title, wb_trashed) = if let Some(wb) = wbs.iter().find(|w| w.id == s.tables.active_workbook_id) {
        (wb.id.clone(), wb.title.clone(), wb.deleted_at.is_some())
    } else if let Some(wb) = wbs.first() {
        (wb.id.clone(), wb.title.clone(), wb.deleted_at.is_some())
    } else {
        let wb = Workbook {
            id: generate_joplin_id(),
            title: "ИИ Таблица".into(),
            created_at: now.clone(),
            updated_at: now.clone(),
            deleted_at: None,
            active_sheet_id: None,
            rev: 1,
        };
        let id = wb.id.clone();
        let title = wb.title.clone();
        let _ = s.store.upsert_workbook(wb);
        s.tables.active_workbook_id = id.clone();
        (id, title, false)
    };

    let existing_count = s.store.list_sheets(Some(&wb_id)).len();
    let mut sheet = Sheet::new(
        generate_joplin_id(),
        wb_id.clone(),
        format!("ИИ-Лист {}", existing_count + 1),
        existing_count as i32,
        &now,
    );
    let attached_blobs = encrypt_and_store_receipt_blobs(s);

    if !prev.table_rows.is_empty() {
        for (r_idx, row) in prev.table_rows.iter().enumerate() {
            for (c_idx, val) in row.cells.iter().enumerate() {
                sheet.set_cell(r_idx as u32, c_idx as u16, TableCell::with_raw(val.clone()));
            }
            if !attached_blobs.is_empty() {
                sheet.row_attachments.entry(r_idx as u32).or_default().extend(attached_blobs.clone());
            }
        }
    } else {
        let txt = prev.note_markdown.as_deref().unwrap_or(&prev.reply);
        for (r_idx, line) in txt.lines().filter(|l| !l.trim().is_empty()).enumerate() {
            sheet.set_cell(r_idx as u32, 0, TableCell::with_raw(line.trim().to_string()));
        }
    }

    let sh_id = sheet.id.clone();
    let sh_name = sheet.name.clone();
    let after_sh = sheet.clone();
    let _ = s.store.upsert_sheet(sheet, &wb_title, wb_trashed);
    s.tables.active_workbook_id = wb_id;
    s.tables.active_sheet_id = sh_id.clone();
    crate::history_sync::record_tables_action(
        s,
        format!("ИИ создал лист «{sh_name}»"),
        vec![],
        vec![],
        vec![],
        vec![],
        vec![after_sh],
        vec![sh_id],
        None,
    );
    s.mark_note_mutated();
    s.set_toast(format!("Создан новый лист «{sh_name}» (1 шаг Отмены)"), None);
    true
}

fn apply_to_tasks(s: &mut AppState, prev: &AiPanelResult) -> bool {
    let selected_tasks: Vec<DraftTaskItem> = prev
        .draft_tasks
        .iter()
        .filter(|t| t.selected)
        .cloned()
        .collect();
    let tasks = if !selected_tasks.is_empty() {
        selected_tasks
    } else if !prev.table_rows.is_empty() {
        prev.table_rows
            .iter()
            .map(|r| DraftTaskItem {
                title: r.cells.join(" — "),
                body: String::new(),
                due_at_ms: None,
                due_label: String::new(),
                priority: 0,
                recurrence: String::new(),
                tags: Vec::new(),
                notebook_name: "Задачи".into(),
                selected: true,
            })
            .collect()
    } else {
        let txt = prev.note_markdown.as_deref().unwrap_or(&prev.reply).trim();
        if txt.is_empty() {
            return false;
        }
        vec![DraftTaskItem {
            title: txt.lines().next().unwrap_or("Задача ИИ").chars().take(80).collect(),
            body: txt.to_string(),
            due_at_ms: None,
            due_label: String::new(),
            priority: 0,
            recurrence: String::new(),
            tags: Vec::new(),
            notebook_name: "Задачи".into(),
            selected: true,
        }]
    };

    let fid = s.default_tasks_folder_id();
    let mut created_ids = Vec::new();
    let mut created_notes = Vec::new();
    for item in &tasks {
        let mut note = Note::new_text(fid.clone(), item.title.clone(), true);
        note.body_smart = if item.body.is_empty() {
            format!("- [ ] {}", item.title)
        } else {
            item.body.clone()
        };
        note.todo_due = item.due_at_ms;
        note.todo_priority = item.priority.min(3);
        note.todo_repeat = (!item.recurrence.is_empty()).then(|| item.recurrence.clone());
        note.tags = item.tags.clone();
        sync_note_alarm_to_os(&note);
        created_ids.push(note.id.clone());
        created_notes.push(note.clone());
        let _ = s.store.upsert_note(note);
    }
    let count = created_ids.len();
    record_notes_action(s, format!("ИИ создал задачи ({count})"), vec![], created_notes, created_ids);
    s.mark_note_mutated();
    s.set_toast(format!("Создано задач: {count} (1 шаг Отмены)"), None);
    true
}

fn target_note_for_edit(s: &AppState) -> Option<Note> {
    if let Some(item) = s.ai_panel.context_items.iter().find(|c| {
        matches!(c.kind, AiContextItemKind::NoteFragment | AiContextItemKind::Note | AiContextItemKind::Task)
    }) {
        if let Some(n) = s.store.get_note(&item.entity_id) {
            return Some(n);
        }
    }
    s.selected_note()
}

fn apply_to_note_fragment(s: &mut AppState, prev: &AiPanelResult) -> bool {
    let replacement = prev.note_markdown.as_deref().unwrap_or(&prev.reply).trim();
    if replacement.is_empty() {
        return false;
    }
    let Some(frag_item) = s.ai_panel.context_items.iter().find(|c| c.kind == AiContextItemKind::NoteFragment).cloned() else {
        return apply_to_note_replace(s, prev);
    };
    let Some(mut note) = s.store.get_note(&frag_item.entity_id) else {
        return false;
    };
    let before = note.clone();
    let lo = frag_item.sel_start_byte.unwrap_or(0).min(note.body_smart.len());
    let hi = frag_item.sel_end_byte.unwrap_or(note.body_smart.len()).min(note.body_smart.len());
    if hi <= lo || !note.body_smart.is_char_boundary(lo) || !note.body_smart.is_char_boundary(hi) {
        return apply_to_note_replace(s, prev);
    }
    let old_frag = &note.body_smart[lo..hi];
    let (safe_frag, restored) = preserve_joplin_links(old_frag, replacement);
    s.ai_panel.restored_links_count = restored.len();
    crate::prefs_controller::maybe_snapshot_note_revision(s, &before, "before_ai", true);
    crate::history_sync::push_note_local_snapshot(s, &before);
    let mut updated_body = String::with_capacity(note.body_smart.len() + safe_frag.len());
    updated_body.push_str(&note.body_smart[..lo]);
    updated_body.push_str(&safe_frag);
    updated_body.push_str(&note.body_smart[hi..]);
    note.body_smart = updated_body;
    note.touch();
    let after = note.clone();
    let _ = s.store.upsert_note(note);
    record_notes_action(s, "ИИ заменил фрагмент заметки", vec![before], vec![after], vec![]);
    s.mark_note_mutated();
    s.set_toast("Выделенный фрагмент заменён (1 шаг Отмены)", None);
    true
}

fn apply_to_note_replace(s: &mut AppState, prev: &AiPanelResult) -> bool {
    let raw_md = prev.note_markdown.as_deref().unwrap_or(&prev.reply).trim();
    if raw_md.is_empty() {
        return false;
    }
    let Some(mut note) = target_note_for_edit(s) else {
        return apply_to_new_note(s, prev);
    };
    let before = note.clone();
    let (safe_md, restored) = preserve_joplin_links(&before.body_smart, raw_md);
    s.ai_panel.restored_links_count = restored.len();
    crate::prefs_controller::maybe_snapshot_note_revision(s, &before, "before_ai", true);
    crate::history_sync::push_note_local_snapshot(s, &before);
    note.body_smart = safe_md;
    note.touch();
    let after = note.clone();
    let _ = s.store.upsert_note(note);
    record_notes_action(s, "ИИ обновил заметку", vec![before], vec![after], vec![]);
    s.mark_note_mutated();
    s.set_toast("Заметка обновлена (1 шаг Отмены)", None);
    true
}

fn apply_to_note_append(s: &mut AppState, prev: &AiPanelResult) -> bool {
    let raw_md = prev.note_markdown.as_deref().unwrap_or(&prev.reply).trim();
    if raw_md.is_empty() {
        return false;
    }
    let Some(mut note) = target_note_for_edit(s) else {
        return apply_to_new_note(s, prev);
    };
    let before = note.clone();
    crate::prefs_controller::maybe_snapshot_note_revision(s, &before, "before_ai", true);
    crate::history_sync::push_note_local_snapshot(s, &before);
    if note.body_smart.trim().is_empty() {
        note.body_smart = raw_md.to_string();
    } else {
        note.body_smart = format!("{}\n\n{raw_md}", note.body_smart.trim_end());
    }
    note.touch();
    let after = note.clone();
    let _ = s.store.upsert_note(note);
    record_notes_action(s, "ИИ дописал в заметку", vec![before], vec![after], vec![]);
    s.mark_note_mutated();
    s.set_toast("Результат добавлен в конец заметки (1 шаг Отмены)", None);
    true
}

fn apply_to_new_note(s: &mut AppState, prev: &AiPanelResult) -> bool {
    let body = if let Some(md) = &prev.note_markdown {
        md.clone()
    } else if !prev.table_rows.is_empty() {
        prev.table_rows.iter().map(|r| format!("- {}", r.cells.join(" | "))).collect::<Vec<_>>().join("\n")
    } else {
        prev.reply.clone()
    };
    if body.trim().is_empty() {
        return false;
    }
    let first_line = body
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("Заметка из ИИ-Студии")
        .trim_start_matches('#')
        .trim();
    let title: String = first_line.chars().take(64).collect();
    let fid = s.default_folder_id();
    let mut note = Note::new_text(fid, if title.is_empty() { format!("ИИ-Заметка {}", Utc::now().format("%d.%m")) } else { title }, false);
    note.body_smart = body;
    let id = note.id.clone();
    let snap = note.clone();
    let _ = s.store.upsert_note(note);
    crate::editor_controller::select_note(s, &id);
    record_notes_action(s, "ИИ создал новую заметку", vec![], vec![snap], vec![id]);
    s.mark_note_mutated();
    s.set_toast("Создана новая заметка (1 шаг Отмены)", None);
    true
}
