use crate::state::AppState;
use voicenote_core::{
    format_cell_ref, generate_joplin_id, AiContextItem, AiContextItemKind, AiTargetKind,
    ScopeFilter,
};
use voicenote_infra::{
    attachment_sha256_hex, build_sheet_ai_context, AiPanelContextMode, AiTableScope,
};
use voicenote_ui::{AiOverviewUiItem, AiPickerUiItem, AiTargetOptionUiItem};

/// Populates AI Studio context chips and default apply target from the current active workspace
/// (implements all 5 auto-context scenarios: Free, Fragment, Notes, Tasks, Tables/Sheets/Range).
pub fn capture_context_for_open(s: &mut AppState) {
    s.ai_panel.context_items.clear();
    s.ai_panel.rev_conflict_text.clear();
    s.ai_panel.preview_note_before.clear();
    s.ai_panel.json_fallback_visible = false;

    match s.active_scope {
        ScopeFilter::Tables => {
            s.ai_panel.context_mode = AiPanelContextMode::Tables;
            capture_tables_context(s);
        }
        ScopeFilter::Todo => {
            s.ai_panel.context_mode = AiPanelContextMode::Tasks;
            capture_tasks_context(s);
        }
        _ => {
            s.ai_panel.context_mode = AiPanelContextMode::Notes;
            capture_notes_context(s);
        }
    }

    let mut key_parts: Vec<&str> = s.ai_panel.context_items.iter().map(|c| c.id.as_str()).collect();
    key_parts.sort_unstable();
    let new_key = key_parts.join("|");
    if !s.ai_panel.active_context_key.is_empty() && new_key != s.ai_panel.active_context_key {
        if !s.ai_panel.messages.is_empty() {
            crate::ai_panel_worker::persist_current_session(s);
        }
        s.ai_panel.messages.clear();
        s.ai_panel.preview = None;
        s.ai_panel.error_text.clear();
        s.ai_panel.status_text.clear();
        s.ai_panel.restored_links_count = 0;
        s.ai_panel.right_pane_mode = "overview".into();
        s.ai_panel.session_id = generate_joplin_id();
    }
    s.ai_panel.active_context_key = new_key;

    sync_context_mode_and_default_target(s);
}

fn capture_tables_context(s: &mut AppState) {
    let wbs = s.store.list_workbooks();
    let all_sheets = s.store.list_sheets(None);

    // 1. Checked workbooks / sheets take priority when user marked checkboxes
    if s.tables.checked_tables_count() > 0 {
        for wb_id in &s.tables.checked_workbook_ids {
            if let Some(wb) = wbs.iter().find(|w| &w.id == wb_id && w.deleted_at.is_none()) {
                let wb_sheets: Vec<_> = all_sheets
                    .iter()
                    .filter(|sh| sh.workbook_id == wb.id && sh.deleted_at.is_none())
                    .collect();
                let chars: usize = wb_sheets.iter().map(|sh| estimate_sheet_chars(sh)).sum();
                s.ai_panel.context_items.push(mk_ctx(
                    format!("wb:{}", wb.id), AiContextItemKind::Workbook, wb.id.clone(), String::new(),
                    format!("Таблица «{}»", wb.title), format!("Листов: {} · ~{} симв.", wb_sheets.len(), chars),
                    chars.max(120), Some(wb.rev),
                ));
            }
        }
        for sh_id in &s.tables.checked_sheet_ids {
            if let Some(sh) = all_sheets.iter().find(|x| &x.id == sh_id && x.deleted_at.is_none()) {
                let wb_title = wbs.iter().find(|w| w.id == sh.workbook_id).map(|w| w.title.as_str()).unwrap_or("Таблица");
                let chars = estimate_sheet_chars(sh);
                s.ai_panel.context_items.push(mk_ctx(
                    format!("sh:{}", sh.id), AiContextItemKind::Sheet, sh.id.clone(), sh.workbook_id.clone(),
                    format!("{wb_title} / {}", sh.name), format!("Лист rev #{} · строк: {}", sh.rev, sh.max_used_row() + 1),
                    chars.max(80), Some(sh.rev),
                ));
            }
        }
        return;
    }

    // 2. Otherwise active sheet — check if user highlighted a multi-cell range
    let Some(sh) = all_sheets
        .iter()
        .find(|x| x.id == s.tables.active_sheet_id && x.deleted_at.is_none())
    else {
        return;
    };
    let (r1, c1, r2, c2) = s.tables.selection_bounds();
    let is_multi_range = r2 > r1 || c2 > c1;
    if is_multi_range {
        s.ai_panel.table_scope = AiTableScope::Selection;
        let range_ref = format!("{}:{}", format_cell_ref(r1, c1), format_cell_ref(r2, c2));
        let est = ((r2 - r1 + 1) as usize * (c2 - c1 + 1) as usize * 18).max(100);
        s.ai_panel.context_items.push(mk_ctx(
            format!("rng:{}", sh.id), AiContextItemKind::SheetRange, sh.id.clone(), sh.workbook_id.clone(),
            format!("{} · {}", sh.name, range_ref), format!("Выделенный диапазон {range_ref} + шапка (rev #{})", sh.rev),
            est, Some(sh.rev),
        ));
    } else {
        if s.ai_panel.table_scope == AiTableScope::Selection { s.ai_panel.table_scope = AiTableScope::HeaderPlus20; }
        let chars = estimate_sheet_chars(sh);
        s.ai_panel.context_items.push(mk_ctx(
            format!("sh:{}", sh.id), AiContextItemKind::Sheet, sh.id.clone(), sh.workbook_id.clone(),
            format!("Лист «{}»", sh.name),
            format!("Строк: {} · колонок: {} · rev #{}", sh.max_used_row() + 1, sh.max_used_col() + 1, sh.rev),
            chars.max(80), Some(sh.rev),
        ));
    }
}

