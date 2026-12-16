use std::collections::HashMap;
use voicenote_core::{Note, Notebook, Sheet, TableCell, Workbook};

#[derive(Default)]
pub struct StoreCache {
    pub notebooks: Option<Vec<Notebook>>,
    pub notes: Option<Vec<Note>>,
    pub workbooks: Option<Vec<Workbook>>,
    pub sheets: Option<Vec<Sheet>>,
    pub sheet_fts_meta: HashMap<String, (String, String, bool)>,
    pub rev: u64,
}

#[derive(Debug, Clone)]
pub enum SheetFtsPlan {
    NoOp,
    Incremental(Vec<(u32, u16, Option<TableCell>)>),
    FullRebuild,
}

impl StoreCache {
    pub fn bump_rev(&mut self) {
        self.rev = self.rev.wrapping_add(1);
    }

    pub fn invalidate_all(&mut self) {
        self.notebooks = None;
        self.notes = None;
        self.workbooks = None;
        self.sheets = None;
        self.sheet_fts_meta.clear();
        self.bump_rev();
    }

    pub fn get_note(&self, note_id: &str) -> Option<Note> {
        self.notes.as_ref()?.iter().find(|n| n.id == note_id).cloned()
    }

    pub fn get_sheet(&self, sheet_id: &str) -> Option<Sheet> {
        self.sheets.as_ref()?.iter().find(|s| s.id == sheet_id).cloned()
    }

    pub fn upsert_note_cached(&mut self, note: Note) {
        if let Some(notes) = &mut self.notes {
            if let Some(pos) = notes.iter().position(|n| n.id == note.id) {
                notes[pos] = note;
            } else {
                notes.push(note);
            }
            notes.sort_by(|a, b| b.user_updated_time.cmp(&a.user_updated_time));
        }
        self.bump_rev();
    }

    pub fn remove_note_cached(&mut self, note_id: &str) {
        if let Some(notes) = &mut self.notes {
            notes.retain(|n| n.id != note_id);
        }
        self.bump_rev();
    }

    pub fn plan_sheet_fts(
        &self,
        next: &Sheet,
        wb_title: &str,
        is_trashed: bool,
    ) -> SheetFtsPlan {
        let Some(prev_sheets) = &self.sheets else {
            return SheetFtsPlan::FullRebuild;
        };
        let Some(prev) = prev_sheets.iter().find(|s| s.id == next.id) else {
            return SheetFtsPlan::FullRebuild;
        };
        let Some((prev_wb_id, prev_wb_title, prev_trashed)) = self.sheet_fts_meta.get(&next.id)
        else {
            return SheetFtsPlan::FullRebuild;
        };
        if prev_wb_id != &next.workbook_id
            || prev_wb_title != wb_title
            || *prev_trashed != is_trashed
            || prev.name != next.name
        {
            return SheetFtsPlan::FullRebuild;
        }
        diff_sheet_fts_cells(prev, next)
    }

    pub fn upsert_sheet_cached(&mut self, sheet: Sheet, wb_title: &str, is_trashed: bool) {
        self.sheet_fts_meta.insert(
            sheet.id.clone(),
            (sheet.workbook_id.clone(), wb_title.to_string(), is_trashed),
        );
        if let Some(sheets) = &mut self.sheets {
            if let Some(pos) = sheets.iter().position(|s| s.id == sheet.id) {
                sheets[pos] = sheet;
            } else {
                sheets.push(sheet);
            }
            sheets.sort_by(|a, b| {
                a.workbook_id
                    .cmp(&b.workbook_id)
                    .then_with(|| a.position.cmp(&b.position))
                    .then_with(|| a.created_at.cmp(&b.created_at))
            });
        }
        self.bump_rev();
    }

    pub fn remove_sheet_cached(&mut self, sheet_id: &str) {
        self.sheet_fts_meta.remove(sheet_id);
        if let Some(sheets) = &mut self.sheets {
            sheets.retain(|s| s.id != sheet_id);
        }
        self.bump_rev();
    }

    pub fn remove_workbook_cached(&mut self, workbook_id: &str) {
        if let Some(wbs) = &mut self.workbooks {
            wbs.retain(|w| w.id != workbook_id);
        }
        if let Some(sheets) = &mut self.sheets {
            for s in sheets.iter().filter(|s| s.workbook_id == workbook_id) {
                self.sheet_fts_meta.remove(&s.id);
            }
            sheets.retain(|s| s.workbook_id != workbook_id);
        }
        self.bump_rev();
    }

    pub fn stats(&self) -> (usize, usize, u64) {
        (
            self.notes.as_ref().map_or(0, Vec::len),
            self.sheets.as_ref().map_or(0, Vec::len),
            self.rev,
        )
    }
}

fn cell_fts_text(c: &TableCell) -> (&str, Option<&str>) {
    (c.raw.trim(), c.cached_value.as_deref())
}

