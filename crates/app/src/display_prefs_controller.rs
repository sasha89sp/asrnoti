use crate::controller::refresh;
use crate::state::AppState;
use crate::table_controller::mutate_active_sheet;
use slint::{ComponentHandle, Weak};
use std::sync::{Arc, Mutex};
use voicenote_core::{
    bg_mode_label, clamp_notes_line_height_pct, cycle_tables_font_family, font_preset_label,
    normalize_bg_mode, normalize_font_family_key, parse_font_size_input, EditorFontSize, Language,
};
use voicenote_infra::save_json_atomic;
use voicenote_ui::{AppPrefsState, DetachedTableWindow, MainWindow, TablesState, Theme};

fn sync_legacy_font_bucket(px: f32) -> EditorFontSize {
    if px < 11.8 { EditorFontSize::Small } else if px > 13.5 { EditorFontSize::Large } else { EditorFontSize::Medium }
}

/// Projects display/typography & table appearance preferences to `Theme`, `AppPrefsState`, and `TablesState`.
pub fn project_display_prefs_to_ui(state: &AppState, ui: &MainWindow) {
    let en = state.config.language == Language::En;
    let d = &state.config.display;
    let lh = f32::from(clamp_notes_line_height_pct(i32::from(d.notes_line_height_pct))) / 100.0;
    let notes_bg = d.effective_notes_bg_mode();
    let tables_bg = d.effective_tables_bg_mode();
    let notes_fs = d.effective_notes_font_size_px(state.config.editor_font_size.as_px());

    let theme = ui.global::<Theme>();
    theme.set_notes_font_family(d.notes_font_family.clone().into());
    theme.set_notes_line_height(lh);
    theme.set_notes_clean_mode(d.notes_clean_mode);
    theme.set_notes_bg_mode(notes_bg.into());
    theme.set_editor_font_size(notes_fs);
    theme.set_tables_font_family(d.tables_font_family.clone().into());
    theme.set_tables_pure_black(d.tables_pure_black_bg);
    theme.set_tables_bg_mode(tables_bg.into());

    let prefs = ui.global::<AppPrefsState>();
    prefs.set_notes_font_family(d.notes_font_family.clone().into());
    prefs.set_notes_font_label(font_preset_label(&d.notes_font_family, en).into());
    prefs.set_notes_line_height_pct(i32::from(clamp_notes_line_height_pct(i32::from(
        d.notes_line_height_pct,
    ))));
    prefs.set_notes_clean_mode(d.notes_clean_mode);
    prefs.set_notes_bg_mode(notes_bg.into());
    prefs.set_notes_bg_label(bg_mode_label(notes_bg, en).into());
    prefs.set_notes_font_size(notes_fs);
    prefs.set_notes_font_size_label(format!("{:.1}", notes_fs).trim_end_matches(".0").to_string().into());
    prefs.set_tables_font_family(d.tables_font_family.clone().into());
    prefs.set_tables_font_label(font_preset_label(&d.tables_font_family, en).into());
    prefs.set_tables_show_grid(d.tables_show_grid);
    prefs.set_tables_pure_black_bg(d.tables_pure_black_bg);
    prefs.set_tables_bg_mode(tables_bg.into());
    prefs.set_tables_bg_label(bg_mode_label(tables_bg, en).into());
    prefs.set_tables_font_size(i32::from(d.tables_font_size));
    prefs.set_tables_text_overflow(d.tables_text_overflow);

    let ts = ui.global::<TablesState>();
    project_table_display_to_global(state, &ts, en);
}

pub fn project_display_prefs_to_detached(state: &AppState, win: &DetachedTableWindow) {
    let d = &state.config.display;
    let tables_bg = d.effective_tables_bg_mode();
    let theme = win.global::<Theme>();
    theme.set_tables_font_family(d.tables_font_family.clone().into());
    theme.set_tables_pure_black(d.tables_pure_black_bg);
    theme.set_tables_bg_mode(tables_bg.into());
}

pub fn project_table_display_to_global(state: &AppState, ts: &TablesState<'_>, en: bool) {
    let d = &state.config.display;
    let tables_bg = d.effective_tables_bg_mode();
    ts.set_font_family(d.tables_font_family.clone().into());
    ts.set_font_label(font_preset_label(&d.tables_font_family, en).into());
    ts.set_bg_mode(tables_bg.into());
    ts.set_bg_label(bg_mode_label(tables_bg, en).into());
    ts.set_show_grid(d.tables_show_grid);
    ts.set_pure_black_bg(d.tables_pure_black_bg);
    ts.set_text_overflow(d.tables_text_overflow);
}