fn capture_tasks_context(s: &mut AppState) {
    let notes = s.store.list_notes();
    if !s.checked_ids.is_empty() {
        for n in notes.iter().filter(|n| !n.is_trashed && s.checked_ids.contains(&n.id)) {
            s.ai_panel.context_items.push(mk_ctx(
                format!("task:{}", n.id), AiContextItemKind::Task, n.id.clone(), String::new(),
                truncate_label(&n.title, 26), format!("Задача · приоритет {} · {} симв.", n.todo_priority, n.body_smart.len()),
                n.title.len() + n.body_smart.len() + 40, Some(n.rev),
            ));
        }
        return;
    }
    if let Some(n) = s.selected_note().filter(|n| n.is_todo && !n.is_trashed) {
        s.ai_panel.context_items.push(mk_ctx(
            format!("task:{}", n.id), AiContextItemKind::Task, n.id.clone(), String::new(),
            truncate_label(&n.title, 26), format!("Активная задача · {} симв.", n.body_smart.len()),
            n.title.len() + n.body_smart.len() + 40, Some(n.rev),
        ));
    }
}

fn capture_notes_context(s: &mut AppState) {
    let notes = s.store.list_notes();
    if !s.checked_ids.is_empty() {
        for n in notes.iter().filter(|n| !n.is_trashed && s.checked_ids.contains(&n.id)) {
            let kind = if n.is_todo { AiContextItemKind::Task } else { AiContextItemKind::Note };
            s.ai_panel.context_items.push(mk_ctx(
                format!("note:{}", n.id), kind, n.id.clone(), String::new(),
                truncate_label(&n.title, 26),
                format!("{} · {} симв.", if n.is_todo { "Задача" } else { "Заметка" }, n.body_smart.len()),
                n.title.len() + n.body_smart.len() + 30, Some(n.rev),
            ));
        }
        return;
    }

    if let Some(n) = s.selected_note().filter(|n| !n.is_trashed) {
        if let Some((lo, hi)) = s.editor_memory.resolve_selection_in_text(&n.id, &n.body_smart) {
            let (lo_u, hi_u) = (lo.max(0) as usize, hi.max(0) as usize);
            if hi_u > lo_u
                && hi_u <= n.body_smart.len()
                && n.body_smart.is_char_boundary(lo_u)
                && n.body_smart.is_char_boundary(hi_u)
            {
                let frag = &n.body_smart[lo_u..hi_u];
                s.ai_panel.preview_note_before = frag.to_string();
                s.ai_panel.context_items.push(AiContextItem {
                    id: format!("frag:{}", n.id),
                    kind: AiContextItemKind::NoteFragment,
                    entity_id: n.id.clone(),
                    secondary_id: String::new(),
                    label: format!("Фрагмент · {}", truncate_label(&n.title, 18)),
                    detail: format!("Выделенный текст ({} симв.): {}", frag.chars().count(), truncate_label(frag, 80)),
                    estimated_chars: frag.len() + 60,
                    expected_rev: Some(n.rev),
                    sel_start_byte: Some(lo_u),
                    sel_end_byte: Some(hi_u),
                });
                return;
            }
        }
        s.ai_panel.preview_note_before = n.body_smart.clone();
        s.ai_panel.context_items.push(AiContextItem {
            id: format!("note:{}", n.id),
            kind: if n.is_todo { AiContextItemKind::Task } else { AiContextItemKind::Note },
            entity_id: n.id.clone(),
            secondary_id: String::new(),
            label: truncate_label(&n.title, 26),
            detail: format!("Заметка rev #{} · {} симв.", n.rev, n.body_smart.len()),
            estimated_chars: n.title.len() + n.body_smart.len() + 30,
            expected_rev: Some(n.rev),
            sel_start_byte: None,
            sel_end_byte: None,
        });
    }
}

