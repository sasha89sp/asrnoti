use std::collections::HashMap;
use std::sync::Arc;
use voicenote_core::{
    compute_selection_stats, format_cell_ref, format_grouped_number, EvaluatedCell,
    ExcelImportEngine, SelectionStats, Sheet, SheetMergeRange, TableFormulaEngine,
};
use voicenote_infra::{evaluate_sheet_with_engine_status, NoteStore};

#[derive(Debug, Clone)]
pub struct CachedSheetMeta {
    pub id: String,
    pub workbook_id: String,
    pub name: String,
    pub is_trashed: bool,
    pub cell_count: i32,
}

/// Per-sheet cached formula evaluation map, active Sheet Arc, lightweight sheet metadata,
/// active engine telemetry, live resize preview sheet, and O(1) hit-test viewport geometry
/// so pointer moves/clicks/scrolls never re-read SQLite or clone 20 sheets / 68k cells.
#[derive(Debug, Default)]
pub struct TableRuntimeCache {
    pub summary_rev: Option<u64>,
    pub sheet_summaries: Vec<CachedSheetMeta>,
    pub cached_sheet_key: Option<(String, u64)>,
    pub cached_sheet: Option<Arc<Sheet>>,
    pub eval_key: Option<(String, String, u8, u64, u64)>,
    pub eval_map: Arc<HashMap<(u32, u16), EvaluatedCell>>,
    pub last_eval_ms: u64,
    pub requested_engine: TableFormulaEngine,
    pub actual_engine: TableFormulaEngine,
    pub fell_back_to_builtin: bool,
    pub eval_note: String,
    pub drag_preview_sheet: Option<Sheet>,
    pub viewport_sheet_id: String,
    pub viewport_zoom_pct: u16,
    pub viewport_col_bounds: Vec<(u16, f32, f32)>,
    pub viewport_row_bounds: Vec<(u32, f32, f32, bool)>,
    pub viewport_merges: Vec<SheetMergeRange>,
}

fn engine_tag(engine: TableFormulaEngine) -> u8 {
    match engine {
        TableFormulaEngine::BuiltIn => 0,
        TableFormulaEngine::IronCalc => 1,
    }
}

impl TableRuntimeCache {
    pub fn get_sheet_summaries(&mut self, store: &dyn NoteStore) -> Vec<CachedSheetMeta> {
        let (_, _, store_rev) = store.cache_stats();
        if store_rev != 0 && self.summary_rev == Some(store_rev) {
            return self.sheet_summaries.clone();
        }
        let all = store.list_sheets(None);
        let metas: Vec<CachedSheetMeta> = all
            .iter()
            .map(|s| CachedSheetMeta {
                id: s.id.clone(),
                workbook_id: s.workbook_id.clone(),
                name: s.name.clone(),
                is_trashed: s.deleted_at.is_some(),
                cell_count: s.populated_cell_count() as i32,
            })
            .collect();
        self.summary_rev = if store_rev != 0 { Some(store_rev) } else { None };
        self.sheet_summaries = metas.clone();
        metas
    }

    pub fn get_active_sheet(&mut self, store: &dyn NoteStore, sheet_id: &str) -> Option<Arc<Sheet>> {
        if sheet_id.is_empty() {
            return None;
        }
        let (_, _, store_rev) = store.cache_stats();
        let key = (sheet_id.to_string(), store_rev);
        if store_rev != 0 && self.cached_sheet_key.as_ref() == Some(&key) {
            if let Some(sh) = &self.cached_sheet {
                return Some(Arc::clone(sh));
            }
        }
        let sh = Arc::new(store.get_sheet(sheet_id)?);
        self.cached_sheet_key = if store_rev != 0 { Some(key) } else { None };
        self.cached_sheet = Some(Arc::clone(&sh));
        Some(sh)
    }

    pub fn get_or_eval(
        &mut self,
        store: &dyn NoteStore,
        wb_id: &str,
        sheet: &Sheet,
        engine: TableFormulaEngine,
    ) -> Arc<HashMap<(u32, u16), EvaluatedCell>> {
        let (_, _, store_rev) = store.cache_stats();
        let key = (
            wb_id.to_string(),
            sheet.id.clone(),
            engine_tag(engine),
            sheet.rev,
            store_rev,
        );
        if store_rev != 0 && self.eval_key.as_ref() == Some(&key) {
            return Arc::clone(&self.eval_map);
        }
        let wb_sheets = store.list_sheets(Some(wb_id));
        let outcome = evaluate_sheet_with_engine_status(&wb_sheets, &sheet.id, engine);
        self.eval_key = if store_rev != 0 { Some(key) } else { None };
        self.eval_map = Arc::new(outcome.cells);
        self.last_eval_ms = outcome.elapsed_ms;
        self.requested_engine = outcome.requested_engine;
        self.actual_engine = outcome.actual_engine;
        self.fell_back_to_builtin = outcome.fell_back_to_builtin;
        self.eval_note = outcome.note;
        Arc::clone(&self.eval_map)
    }

