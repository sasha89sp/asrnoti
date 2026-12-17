use crate::state::AppState;
use crate::todo_scheduler::format_due_badge;
use chrono::{Local, TimeZone, Utc};
use slint::{ModelRc, VecModel};
use std::rc::Rc;
use voicenote_core::{
    compute_stats, extract_internal_links, extract_toc, wrap_preview_spans, EditorViewMode,
    Language, MarkupLanguage, NoteVariant, PreviewBlockKind, PreviewSpan,
};
use voicenote_infra::parse_preview_blocks_with_engine;
use voicenote_ui::{
    InternalLinkItem, MainWindow, NoteTagChipItem, PreviewBlockItem, PreviewSpanItem,
    PreviewSpanLineItem, PreviewTableCellItem, ResourceItem, RevisionItem, TocItem,
};

pub fn project_selected_editor(state: &AppState, ui: &MainWindow) {
    let en = state.config.language == Language::En;
    let notebooks = state.store.list_notebooks();

    let Some(note) = state.selected_note() else {
        ui.set_selected_title("".into());
        ui.set_selected_body("".into());
        ui.set_selected_folder_name("".into());
        ui.set_selected_folder_id("".into());
        ui.set_selected_tags(ModelRc::from(Rc::new(VecModel::<NoteTagChipItem>::default())));
        ui.set_preview_blocks(ModelRc::from(Rc::new(VecModel::<PreviewBlockItem>::default())));
        ui.set_toc_items(ModelRc::from(Rc::new(VecModel::<TocItem>::default())));
        ui.set_revisions(ModelRc::from(Rc::new(VecModel::<RevisionItem>::default())));
        ui.set_resources(ModelRc::from(Rc::new(VecModel::<ResourceItem>::default())));
        ui.set_internal_links(ModelRc::from(Rc::new(VecModel::<InternalLinkItem>::default())));
        ui.set_selected_has_audio(false);
        ui.set_selected_todo_completed(false);
        ui.set_selected_note_id("".into());
        ui.set_selected_due_label("".into());
        ui.set_selected_due_date_input("".into());
        ui.set_selected_due_time_input("".into());
        ui.set_selected_due_overdue(false);
        ui.set_selected_repeat("".into());
        ui.set_selected_priority(0);
        ui.set_can_undo_edit(false);
        ui.set_can_redo_edit(false);
        ui.set_autosave_label(if en { "Saved" } else { "Сохранено" }.into());
        return;
    };

    let switched_note = ui.get_selected_note_id().as_str() != note.id.as_str();
    let body = match state.note_variant {
        NoteVariant::Smart => &note.body_smart,
        NoteVariant::Verbatim => &note.body_verbatim,
    };
    let is_html = note.markup_language == MarkupLanguage::Html;

    let folder_name = notebooks
        .iter()
        .find(|f| f.id == note.folder_id)
        .map(|f| f.title.clone())
        .unwrap_or_default();
    ui.set_selected_folder_name(folder_name.into());
    ui.set_selected_folder_id(note.folder_id.clone().into());

    let tag_chips: Vec<NoteTagChipItem> = note
        .tags
        .iter()
        .map(|t| NoteTagChipItem { name: t.clone().into() })
        .collect();
    ui.set_selected_tags(ModelRc::from(Rc::new(VecModel::from(tag_chips))));

    if !matches!(state.view_mode, EditorViewMode::Edit) {
        let wrap_cols = if state.platform.is_mobile()
            || matches!(state.view_mode, EditorViewMode::Split)
        {
            42
        } else {
            76
        };
        let blocks: Vec<PreviewBlockItem> =
            parse_preview_blocks_with_engine(body, is_html, state.config.engines.markdown_preview)
                .into_iter()
                .map(|b| {
                    let wrapped_lines: Vec<PreviewSpanLineItem> =
                        wrap_preview_spans(&b.spans, wrap_cols)
                            .into_iter()
                            .map(|ln| PreviewSpanLineItem {
                                spans: ModelRc::from(Rc::new(VecModel::from(
                                    ln.into_iter().map(to_preview_span_ui).collect::<Vec<_>>(),
                                ))),
                            })
                            .collect();
                    let cells: Vec<PreviewTableCellItem> = b
                        .cells
                        .into_iter()
                        .map(|c| PreviewTableCellItem {
                            spans: ModelRc::from(Rc::new(VecModel::from(
                                c.spans.into_iter().map(to_preview_span_ui).collect::<Vec<_>>(),
                            ))),
                            text: c.text.into(),
                            align: i32::from(c.align),
                        })
                        .collect();
                    let span_items: Vec<PreviewSpanItem> =
                        b.spans.into_iter().map(to_preview_span_ui).collect();
                    PreviewBlockItem {
                        kind: preview_kind_key(b.kind).into(),
                        text: b.text.into(),
                        spans: ModelRc::from(Rc::new(VecModel::from(span_items))),
                        wrapped_lines: ModelRc::from(Rc::new(VecModel::from(wrapped_lines))),
                        cells: ModelRc::from(Rc::new(VecModel::from(cells))),
                        indent_level: i32::from(b.indent),
                        marker: b.marker.into(),
                        checked: b.checked,
                        line_index: b.line_index as i32,
                        target_id: b.target_id.into(),
                    }
                })
                .collect();
        ui.set_preview_blocks(ModelRc::from(Rc::new(VecModel::from(blocks))));
    } else if switched_note {
        ui.set_preview_blocks(ModelRc::from(Rc::new(VecModel::<PreviewBlockItem>::default())));
    }

    let stats = compute_stats(body);
    let toc: Vec<TocItem> = extract_toc(body)
        .into_iter()
        .map(|h| TocItem {
            title: h.title.into(),
            level: i32::from(h.level),
        })
        .collect();
    ui.set_toc_items(ModelRc::from(Rc::new(VecModel::from(toc))));

    if switched_note || ui.get_revisions_modal_open() {
        let revs: Vec<RevisionItem> = state
            .store
            .list_revisions(&note.id)
            .into_iter()
            .map(|r| {
                let dt = Local
                    .timestamp_millis_opt(r.created_at)
                    .single()
                    .unwrap_or_else(Local::now);
                let origin_label = match r.origin.as_str() {
                    "autosave" => if en { "Autosave" } else { "Автосохранение" },
                    "before_ai" => if en { "Before AI" } else { "До ИИ-правки" },
                    "before_rollback" => if en { "Before restore" } else { "До отката" },
                    "retranscribe" => if en { "Retranscribe" } else { "Перераспознавание" },
                    other => other,
                };
                RevisionItem {
                    id: r.id.into(),
                    title: r.title.into(),
                    time_label: dt.format("%d.%m.%Y %H:%M").to_string().into(),
                    origin: origin_label.into(),
                    preview: r.body.lines().next().unwrap_or("").to_string().into(),
                    full_body: r.body.into(),
                }
            })
            .collect();
        ui.set_revisions(ModelRc::from(Rc::new(VecModel::from(revs))));
    }

    let resources: Vec<ResourceItem> = note
        .resources
        .iter()
        .map(|r| ResourceItem {
            id: r.id.clone().into(),
            filename: r.filename.clone().into(),
            mime: r.mime.clone().into(),
            size_label: format!("{} {}", (r.size_bytes / 1024).max(1), if en { "KB" } else { "КБ" }).into(),
        })
        .collect();
    ui.set_resources(ModelRc::from(Rc::new(VecModel::from(resources))));

    let links: Vec<InternalLinkItem> = extract_internal_links(body)
        .into_iter()
        .filter_map(|(lbl, target_id)| {
            if target_id.contains('/') {
                let chip = if lbl.trim().is_empty() {
                    format!("📊 {target_id}")
                } else {
                    format!("📊 {}", lbl.trim())
                };
                return Some(InternalLinkItem {
                    target_id: target_id.into(),
                    label: chip.into(),
                });
            }
            state
                .store
                .get_note(&target_id)
                .map(|target| InternalLinkItem {
                    target_id: target.id.into(),
                    label: target.title.into(),
                })
        })
        .collect();
    ui.set_internal_links(ModelRc::from(Rc::new(VecModel::from(links))));

    if ui.get_selected_title().as_str() != note.title.as_str() {
        ui.set_selected_title(note.title.clone().into());
    }
    if ui.get_selected_body().as_str() != body.as_str() {
        ui.set_selected_body(body.clone().into());
    }
    if switched_note {
        ui.set_selected_note_id(note.id.clone().into());
        let scroll_y = state
            .editor_memory
            .get(&note.id)
            .map(|m| m.scroll_y_px)
            .unwrap_or(0.0);
        let (sel_start, sel_end) = state
            .editor_memory
            .resolve_selection_in_text(&note.id, body)
            .unwrap_or((0, 0));
        let focus_editor = !state.platform.is_mobile()
            && !matches!(state.view_mode, voicenote_core::EditorViewMode::Preview)
            && (sel_end > sel_start || sel_start > 0);
        if scroll_y > 0.5 || sel_end > sel_start || sel_start > 0 {
            ui.invoke_restore_editor_view(scroll_y, sel_start, sel_end, focus_editor);
        }
    }
    ui.set_selected_starred(note.is_starred);
    ui.set_selected_is_todo(note.is_todo);
    ui.set_selected_todo_completed(note.todo_completed.is_some());
    let (due_lbl, due_overdue) =
        format_due_badge(note.todo_due, Utc::now().timestamp_millis(), en);
    let due_changed = ui.get_selected_due_label().as_str() != due_lbl.as_str();
    ui.set_selected_due_label(due_lbl.into());
    ui.set_selected_due_overdue(due_overdue);
    if switched_note || due_changed {
        if let Some(due_ms) = note.todo_due {
            let dt = Local
                .timestamp_millis_opt(due_ms)
                .single()
                .unwrap_or_else(Local::now);
            ui.set_selected_due_date_input(dt.format("%d.%m.%Y").to_string().into());
            ui.set_selected_due_time_input(dt.format("%H:%M").to_string().into());
        } else {
            let default_dt = Local::now();
            ui.set_selected_due_date_input(default_dt.format("%d.%m.%Y").to_string().into());
            ui.set_selected_due_time_input("09:00".into());
        }
    }
    ui.set_selected_repeat(note.todo_repeat.clone().unwrap_or_default().into());
    ui.set_selected_priority(i32::from(note.todo_priority));
    ui.set_selected_is_trashed(note.is_trashed);
    ui.set_selected_is_html(is_html);
    ui.set_selected_is_conflict(note.is_conflict);
    ui.set_selected_has_audio(note.audio_duration_secs > 0 || note.audio_blob_id.is_some());
    ui.set_is_audio_playing(state.playback.is_playing());
    ui.set_audio_play_progress(state.playback.progress_fraction());
    ui.set_selected_has_summary_sources(!note.source_note_ids.is_empty());
    ui.set_selected_summary_source_count(note.source_note_ids.len() as i32);
    ui.set_word_char_stats(if en {
        format!("{} words · {} chars", stats.words, stats.chars)
    } else {
        format!("{} слов · {} симв.", stats.words, stats.chars)
    }.into());
    ui.set_audio_duration_label(
        format!(
            "{}: {:02}:{:02}",
            if en { "Audio" } else { "Аудио" },
            note.audio_duration_secs / 60,
            note.audio_duration_secs % 60
        )
        .into(),
    );
    ui.set_can_undo_edit(crate::history_sync::can_undo_selected_note(state));
    ui.set_can_redo_edit(crate::history_sync::can_redo_selected_note(state));
    ui.set_autosave_label(if en { "Saved" } else { "Сохранено" }.into());
}