pub fn start_new_free_chat(s: &mut AppState) {
    let ap = &mut s.ai_panel;
    ap.context_items.clear(); ap.messages.clear(); ap.attachments.clear(); ap.attachment_summary_cache.clear();
    ap.preview = None; ap.active_preview_msg_id.clear(); ap.error_text.clear(); ap.status_text.clear();
    ap.rev_conflict_text.clear(); ap.json_fallback_visible = false; ap.preview_note_before.clear();
    ap.restored_links_count = 0; ap.context_mode = AiPanelContextMode::Free;
    ap.active_target = AiTargetKind::NewNote; ap.right_pane_mode = "overview".into();
    ap.session_id = generate_joplin_id();
}

pub fn sync_context_mode_and_default_target(s: &mut AppState) {
    let has_table = s.ai_panel.context_items.iter().any(|c| {
        matches!(c.kind, AiContextItemKind::Workbook | AiContextItemKind::Sheet | AiContextItemKind::SheetRange)
    });
    let has_frag = s.ai_panel.context_items.iter().any(|c| c.kind == AiContextItemKind::NoteFragment);
    let has_note = s.ai_panel.context_items.iter().any(|c| c.kind == AiContextItemKind::Note);
    let has_task = s.ai_panel.context_items.iter().any(|c| c.kind == AiContextItemKind::Task);

    let has_coding = s.ai_panel.context_items.iter().any(|c| {
        matches!(c.kind, AiContextItemKind::ProjectFile | AiContextItemKind::GitHubFile | AiContextItemKind::GitHubLog)
    });
    let coding_configured = !s.config.ai_coding.workspace_path.trim().is_empty() || !s.config.ai_coding.github_repo.trim().is_empty();

    if !has_frag && !has_note {
        s.ai_panel.preview_note_before.clear();
    }
    if has_coding || (s.ai_panel.context_mode == AiPanelContextMode::Coding && coding_configured && s.ai_panel.context_items.is_empty()) {
        s.ai_panel.context_mode = AiPanelContextMode::Coding;
        s.ai_panel.active_target = AiTargetKind::CodingWorkspace;
    } else if s.ai_panel.context_items.is_empty() {
        s.ai_panel.context_mode = AiPanelContextMode::Free;
        if s.ai_panel.attachments.is_empty()
            || matches!(
                s.ai_panel.active_target,
                AiTargetKind::ActiveNoteReplace
                    | AiTargetKind::ActiveNoteAppend
                    | AiTargetKind::ActiveNoteFragment
                    | AiTargetKind::CodingWorkspace
            )
        {
            s.ai_panel.active_target = AiTargetKind::NewNote;
        }
    } else if has_table {
        s.ai_panel.context_mode = AiPanelContextMode::Tables;
        s.ai_panel.active_target = AiTargetKind::ActiveSheet;
    } else if has_frag {
        s.ai_panel.context_mode = AiPanelContextMode::Notes;
        s.ai_panel.active_target = AiTargetKind::ActiveNoteFragment;
    } else if has_task && !has_note {
        s.ai_panel.context_mode = AiPanelContextMode::Tasks;
        s.ai_panel.active_target = AiTargetKind::Tasks;
    } else if has_note {
        s.ai_panel.context_mode = AiPanelContextMode::Notes;
        let single_note = s.ai_panel.context_items.iter().filter(|c| c.kind == AiContextItemKind::Note).count() == 1;
        s.ai_panel.active_target = if single_note { AiTargetKind::ActiveNoteReplace } else { AiTargetKind::NewNote };
    }
}

