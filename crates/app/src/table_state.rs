use crate::table_eval_cache::TableRuntimeCache;
use chrono::Utc;
use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::Mutex;
use voicenote_core::{
    clamp_table_text_scale, clamp_table_zoom, generate_joplin_id, CellNumberFormat, CellStyle,
    Sheet, SheetCursorState, SheetSnapshot, SheetUndoStack, TableCell, TableViewMemory, Workbook,
    MAX_TABLE_COLS, MAX_TABLE_ROWS,
};
use voicenote_infra::{load_json_or_default, save_json_atomic, NoteStore};

pub const VIEWPORT_VISIBLE_ROWS: usize = 36;
pub const VIEWPORT_VISIBLE_COLS: usize = 20;

pub struct TableAppState {
    pub active_workbook_id: String,
    pub active_sheet_id: String,
    pub active_row: u32,
    pub active_col: u16,
    pub range_end_row: u32,
    pub range_end_col: u16,
    pub extra_selected_cells: BTreeSet<(u32, u16)>,
    pub scroll_row: u32,
    pub scroll_col: u16,
    pub formula_draft: String,
    pub undo_stacks: HashMap<String, SheetUndoStack>,
    pub format_painter_style: Option<CellStyle>,
    pub sort_state: Option<(u16, bool)>,
    pub col_filter_query: String,
    pub find_matches: Vec<(u32, u16)>,
    pub find_cursor: usize,
    pub find_status: String,
    pub view_memory: TableViewMemory,
    pub formula_protection: bool,
    pub pending_guard_value: Option<String>,
    pub import_busy: bool,
    pub import_progress_text: String,
    pub import_report_text: String,
    pub detached_window_open: bool,
    pub zoom_pct: u16,
    pub text_scale_pct: u16,
    pub last_import_engine_status: String,
    pub eval_cache: Mutex<TableRuntimeCache>,
    pub last_copied_tsv: Option<String>,
    pub resizing_col_start: Option<(u16, u16)>,
    pub resizing_row_start: Option<(u32, u16)>,
    pub pre_resize_sheet: Option<Sheet>,
    pub voice_target_cell: Option<(String, String, u32, u16)>,
    pub selection_mode: bool,
    pub checked_workbook_ids: BTreeSet<String>,
    pub checked_sheet_ids: BTreeSet<String>,
    pub pending_autosum_formula: Option<String>,
}

impl TableAppState {
    pub fn bootstrap(store: &mut dyn NoteStore, data_dir: &Path, is_mobile: bool) -> Self {
        let mem_path = data_dir.join("table_view_state.json");
        let view_memory: TableViewMemory = load_json_or_default(&mem_path).unwrap_or_default();
        let formula_protection = view_memory.formula_protection.unwrap_or(is_mobile);
        let zoom_pct = clamp_table_zoom(i32::from(view_memory.zoom_pct));
        let text_scale_pct = clamp_table_text_scale(i32::from(view_memory.text_scale_pct));

        let mut workbooks = store.list_workbooks();
        if workbooks.iter().all(|w| w.deleted_at.is_some()) {
            let (wb, sheet) = build_starter_workbook();
            let _ = store.upsert_workbook(wb.clone());
            let _ = store.upsert_sheet(sheet, &wb.title, false);
            workbooks.push(wb);
        }

        let active_wb_id = view_memory
            .active_workbook_id
            .clone()
            .filter(|id| workbooks.iter().any(|w| w.id == *id && w.deleted_at.is_none()))
            .or_else(|| workbooks.iter().find(|w| w.deleted_at.is_none()).map(|w| w.id.clone()))
            .unwrap_or_default();

        let mut sheets = store.list_sheets(Some(&active_wb_id));
        if sheets.iter().all(|s| s.deleted_at.is_some()) && !active_wb_id.is_empty() {
            let now = Utc::now().to_rfc3339();
            let s = Sheet::new(generate_joplin_id(), &active_wb_id, "Лист 1", 0, &now);
            let wb_title = workbooks
                .iter()
                .find(|w| w.id == active_wb_id)
                .map(|w| w.title.as_str())
                .unwrap_or("Таблица");
            let _ = store.upsert_sheet(s.clone(), wb_title, false);
            sheets.push(s);
        }

        let wb_mem = view_memory.workbooks.get(&active_wb_id);
        let active_sheet_id = wb_mem
            .and_then(|m| m.active_sheet_id.clone())
            .filter(|sid| sheets.iter().any(|s| s.id == *sid && s.deleted_at.is_none()))
            .or_else(|| sheets.iter().find(|s| s.deleted_at.is_none()).map(|s| s.id.clone()))
            .unwrap_or_default();

        let cursor = wb_mem
            .and_then(|m| m.sheet_cursors.get(&active_sheet_id))
            .cloned()
            .unwrap_or_default();

        let initial_raw = sheets
            .iter()
            .find(|s| s.id == active_sheet_id)
            .and_then(|s| s.get_cell(cursor.active_row, cursor.active_col))
            .map(|c| c.raw.clone())
            .unwrap_or_default();

        let mut undo_stacks = HashMap::new();
        if !active_sheet_id.is_empty() {
            undo_stacks.insert(active_sheet_id.clone(), store.load_sheet_undo(&active_sheet_id));
        }

        Self {
            active_workbook_id: active_wb_id,
            active_sheet_id,
            active_row: cursor.active_row,
            active_col: cursor.active_col,
            range_end_row: cursor.active_row,
            range_end_col: cursor.active_col,
            extra_selected_cells: BTreeSet::new(),
            scroll_row: cursor.scroll_row,
            scroll_col: cursor.scroll_col,
            formula_draft: initial_raw,
            undo_stacks,
            format_painter_style: None,
            sort_state: None,
            col_filter_query: String::new(),
            find_matches: Vec::new(),
            find_cursor: 0,
            find_status: String::new(),
            view_memory,
            formula_protection,
            pending_guard_value: None,
            import_busy: false,
            import_progress_text: String::new(),
            import_report_text: String::new(),
            detached_window_open: false,
            zoom_pct,
            text_scale_pct,
            last_import_engine_status: String::new(),
            eval_cache: Mutex::new(TableRuntimeCache::default()),
            last_copied_tsv: None,
            resizing_col_start: None,
            resizing_row_start: None,
            pre_resize_sheet: None,
            voice_target_cell: None,
            selection_mode: false,
            checked_workbook_ids: BTreeSet::new(),
            checked_sheet_ids: BTreeSet::new(),
            pending_autosum_formula: None,
        }
    }