    pub fn invalidate_eval(&mut self) {
        self.eval_key = None;
        self.cached_sheet_key = None;
        self.summary_rev = None;
    }

    pub fn record_viewport(
        &mut self,
        sheet_id: &str,
        zoom_pct: u16,
        col_bounds: Vec<(u16, f32, f32)>,
        row_bounds: Vec<(u32, f32, f32, bool)>,
        merges: Vec<SheetMergeRange>,
    ) {
        self.viewport_sheet_id = sheet_id.to_string();
        self.viewport_zoom_pct = zoom_pct;
        self.viewport_col_bounds = col_bounds;
        self.viewport_row_bounds = row_bounds;
        self.viewport_merges = merges;
    }

    pub fn hit_col_edge(&self, sheet_id: &str, x_px: f32) -> Option<i32> {
        if self.viewport_sheet_id != sheet_id || self.viewport_col_bounds.is_empty() {
            return None;
        }
        for &(c, _, right_px) in &self.viewport_col_bounds {
            if (x_px - right_px).abs() <= 6.0 {
                return Some(i32::from(c));
            }
        }
        Some(-1)
    }

    pub fn hit_col_body(&self, sheet_id: &str, x_px: f32) -> Option<Option<u16>> {
        if self.viewport_sheet_id != sheet_id || self.viewport_col_bounds.is_empty() {
            return None;
        }
        for &(c, _, right_px) in &self.viewport_col_bounds {
            if x_px < right_px {
                return Some(Some(c));
            }
        }
        Some(None)
    }

    pub fn hit_row_edge(&self, sheet_id: &str, y_px: f32) -> Option<i32> {
        if self.viewport_sheet_id != sheet_id || self.viewport_row_bounds.is_empty() {
            return None;
        }
        for &(r, _, bottom_px, _) in &self.viewport_row_bounds {
            if (y_px - bottom_px).abs() <= 5.0 {
                return Some(r as i32);
            }
        }
        Some(-1)
    }

    pub fn hit_row_body(&self, sheet_id: &str, y_px: f32) -> Option<Option<(u32, bool)>> {
        if self.viewport_sheet_id != sheet_id || self.viewport_row_bounds.is_empty() {
            return None;
        }
        for &(r, _, bottom_px, has_att) in &self.viewport_row_bounds {
            if y_px < bottom_px {
                return Some(Some((r, has_att)));
            }
        }
        Some(None)
    }

    pub fn hit_grid(
        &self,
        sheet_id: &str,
        active_row: u32,
        active_col: u16,
        x_px: f32,
        y_px: f32,
    ) -> Option<(u32, u16, bool)> {
        if self.viewport_sheet_id != sheet_id
            || self.viewport_col_bounds.is_empty()
            || self.viewport_row_bounds.is_empty()
        {
            return None;
        }
        let (mut hit_col, mut col_right) = (
            self.viewport_col_bounds.last()?.0,
            self.viewport_col_bounds.last()?.2,
        );
        if x_px < 0.0 {
            hit_col = self.viewport_col_bounds[0].0;
            col_right = self.viewport_col_bounds[0].2;
        } else {
            for &(c, _, right) in &self.viewport_col_bounds {
                if x_px < right {
                    hit_col = c;
                    col_right = right;
                    break;
                }
            }
        }

        let (mut hit_row, mut row_bottom) = (
            self.viewport_row_bounds.last()?.0,
            self.viewport_row_bounds.last()?.2,
        );
        if y_px < 0.0 {
            hit_row = self.viewport_row_bounds[0].0;
            row_bottom = self.viewport_row_bounds[0].2;
        } else {
            for &(r, _, bottom, _) in &self.viewport_row_bounds {
                if y_px < bottom {
                    hit_row = r;
                    row_bottom = bottom;
                    break;
                }
            }
        }

        if let Some(m) = self.viewport_merges.iter().find(|m| m.contains(hit_row, hit_col)) {
            (hit_row, hit_col) = (m.r1, m.c1);
        }
        let hit_handle = hit_row == active_row
            && hit_col == active_col
            && (col_right - x_px) <= 10.0
            && (row_bottom - y_px) <= 10.0;
        Some((hit_row, hit_col, hit_handle))
    }