pub fn build_picker_items(s: &AppState) -> Vec<AiPickerUiItem> {
    let tab = s.ai_panel.picker_tab.as_str();
    let q = s.ai_panel.picker_query.trim().to_lowercase();
    let mut items = Vec::new();

    if tab == "all" || tab == "tables" {
        let wbs = s.store.list_workbooks();
        for sh in s.store.list_sheets(None).into_iter().filter(|x| x.deleted_at.is_none()) {
            let wb_title = wbs.iter().find(|w| w.id == sh.workbook_id).map(|w| w.title.as_str()).unwrap_or("Таблица");
            let title = format!("{wb_title} / {}", sh.name);
            if !q.is_empty() && !title.to_lowercase().contains(&q) { continue; }
            let id = format!("sh:{}", sh.id);
            let is_checked = s.ai_panel.context_items.iter().any(|c| c.entity_id == sh.id);
            items.push(AiPickerUiItem {
                id: id.into(),
                kind: "tables".into(),
                title: title.into(),
                subtitle: format!("Лист · строк: {}", sh.max_used_row() + 1).into(),
                is_checked,
            });
        }
    }

    if tab == "all" || tab == "notes" || tab == "tasks" {
        for n in s.store.list_notes().into_iter().filter(|n| !n.is_trashed) {
            if tab == "notes" && n.is_todo { continue; }
            if tab == "tasks" && !n.is_todo { continue; }
            if !q.is_empty() && !n.title.to_lowercase().contains(&q) { continue; }
            let id = if n.is_todo { format!("task:{}", n.id) } else { format!("note:{}", n.id) };
            let is_checked = s.ai_panel.context_items.iter().any(|c| c.entity_id == n.id);
            items.push(AiPickerUiItem {
                id: id.into(),
                kind: if n.is_todo { "tasks" } else { "notes" }.into(),
                title: n.title.clone().into(),
                subtitle: format!("{} · {} симв.", if n.is_todo { "Задача" } else { "Заметка" }, n.body_smart.len()).into(),
                is_checked,
            });
        }
    }
    if tab == "project" {
        items.extend(crate::coding_context::build_coding_picker_items(s, &q));
    }
    items
}

pub fn toggle_picker_item(s: &mut AppState, raw_id: &str) {
    if let Some(rel) = raw_id.strip_prefix("proj:") {
        crate::coding_context::toggle_coding_context_file(s, false, rel);
        return;
    }
    if let Some(rel) = raw_id.strip_prefix("ghfile:") {
        crate::coding_context::toggle_coding_context_file(s, true, rel);
        return;
    }
    let entity_id = raw_id.split_once(':').map(|(_, r)| r).unwrap_or(raw_id);
    if let Some(pos) = s.ai_panel.context_items.iter().position(|c| c.entity_id == entity_id) {
        s.ai_panel.context_items.remove(pos);
    } else if raw_id.starts_with("sh:") {
        if let Some(sh) = s.store.list_sheets(None).into_iter().find(|x| x.id == entity_id) {
            let chars = estimate_sheet_chars(&sh);
            s.ai_panel.context_items.push(AiContextItem {
                id: raw_id.to_string(),
                kind: AiContextItemKind::Sheet,
                entity_id: sh.id.clone(),
                secondary_id: sh.workbook_id.clone(),
                label: format!("Лист «{}»", sh.name),
                detail: format!("Строк: {} · rev #{}", sh.max_used_row() + 1, sh.rev),
                estimated_chars: chars.max(80),
                expected_rev: Some(sh.rev),
                sel_start_byte: None,
                sel_end_byte: None,
            });
        }
    } else if let Some(n) = s.store.get_note(entity_id) {
        s.ai_panel.context_items.push(AiContextItem {
            id: raw_id.to_string(),
            kind: if n.is_todo { AiContextItemKind::Task } else { AiContextItemKind::Note },
            entity_id: n.id.clone(),
            secondary_id: String::new(),
            label: truncate_label(&n.title, 26),
            detail: format!("{} · {} симв.", if n.is_todo { "Задача" } else { "Заметка" }, n.body_smart.len()),
            estimated_chars: n.title.len() + n.body_smart.len() + 30,
            expected_rev: Some(n.rev),
            sel_start_byte: None,
            sel_end_byte: None,
        });
    }
    sync_context_mode_and_default_target(s);
}