fn to_preview_span_ui(sp: PreviewSpan) -> PreviewSpanItem {
    PreviewSpanItem {
        text: sp.text.into(),
        bold: sp.bold,
        italic: sp.italic,
        underline: sp.underline,
        strike: sp.strike,
        is_code: sp.is_code,
    }
}

fn preview_kind_key(kind: PreviewBlockKind) -> &'static str {
    match kind {
        PreviewBlockKind::H1 => "h1",
        PreviewBlockKind::H2 => "h2",
        PreviewBlockKind::H3 => "h3",
        PreviewBlockKind::H4 => "h4",
        PreviewBlockKind::H5 => "h5",
        PreviewBlockKind::H6 => "h6",
        PreviewBlockKind::Quote => "quote",
        PreviewBlockKind::Callout => "callout",
        PreviewBlockKind::BulletItem => "bullet",
        PreviewBlockKind::OrderedItem => "ordered",
        PreviewBlockKind::TodoItem => "todo",
        PreviewBlockKind::HorizontalRule => "hr",
        PreviewBlockKind::InternalLink => "link",
        PreviewBlockKind::CodeBlock => "code",
        PreviewBlockKind::TableHeader => "table_hdr",
        PreviewBlockKind::TableRow => "table_row",
        PreviewBlockKind::Paragraph => "p",
    }
}