    pub fn record_position(&mut self, data_dir: &Path) {
        self.view_memory.active_workbook_id = Some(self.active_workbook_id.clone());
        self.view_memory.formula_protection = Some(self.formula_protection);
        self.view_memory.zoom_pct = clamp_table_zoom(i32::from(self.zoom_pct));
        self.view_memory.text_scale_pct = clamp_table_text_scale(i32::from(self.text_scale_pct));
        let wb_pos = self
            .view_memory
            .workbooks
            .entry(self.active_workbook_id.clone())
            .or_default();
        wb_pos.active_sheet_id = Some(self.active_sheet_id.clone());
        wb_pos.sheet_cursors.insert(
            self.active_sheet_id.clone(),
            SheetCursorState {
                active_row: self.active_row,
                active_col: self.active_col,
                scroll_row: self.scroll_row,
                scroll_col: self.scroll_col,
            },
        );
        let _ = save_json_atomic(&data_dir.join("table_view_state.json"), &self.view_memory);
    }

    pub fn restore_sheet_position(&mut self, store: &dyn NoteStore, wb_id: &str, sheet_id: &str) {
        self.active_workbook_id = wb_id.to_string();
        self.active_sheet_id = sheet_id.to_string();
        if let Ok(mut c) = self.eval_cache.lock() {
            c.drag_preview_sheet = None;
            c.invalidate_eval();
        }
        let cursor = self
            .view_memory
            .workbooks
            .get(wb_id)
            .and_then(|m| m.sheet_cursors.get(sheet_id))
            .cloned()
            .unwrap_or_default();
        self.active_row = cursor.active_row;
        self.active_col = cursor.active_col;
        self.range_end_row = cursor.active_row;
        self.range_end_col = cursor.active_col;
        self.extra_selected_cells.clear();
        self.scroll_row = cursor.scroll_row;
        self.scroll_col = cursor.scroll_col;
        crate::history_sync::ensure_sheet_undo_loaded_raw(self, store, sheet_id);
        self.sync_formula_draft(store);
    }

    pub fn sync_formula_draft(&mut self, store: &dyn NoteStore) {
        self.formula_draft = store
            .get_sheet(&self.active_sheet_id)
            .and_then(|s| s.get_cell(self.active_row, self.active_col).cloned())
            .map(|c| c.raw)
            .unwrap_or_default();
    }

    pub fn ensure_cursor_visible(&mut self) {
        self.active_row = self.active_row.min(MAX_TABLE_ROWS - 1);
        self.active_col = self.active_col.min(MAX_TABLE_COLS - 1);
        if self.active_row > 0 && self.active_row < self.scroll_row {
            self.scroll_row = self.active_row;
        } else if self.active_row >= self.scroll_row + VIEWPORT_VISIBLE_ROWS as u32 {
            self.scroll_row = self.active_row.saturating_sub(VIEWPORT_VISIBLE_ROWS as u32 - 2);
        }
        if self.active_col < self.scroll_col {
            self.scroll_col = self.active_col;
        } else if self.active_col >= self.scroll_col + VIEWPORT_VISIBLE_COLS as u16 {
            self.scroll_col = self.active_col.saturating_sub(VIEWPORT_VISIBLE_COLS as u16 - 2);
        }
    }