pub fn build_overview_items(s: &AppState) -> Vec<AiOverviewUiItem> {
    let mut out: Vec<AiOverviewUiItem> = s.ai_panel.context_items.iter().map(|c| AiOverviewUiItem {
        kind: c.kind.as_key().into(), title: c.label.clone().into(), detail: c.detail.clone().into(),
    }).collect();
    for att in &s.ai_panel.attachments {
        out.push(AiOverviewUiItem {
            kind: "attachment".into(), title: att.file_name.clone().into(),
            detail: format!("{} · {} КБ", att.mime_type, (att.bytes.len() + 1023) / 1024).into(),
        });
    }
    out
}

pub fn compute_target_options(s: &AppState) -> Vec<AiTargetOptionUiItem> {
    let active_sheet_name = s.store.list_sheets(Some(&s.tables.active_workbook_id)).into_iter()
        .find(|sh| sh.id == s.tables.active_sheet_id).map(|sh| sh.name).unwrap_or_else(|| "Текущий лист".into());
    let has_fragment = s.ai_panel.context_items.iter().any(|c| c.kind == AiContextItemKind::NoteFragment);
    let has_active_note = s.ai_panel.context_items.iter().any(|c| {
        matches!(c.kind, AiContextItemKind::Note | AiContextItemKind::NoteFragment | AiContextItemKind::Task)
    });
    let mut opts = Vec::new();
    let mut push_opt = |kind: AiTargetKind, label: String| {
        opts.push(AiTargetOptionUiItem { id: kind.as_key().into(), label: label.into(), is_active: s.ai_panel.active_target == kind });
    };
    push_opt(AiTargetKind::ActiveSheet, format!("Лист «{active_sheet_name}»"));
    push_opt(AiTargetKind::NewSheet, "+ Новый лист таблицы".into());
    push_opt(AiTargetKind::Tasks, "В Задачи (чек-лист)".into());
    if has_fragment { push_opt(AiTargetKind::ActiveNoteFragment, "Заменить выделенный фрагмент".into()); }
    if has_active_note {
        push_opt(AiTargetKind::ActiveNoteReplace, "Заменить активную заметку".into());
        push_opt(AiTargetKind::ActiveNoteAppend, "+ В конец активной заметки".into());
    }
    push_opt(AiTargetKind::NewNote, "+ Новая заметка".into());
    push_opt(AiTargetKind::CodingWorkspace, "Проект / GitHub (код)".into());
    opts
}