fn cell_has_fts_text(c: &TableCell) -> bool {
    !c.raw.trim().is_empty() || c.cached_value.as_deref().is_some_and(|v| !v.is_empty())
}

fn diff_sheet_fts_cells(prev: &Sheet, next: &Sheet) -> SheetFtsPlan {
    const MAX_INCREMENTAL_CELLS: usize = 64;
    let mut diffs = Vec::new();
    for (&r, next_cols) in &next.cells {
        match prev.cells.get(&r) {
            None => {
                for (&c, cell) in next_cols {
                    if cell_has_fts_text(cell) {
                        diffs.push((r, c, Some(cell.clone())));
                        if diffs.len() > MAX_INCREMENTAL_CELLS {
                            return SheetFtsPlan::FullRebuild;
                        }
                    }
                }
            }
            Some(prev_cols) => {
                for (&c, cell) in next_cols {
                    let changed = match prev_cols.get(&c) {
                        None => cell_has_fts_text(cell),
                        Some(old) => cell_fts_text(old) != cell_fts_text(cell),
                    };
                    if changed {
                        diffs.push((r, c, Some(cell.clone())));
                        if diffs.len() > MAX_INCREMENTAL_CELLS {
                            return SheetFtsPlan::FullRebuild;
                        }
                    }
                }
                for (&c, old) in prev_cols {
                    if !next_cols.contains_key(&c) && cell_has_fts_text(old) {
                        diffs.push((r, c, None));
                        if diffs.len() > MAX_INCREMENTAL_CELLS {
                            return SheetFtsPlan::FullRebuild;
                        }
                    }
                }
            }
        }
    }
    for (&r, prev_cols) in &prev.cells {
        if !next.cells.contains_key(&r) {
            for (&c, old) in prev_cols {
                if cell_has_fts_text(old) {
                    diffs.push((r, c, None));
                    if diffs.len() > MAX_INCREMENTAL_CELLS {
                        return SheetFtsPlan::FullRebuild;
                    }
                }
            }
        }
    }
    if diffs.is_empty() {
        SheetFtsPlan::NoOp
    } else {
        SheetFtsPlan::Incremental(diffs)
    }
}

#[cfg(test)]
mod tests {
    use crate::sqlite_store::SqliteNoteStore;
    use crate::storage::NoteStore;
    use std::time::Instant;
    use voicenote_core::{generate_joplin_id, GlobalSearchScope, Sheet, TableCell, Workbook};

    #[test]
    fn incremental_fts_and_68k_cells_cache_perf() {
        let mut store = SqliteNoteStore::open_in_memory().unwrap();
        let now = "2026-01-01T00:00:00Z";
        let wb_id = generate_joplin_id();
        let wb = Workbook {
            id: wb_id.clone(),
            title: "Large 20-Sheet Book".into(),
            created_at: now.into(),
            updated_at: now.into(),
            deleted_at: None,
            active_sheet_id: None,
            rev: 1,
        };
        store.upsert_workbook(wb).unwrap();

        let t_import = Instant::now();
        let mut first_sheet_id = String::new();
        for s_idx in 0..20usize {
            let sid = generate_joplin_id();
            if s_idx == 0 {
                first_sheet_id = sid.clone();
            }
            let mut sh = Sheet::new(sid, &wb_id, format!("Лист {}", s_idx + 1), s_idx as i32, now);
            for r in 0..343usize {
                let row_map = sh.cells.entry(r as u32).or_default();
                for c in 0..10usize {
                    row_map.insert(
                        c as u16,
                        TableCell::with_raw(format!("val_{}_{}_{}", s_idx, r, c)),
                    );
                }
            }
            store.upsert_sheet(sh, "Large 20-Sheet Book", false).unwrap();
        }
        let import_ms = t_import.elapsed().as_millis();
        assert!(import_ms < 15_000, "20-sheet bulk save took {import_ms}ms");

        let t_reads = Instant::now();
        for _ in 0..50 {
            let s = store.get_sheet(&first_sheet_id).unwrap();
            assert_eq!(s.cells.len(), 343);
        }
        assert!(t_reads.elapsed().as_millis() < 2000);

        let mut edited = store.get_sheet(&first_sheet_id).unwrap();
        edited.set_cell(0, 0, TableCell::with_raw("уникальное_слово_теста"));
        let t_edit = Instant::now();
        store.upsert_sheet(edited, "Large 20-Sheet Book", false).unwrap();
        assert!(t_edit.elapsed().as_millis() < 1000);

        let hits = store
            .global_fts_search("уникальное_слово_теста", GlobalSearchScope::Tables)
            .unwrap();
        assert!(!hits.is_empty());

        let mut layout_only = store.get_sheet(&first_sheet_id).unwrap();
        layout_only.col_widths.insert(0, 220);
        store.upsert_sheet(layout_only, "Large 20-Sheet Book", false).unwrap();
        let hits_after = store
            .global_fts_search("уникальное_слово_теста", GlobalSearchScope::Tables)
            .unwrap();
        assert!(!hits_after.is_empty());
    }
}