/// Binds Notes/Tables display & typography callbacks on `AppPrefsState`.
pub fn bind_display_prefs_callbacks(ui: &MainWindow, state: &Arc<Mutex<AppState>>) {
    let g = ui.global::<AppPrefsState>();
    let weak = ui.as_weak();

    let (st, w) = (state.clone(), weak.clone());
    g.on_set_notes_font_family(move |family| {
        if let Ok(mut s) = st.lock() {
            let fam = normalize_font_family_key(family.as_str());
            s.config.display.notes_font_family = fam;
            s.bump_config_rev();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_set_notes_line_height_pct(move |pct| {
        if let Ok(mut s) = st.lock() {
            s.config.display.notes_line_height_pct = clamp_notes_line_height_pct(pct);
            s.bump_config_rev();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_set_notes_clean_mode(move |clean| {
        if let Ok(mut s) = st.lock() {
            let en = s.config.language == Language::En;
            s.config.display.notes_clean_mode = clean;
            s.bump_config_rev();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
            let msg = if clean {
                if en { "Notes view: Clean (Joplin)" } else { "Вид заметок: Чистый (Joplin)" }
            } else {
                if en { "Notes view: Classic" } else { "Вид заметок: Обычный" }
            };
            s.set_toast(msg, None);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_set_notes_bg_mode(move |mode| {
        if let Ok(mut s) = st.lock() {
            let en = s.config.language == Language::En;
            let m = normalize_bg_mode(mode.as_str());
            s.config.display.notes_bg_mode = m.to_string();
            s.bump_config_rev();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
            let lbl = bg_mode_label(m, en);
            s.set_toast(if en { format!("Notes background: {lbl}") } else { format!("Фон заметок: {lbl}") }, None);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_set_notes_font_size_px(move |px| {
        if let Ok(mut s) = st.lock() {
            s.config.display.set_notes_font_size_px(px);
            s.config.editor_font_size = sync_legacy_font_bucket(px);
            s.bump_config_rev();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_set_notes_font_size_text(move |raw| {
        let Some(px) = parse_font_size_input(raw.as_str()) else { return; };
        if let Ok(mut s) = st.lock() {
            s.config.display.set_notes_font_size_px(px);
            s.config.editor_font_size = sync_legacy_font_bucket(px);
            s.bump_config_rev();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_set_tables_font_family(move |family| {
        if let Ok(mut s) = st.lock() {
            s.config.display.tables_font_family = normalize_font_family_key(family.as_str());
            s.bump_config_rev();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_set_tables_show_grid(move |show| {
        if let Ok(mut s) = st.lock() {
            s.config.display.tables_show_grid = show;
            s.bump_config_rev();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_set_tables_pure_black_bg(move |black| {
        if let Ok(mut s) = st.lock() {
            s.config.display.tables_pure_black_bg = black;
            s.config.display.tables_bg_mode = if black { "black" } else { "grey" }.to_string();
            s.bump_config_rev();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
        }
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_set_tables_bg_mode(move |mode| {
        if let Ok(mut s) = st.lock() {
            let en = s.config.language == Language::En;
            let m = normalize_bg_mode(mode.as_str());
            s.config.display.tables_bg_mode = m.to_string();
            s.config.display.tables_pure_black_bg = m == "black";
            s.bump_config_rev();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
            let lbl = bg_mode_label(m, en);
            s.set_toast(if en { format!("Table background: {lbl}") } else { format!("Фон таблиц: {lbl}") }, None);
        }
        crate::table_presenter::refresh_tables_fast(&st, &w);
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_set_tables_font_size_pt(move |pt| {
        if let Ok(mut s) = st.lock() {
            s.config.display.tables_font_size = (pt as i32).clamp(6, 48) as u8;
            s.bump_config_rev();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
        }
        crate::table_presenter::refresh_tables_fast(&st, &w);
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_set_tables_font_size_text(move |raw| {
        let Some(pt) = parse_font_size_input(raw.as_str()) else { return; };
        if let Ok(mut s) = st.lock() {
            s.config.display.tables_font_size = pt.round().clamp(6.0, 48.0) as u8;
            s.bump_config_rev();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
        }
        crate::table_presenter::refresh_tables_fast(&st, &w);
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    g.on_set_tables_text_overflow(move |overflow| {
        if let Ok(mut s) = st.lock() {
            s.config.display.tables_text_overflow = overflow;
            s.bump_config_rev();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
        }
        refresh(&st, &w);
    });
}

/// Binds quick Tables appearance toggles on `TablesState` (works for both MainWindow and DetachedTableWindow).
pub fn bind_table_display_callbacks_on_global(
    ts: &TablesState<'_>,
    state: &Arc<Mutex<AppState>>,
    weak: &Weak<MainWindow>,
) {
    let (st, w) = (state.clone(), weak.clone());
    ts.on_toggle_show_grid(move || {
        if let Ok(mut s) = st.lock() {
            let en = s.config.language == Language::En;
            s.config.display.tables_show_grid = !s.config.display.tables_show_grid;
            let show = s.config.display.tables_show_grid;
            s.bump_config_rev();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
            s.set_toast(
                if show {
                    if en { "Table gridlines: Shown" } else { "Сетка таблицы: показана" }
                } else {
                    if en { "Table gridlines: Hidden" } else { "Сетка таблицы: скрыта" }
                },
                None,
            );
        }
        crate::table_presenter::refresh_tables_fast(&st, &w);
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_toggle_pure_black_bg(move || {
        if let Ok(mut s) = st.lock() {
            let en = s.config.language == Language::En;
            s.config.display.tables_pure_black_bg = !s.config.display.tables_pure_black_bg;
            let on = s.config.display.tables_pure_black_bg;
            s.config.display.tables_bg_mode = if on { "black" } else { "grey" }.to_string();
            s.bump_config_rev();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
            s.set_toast(
                if on {
                    if en { "Table background: Deep black" } else { "Фон таблицы: Чёрный (как Calc)" }
                } else {
                    if en { "Table background: Standard" } else { "Фон таблицы: Стандартный" }
                },
                None,
            );
        }
        crate::table_presenter::refresh_tables_fast(&st, &w);
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_toggle_text_overflow(move || {
        if let Ok(mut s) = st.lock() {
            s.config.display.tables_text_overflow = !s.config.display.tables_text_overflow;
            s.bump_config_rev();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
        }
        crate::table_presenter::refresh_tables_fast(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_cycle_font_family(move || {
        if let Ok(mut s) = st.lock() {
            let en = s.config.language == Language::En;
            let next = cycle_tables_font_family(&s.config.display.tables_font_family);
            s.config.display.tables_font_family = next.to_string();
            s.bump_config_rev();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
            let lbl = font_preset_label(next, en);
            s.set_toast(
                if en { format!("Table font: {lbl}") } else { format!("Шрифт таблицы: {lbl}") },
                None,
            );
        }
        crate::table_presenter::refresh_tables_fast(&st, &w);
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_set_font_family(move |family| {
        if let Ok(mut s) = st.lock() {
            let en = s.config.language == Language::En;
            let fam = normalize_font_family_key(family.as_str());
            s.config.display.tables_font_family = fam.clone();
            s.bump_config_rev();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
            let lbl = font_preset_label(&fam, en);
            s.set_toast(
                if en { format!("Table font: {lbl}") } else { format!("Шрифт таблицы: {lbl}") },
                None,
            );
        }
        crate::table_presenter::refresh_tables_fast(&st, &w);
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_set_bg_mode(move |mode| {
        if let Ok(mut s) = st.lock() {
            let en = s.config.language == Language::En;
            let m = normalize_bg_mode(mode.as_str());
            s.config.display.tables_bg_mode = m.to_string();
            s.config.display.tables_pure_black_bg = m == "black";
            s.bump_config_rev();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
            let lbl = bg_mode_label(m, en);
            s.set_toast(
                if en { format!("Table background: {lbl}") } else { format!("Фон таблицы: {lbl}") },
                None,
            );
        }
        crate::table_presenter::refresh_tables_fast(&st, &w);
        refresh(&st, &w);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_set_font_size(move |sz| {
        apply_table_font_size(&st, &w, (sz as i32).clamp(6, 48) as u8);
    });

    let (st, w) = (state.clone(), weak.clone());
    ts.on_set_font_size_text(move |raw| {
        if let Some(pt) = parse_font_size_input(raw.as_str()) {
            apply_table_font_size(&st, &w, pt.round().clamp(6.0, 48.0) as u8);
        }
    });
}

fn apply_table_font_size(state: &Arc<Mutex<AppState>>, weak: &Weak<MainWindow>, target_sz: u8) {
    if let Ok(mut s) = state.lock() {
        s.config.display.tables_font_size = target_sz;
        let coords = s.tables.selected_cells_vec();
        if !coords.is_empty() {
            mutate_active_sheet(&mut s, true, |sh| {
                for (r, c) in coords {
                    let mut cell = sh.get_cell(r, c).cloned().unwrap_or_default();
                    cell.style.font_size = target_sz;
                    sh.set_cell(r, c, cell);
                }
            });
        }
        s.bump_config_rev();
        let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
    }
    crate::table_presenter::refresh_tables_fast(state, weak);
    refresh(state, weak);
}