    pub fn format_engine_badge(
        &self,
        import_engine: ExcelImportEngine,
        import_status: &str,
    ) -> (String, String, bool) {
        let f_lbl = match self.actual_engine {
            TableFormulaEngine::BuiltIn => {
                if self.fell_back_to_builtin { "Встроенный (резерв)" } else { "Встроенный" }
            }
            TableFormulaEngine::IronCalc => "IronCalc",
        };
        let imp_lbl = match import_engine {
            ExcelImportEngine::FastCalamine => "calamine",
            ExcelImportEngine::StyledUmya => "umya",
        };
        let short = format!("{f_lbl} ({} мс) · {imp_lbl}", self.last_eval_ms);
        let tt = if import_status.trim().is_empty() {
            format!("Формулы: {f_lbl} ({} мс) {} | Импорт Excel: {imp_lbl}", self.last_eval_ms, self.eval_note)
        } else {
            format!("Формулы: {f_lbl} ({} мс) | {import_status}", self.last_eval_ms)
        };
        (short, tt, self.fell_back_to_builtin)
    }
}

pub fn format_selection_stats_text(
    sheet: &Sheet,
    eval_map: &HashMap<(u32, u16), EvaluatedCell>,
    active_row: u32,
    active_col: u16,
    bounds: (u32, u16, u32, u16),
    extra_coords: Option<Vec<(u32, u16)>>,
) -> String {
    let stats = match extra_coords {
        None => compute_selection_stats(sheet, eval_map, bounds.0, bounds.1, bounds.2, bounds.3),
        Some(coords) => {
            let mut st = SelectionStats {
                cell_count: coords.len(),
                ..SelectionStats::default()
            };
            for (r, c) in coords {
                if sheet.get_cell(r, c).map(|x| !x.raw.trim().is_empty()).unwrap_or(false) {
                    st.non_empty_count += 1;
                }
                if let Some(n) = eval_map.get(&(r, c)).and_then(|e| e.numeric) {
                    st.numeric_count += 1;
                    st.sum += n;
                }
            }
            if st.numeric_count > 0 {
                st.avg = st.sum / st.numeric_count as f64;
            }
            st
        }
    };
    if stats.numeric_count > 0 {
        format!(
            "{} · Ячеек: {} · Чисел: {} · Сумма: {} · Среднее: {}",
            format_cell_ref(active_row, active_col),
            stats.cell_count,
            stats.numeric_count,
            format_grouped_number(stats.sum, 2),
            format_grouped_number(stats.avg, 2),
        )
    } else {
        format!(
            "{} · Выделено: {} · Заполнено: {} · Лист: {}×{}",
            format_cell_ref(active_row, active_col),
            stats.cell_count,
            stats.non_empty_count,
            sheet.row_count,
            sheet.col_count,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voicenote_core::{generate_joplin_id, TableCell, Workbook};
    use voicenote_infra::SqliteNoteStore;

    #[test]
    fn eval_cache_hits_and_geometry_lookup_work() {
        let mut store = SqliteNoteStore::open_in_memory().unwrap();
        let now = "2026-01-01T00:00:00Z";
        let wb_id = generate_joplin_id();
        let sid = generate_joplin_id();
        store
            .upsert_workbook(Workbook {
                id: wb_id.clone(),
                title: "Perf".into(),
                created_at: now.into(),
                updated_at: now.into(),
                deleted_at: None,
                active_sheet_id: Some(sid.clone()),
                rev: 1,
            })
            .unwrap();
        let mut sh = Sheet::new(sid.clone(), &wb_id, "S1", 0, now);
        sh.set_cell(0, 0, TableCell::with_raw("10"));
        sh.set_cell(1, 0, TableCell::with_raw("20"));
        sh.set_cell(2, 0, TableCell::with_raw("=СУММ(A1:A2)"));
        store.upsert_sheet(sh.clone(), "Perf", false).unwrap();

        let mut cache = TableRuntimeCache::default();
        let m1 = cache.get_or_eval(&store, &wb_id, &sh, TableFormulaEngine::BuiltIn);
        let m2 = cache.get_or_eval(&store, &wb_id, &sh, TableFormulaEngine::BuiltIn);
        assert!(Arc::ptr_eq(&m1, &m2));
        assert_eq!(m1.get(&(2, 0)).and_then(|c| c.numeric), Some(30.0));

        cache.record_viewport(
            &sid,
            100,
            vec![(0, 0.0, 100.0), (1, 100.0, 220.0)],
            vec![(0, 0.0, 28.0, false), (1, 28.0, 56.0, true)],
            Vec::new(),
        );
        assert_eq!(cache.hit_col_edge(&sid, 101.0), Some(0));
        assert_eq!(cache.hit_row_body(&sid, 40.0), Some(Some((1, true))));
        assert_eq!(cache.hit_grid(&sid, 0, 0, 150.0, 40.0), Some((1, 1, false)));
    }
}