/// Assembles the full textual multi-context block, few-shot sheet examples, and exact budget metrics.
pub fn assemble_multi_context_block(s: &AppState) -> (String, String, usize, usize, usize) {
    let all_sheets = s.store.list_sheets(None);
    let (mut block, mut few_shot) = (String::new(), String::new());
    for item in &s.ai_panel.context_items {
        match item.kind {
            AiContextItemKind::Workbook => {
                let wb_sheets: Vec<_> = all_sheets.iter().filter(|sh| sh.workbook_id == item.entity_id && sh.deleted_at.is_none()).cloned().collect();
                for sh in &wb_sheets {
                    let (ctx, fs) = build_sheet_ai_context(&wb_sheets, &sh.id, s.ai_panel.table_scope, s.tables.selection_bounds());
                    if !ctx.is_empty() { block.push_str(&format!("\n{ctx}\n")); }
                    if few_shot.is_empty() && !fs.is_empty() { few_shot = fs; }
                }
            }
            AiContextItemKind::Sheet | AiContextItemKind::SheetRange => {
                let scope = if item.kind == AiContextItemKind::SheetRange { AiTableScope::Selection } else { s.ai_panel.table_scope };
                let (ctx, fs) = build_sheet_ai_context(&all_sheets, &item.entity_id, scope, s.tables.selection_bounds());
                if !ctx.is_empty() { block.push_str(&format!("\n{ctx}\n")); }
                if few_shot.is_empty() && !fs.is_empty() { few_shot = fs; }
            }
            AiContextItemKind::NoteFragment => {
                if let Some(n) = s.store.get_note(&item.entity_id) {
                    let lo = item.sel_start_byte.unwrap_or(0).min(n.body_smart.len());
                    let hi = item.sel_end_byte.unwrap_or(n.body_smart.len()).min(n.body_smart.len());
                    let frag = if hi > lo && n.body_smart.is_char_boundary(lo) && n.body_smart.is_char_boundary(hi) { &n.body_smart[lo..hi] } else { n.body_smart.as_str() };
                    block.push_str(&format!("\n### Выделенный фрагмент из «{}»\n{}\n", n.title, frag));
                }
            }
            AiContextItemKind::Note | AiContextItemKind::Task => {
                if let Some(n) = s.store.get_note(&item.entity_id) {
                    let kind_lbl = if n.is_todo { "Задача" } else { "Заметка" };
                    block.push_str(&format!("\n### {kind_lbl}: «{}»\n{}\n", n.title, n.body_smart));
                }
            }
            AiContextItemKind::Attachment => {}
            AiContextItemKind::ProjectFile | AiContextItemKind::GitHubFile | AiContextItemKind::GitHubLog => {
                crate::coding_context::append_coding_context_item(s, item, &mut block);
            }
        }
    }
    let (mut img_count, mut pdf_count) = (0usize, 0usize);
    for att in &s.ai_panel.attachments {
        let low = att.mime_type.to_ascii_lowercase();
        if low.starts_with("image/") { img_count += 1; } else if low == "application/pdf" { pdf_count += 1; }
        let hash = attachment_sha256_hex(&att.bytes);
        if let Some(cached) = s.ai_panel.attachment_summary_cache.get(&hash) {
            block.push_str(&format!("\n### Кэш разбора вложения «{}»\n{}\n", att.file_name, cached));
        }
    }
    let total_chars = block.chars().count() + few_shot.chars().count();
    (block, few_shot, total_chars, img_count, pdf_count)
}

/// Checks whether any captured context item was modified externally (`rev` changed) since capture.
pub fn check_rev_conflicts(s: &AppState) -> Option<String> {
    let all_sheets = s.store.list_sheets(None);
    for item in &s.ai_panel.context_items {
        let Some(expected) = item.expected_rev else { continue };
        match item.kind {
            AiContextItemKind::Sheet | AiContextItemKind::SheetRange => {
                if let Some(live) = all_sheets.iter().find(|sh| sh.id == item.entity_id) {
                    if live.rev != expected {
                        return Some(format!(
                            "Лист «{}» изменился (rev #{expected} → #{}). Нажмите «Пересобрать», чтобы не потерять правки.",
                            live.name, live.rev
                        ));
                    }
                }
            }
            AiContextItemKind::Note | AiContextItemKind::NoteFragment | AiContextItemKind::Task => {
                if let Some(live) = s.store.get_note(&item.entity_id) {
                    if live.rev != expected {
                        return Some(format!(
                            "Заметка «{}» изменилась (rev #{expected} → #{}). Нажмите «Пересобрать» перед применением.",
                            live.title, live.rev
                        ));
                    }
                }
            }
            _ => {}
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn mk_ctx(
    id: String, kind: AiContextItemKind, entity_id: String, secondary_id: String,
    label: String, detail: String, estimated_chars: usize, expected_rev: Option<u64>,
) -> AiContextItem {
    AiContextItem {
        id, kind, entity_id, secondary_id, label, detail, estimated_chars, expected_rev,
        sel_start_byte: None, sel_end_byte: None,
    }
}

fn estimate_sheet_chars(sh: &voicenote_core::Sheet) -> usize {
    sh.cells.values().flat_map(|row| row.values()).map(|c| c.raw.len() + 3).sum()
}

fn truncate_label(s: &str, max_chars: usize) -> String {
    let clean = s.trim().replace('\n', " ");
    if clean.chars().count() <= max_chars { clean } else {
        format!("{}…", clean.chars().take(max_chars.saturating_sub(1)).collect::<String>())
    }
}