    pub fn push_recent_color(&mut self, hex: &str, data_dir: &Path) {
        let clean = hex.trim().to_uppercase();
        if !clean.starts_with('#') || clean.len() != 7 {
            return;
        }
        self.view_memory.recent_colors.retain(|c| c != &clean);
        self.view_memory.recent_colors.insert(0, clean);
        self.view_memory.recent_colors.truncate(6);
        self.record_position(data_dir);
    }

    pub fn push_undo_snapshot(&mut self, sheet: &Sheet) {
        self.undo_stacks
            .entry(sheet.id.clone())
            .or_default()
            .push(SheetSnapshot::from_sheet(sheet));
    }

    pub fn selection_bounds(&self) -> (u32, u16, u32, u16) {
        (
            self.active_row.min(self.range_end_row),
            self.active_col.min(self.range_end_col),
            self.active_row.max(self.range_end_row),
            self.active_col.max(self.range_end_col),
        )
    }

    pub fn is_cell_selected(&self, row: u32, col: u16) -> bool {
        let (r1, c1, r2, c2) = self.selection_bounds();
        (row >= r1 && row <= r2 && col >= c1 && col <= c2)
            || self.extra_selected_cells.contains(&(row, col))
    }

    pub fn selected_cells_vec(&self) -> Vec<(u32, u16)> {
        let (r1, c1, r2, c2) = self.selection_bounds();
        let mut all = self.extra_selected_cells.clone();
        for r in r1..=r2 {
            for c in c1..=c2 {
                all.insert((r, c));
            }
        }
        all.into_iter().collect()
    }

    pub fn checked_tables_count(&self) -> usize {
        self.checked_workbook_ids.len() + self.checked_sheet_ids.len()
    }

    pub fn clear_selection_checks(&mut self) {
        self.checked_workbook_ids.clear();
        self.checked_sheet_ids.clear();
        self.selection_mode = false;
    }
}

pub fn build_starter_workbook() -> (Workbook, Sheet) {
    let now = Utc::now().to_rfc3339();
    let wb_id = generate_joplin_id();
    let sheet_id = generate_joplin_id();
    let mut sheet = Sheet::new(sheet_id.clone(), &wb_id, "Расходы", 0, &now);
    sheet.col_widths.insert(0, 100);
    sheet.col_widths.insert(1, 160);
    sheet.col_widths.insert(2, 130);
    sheet.col_widths.insert(3, 120);
    sheet.col_widths.insert(4, 70);

    let headers = ["Дата", "Описание", "Категория", "Сумма", "Опл."];
    for (c, h) in headers.iter().enumerate() {
        let mut cell = TableCell::with_raw(*h);
        cell.style.bold = true;
        sheet.set_cell(0, c as u16, cell);
    }

    let rows = [
        ("01.04.2026", "Продукты (супермаркет)", "Еда", "2450,50", "true"),
        ("02.04.2026", "Такси до офиса", "Транспорт", "680", "true"),
        ("03.04.2026", "Кофе и обед", "Еда", "920", "false"),
    ];
    for (idx, (d, desc, cat, amt, paid)) in rows.iter().enumerate() {
        let r = (idx + 1) as u32;
        let mut c0 = TableCell::with_raw(*d);
        c0.style.format = CellNumberFormat::DateRu;
        sheet.set_cell(r, 0, c0);
        sheet.set_cell(r, 1, TableCell::with_raw(*desc));
        sheet.set_cell(r, 2, TableCell::with_raw(*cat));
        let mut c3 = TableCell::with_raw(*amt);
        c3.style.format = CellNumberFormat::CurrencyRub;
        sheet.set_cell(r, 3, c3);
        let mut c4 = TableCell::with_raw(*paid);
        c4.style.format = CellNumberFormat::Checkbox;
        sheet.set_cell(r, 4, c4);
    }

    let mut lbl = TableCell::with_raw("Итого:");
    lbl.style.bold = true;
    sheet.set_cell(5, 2, lbl);
    let mut sum_cell = TableCell::with_raw("=СУММ(D2:D4)");
    sum_cell.style.bold = true;
    sum_cell.style.format = CellNumberFormat::CurrencyRub;
    sum_cell.style.border = voicenote_core::CellBorderStyle::BottomTotal;
    sheet.set_cell(5, 3, sum_cell);

    let mut food_lbl = TableCell::with_raw("Еда:");
    food_lbl.style.bold = true;
    sheet.set_cell(6, 2, food_lbl);
    let mut food_sum = TableCell::with_raw("=СУММЕСЛИ(C2:C4;\"Еда\";D2:D4)");
    food_sum.style.format = CellNumberFormat::CurrencyRub;
    sheet.set_cell(6, 3, food_sum);

    let wb = Workbook {
        id: wb_id,
        title: "Бюджет".into(),
        created_at: now.clone(),
        updated_at: now,
        deleted_at: None,
        active_sheet_id: Some(sheet_id),
        rev: 1,
    };
    (wb, sheet)
}
