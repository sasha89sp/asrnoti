use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::table_formula_lexer::{offset_formula_for_fill, shift_formula_refs};
use crate::table_models::{Sheet, SheetMergeRange, TableCell, MAX_TABLE_COLS, MAX_TABLE_ROWS};
use crate::table_ops::parse_localized_number;
use crate::table_types_extra::{EvaluatedCell, SelectionStats};

pub fn insert_rows_bulk(sheet: &mut Sheet, at_row: u32, count: u32) {
    if count == 0 || at_row >= MAX_TABLE_ROWS { return; }
    let delta = count as i32;
    let mut new_cells: BTreeMap<u32, BTreeMap<u16, TableCell>> = BTreeMap::new();
    for (r, cols) in std::mem::take(&mut sheet.cells) {
        let nr = if r >= at_row { r.saturating_add(count) } else { r };
        if nr >= MAX_TABLE_ROWS { continue; }
        let mut next_cols = BTreeMap::new();
        for (c, mut cell) in cols {
            if cell.raw.starts_with('=') {
                cell.raw = shift_formula_refs(&cell.raw, Some((at_row, delta)), None);
            }
            next_cols.insert(c, cell);
        }
        new_cells.insert(nr, next_cols);
    }
    sheet.cells = new_cells;
    sheet.row_count = sheet.row_count.saturating_add(count).min(MAX_TABLE_ROWS);
    sheet.hidden_rows = sheet.hidden_rows.iter()
        .map(|&r| if r >= at_row { r.saturating_add(count) } else { r })
        .filter(|&r| r < MAX_TABLE_ROWS)
        .collect();
    sheet.row_attachments = std::mem::take(&mut sheet.row_attachments).into_iter()
        .map(|(r, v)| (if r >= at_row { r.saturating_add(count) } else { r }, v))
        .filter(|(r, _)| *r < MAX_TABLE_ROWS)
        .collect();
    for m in &mut sheet.merges {
        if m.r1 >= at_row { m.r1 = m.r1.saturating_add(count); }
        if m.r2 >= at_row { m.r2 = m.r2.saturating_add(count); }
    }
}

pub fn delete_row(sheet: &mut Sheet, at_row: u32) {
    let mut new_cells: BTreeMap<u32, BTreeMap<u16, TableCell>> = BTreeMap::new();
    for (r, cols) in std::mem::take(&mut sheet.cells) {
        if r == at_row { continue; }
        let nr = if r > at_row { r - 1 } else { r };
        let mut next_cols = BTreeMap::new();
        for (c, mut cell) in cols {
            if cell.raw.starts_with('=') {
                cell.raw = shift_formula_refs(&cell.raw, Some((at_row, -1)), None);
            }
            next_cols.insert(c, cell);
        }
        new_cells.insert(nr, next_cols);
    }
    sheet.cells = new_cells;
    sheet.hidden_rows = sheet.hidden_rows.iter().filter(|&&r| r != at_row)
        .map(|&r| if r > at_row { r - 1 } else { r }).collect();
    sheet.row_attachments = std::mem::take(&mut sheet.row_attachments).into_iter()
        .filter(|(r, _)| *r != at_row)
        .map(|(r, v)| (if r > at_row { r - 1 } else { r }, v)).collect();
    sheet.merges.retain_mut(|m| {
        if m.r1 == at_row && m.r2 == at_row { return false; }
        if m.r1 > at_row { m.r1 -= 1; }
        if m.r2 >= at_row { m.r2 = m.r2.saturating_sub(1); }
        m.r1 <= m.r2
    });
}

pub fn insert_col(sheet: &mut Sheet, at_col: u16) {
    if at_col >= MAX_TABLE_COLS { return; }
    let mut new_cells = BTreeMap::new();
    for (r, cols) in std::mem::take(&mut sheet.cells) {
        let mut next_cols = BTreeMap::new();
        for (c, mut cell) in cols {
            let nc = if c >= at_col { c + 1 } else { c };
            if nc >= MAX_TABLE_COLS { continue; }
            if cell.raw.starts_with('=') {
                cell.raw = shift_formula_refs(&cell.raw, None, Some((at_col, 1)));
            }
            next_cols.insert(nc, cell);
        }
        new_cells.insert(r, next_cols);
    }
    sheet.cells = new_cells;
    sheet.col_count = (sheet.col_count + 1).min(MAX_TABLE_COLS);
    sheet.col_widths = std::mem::take(&mut sheet.col_widths).into_iter()
        .map(|(c, w)| (if c >= at_col { c + 1 } else { c }, w))
        .filter(|(c, _)| *c < MAX_TABLE_COLS).collect();
    sheet.hidden_cols = sheet.hidden_cols.iter()
        .map(|&c| if c >= at_col { c + 1 } else { c })
        .filter(|&c| c < MAX_TABLE_COLS).collect();
    for m in &mut sheet.merges {
        if m.c1 >= at_col { m.c1 = (m.c1 + 1).min(MAX_TABLE_COLS - 1); }
        if m.c2 >= at_col { m.c2 = (m.c2 + 1).min(MAX_TABLE_COLS - 1); }
    }
}

pub fn delete_col(sheet: &mut Sheet, at_col: u16) {
    let mut new_cells = BTreeMap::new();
    for (r, cols) in std::mem::take(&mut sheet.cells) {
        let mut next_cols = BTreeMap::new();
        for (c, mut cell) in cols {
            if c == at_col { continue; }
            let nc = if c > at_col { c - 1 } else { c };
            if cell.raw.starts_with('=') {
                cell.raw = shift_formula_refs(&cell.raw, None, Some((at_col, -1)));
            }
            next_cols.insert(nc, cell);
        }
        if !next_cols.is_empty() { new_cells.insert(r, next_cols); }
    }
    sheet.cells = new_cells;
    sheet.col_count = sheet.col_count.saturating_sub(1).max(1);
    sheet.col_widths = std::mem::take(&mut sheet.col_widths).into_iter()
        .filter(|(c, _)| *c != at_col)
        .map(|(c, w)| (if c > at_col { c - 1 } else { c }, w)).collect();
    sheet.hidden_cols = sheet.hidden_cols.iter().filter(|&&c| c != at_col)
        .map(|&c| if c > at_col { c - 1 } else { c }).collect();
    sheet.merges.retain_mut(|m| {
        if m.c1 == at_col && m.c2 == at_col { return false; }
        if m.c1 > at_col { m.c1 -= 1; }
        if m.c2 >= at_col { m.c2 = m.c2.saturating_sub(1); }
        m.c1 <= m.c2
    });
}

pub fn fill_range_from_anchor(sheet: &mut Sheet, anchor_r: u32, anchor_c: u16, end_r: u32, end_c: u16) {
    let Some(src) = sheet.get_cell(anchor_r, anchor_c).cloned() else { return; };
    let (r1, r2) = (anchor_r.min(end_r), anchor_r.max(end_r));
    let (c1, c2) = (anchor_c.min(end_c), anchor_c.max(end_c));
    for r in r1..=r2 {
        for c in c1..=c2 {
            if r == anchor_r && c == anchor_c { continue; }
            let mut next = src.clone();
            if src.raw.starts_with('=') {
                next.raw = offset_formula_for_fill(&src.raw, r as i32 - anchor_r as i32, c as i32 - anchor_c as i32);
                next.cached_value = None;
                next.cached_num = None;
                next.is_cached_excel_formula = false;
            }
            sheet.set_cell(r, c, next);
        }
    }
}

pub fn collect_column_autocomplete(sheet: &Sheet, col: u16, exclude_row: u32, prefix: &str) -> Vec<String> {
    let needle = prefix.trim().to_lowercase();
    let mut unique = BTreeSet::new();
    for (&r, cols) in &sheet.cells {
        if r == 0 || r == exclude_row { continue; }
        if let Some(cell) = cols.get(&col) {
            let val = cell.raw.trim();
            if val.is_empty() || val.starts_with('=') || parse_localized_number(val).is_some() { continue; }
            if needle.is_empty() || val.to_lowercase().starts_with(&needle) {
                unique.insert(val.to_string());
                if unique.len() >= 12 { break; }
            }
        }
    }
    unique.into_iter().collect()
}

pub fn sort_sheet_rows(
    sheet: &mut Sheet,
    col: u16,
    ascending: bool,
    evaluated: &HashMap<(u32, u16), EvaluatedCell>,
) {
    let max_row = sheet.max_used_row();
    if max_row < 2 { return; }
    let header = sheet.cells.remove(&0);
    let mut rows: Vec<(BTreeMap<u16, TableCell>, Option<f64>, String)> = Vec::new();
    for r in 1..=max_row {
        if let Some(cols) = sheet.cells.remove(&r) {
            let eval = evaluated.get(&(r, col));
            let num = eval.and_then(|e| e.numeric);
            let txt = eval.map(|e| e.display.to_lowercase())
                .unwrap_or_else(|| cols.get(&col).map(|c| c.raw.to_lowercase()).unwrap_or_default());
            rows.push((cols, num, txt));
        }
    }
    rows.sort_by(|a, b| {
        let ord = match (a.1, b.1) {
            (Some(x), Some(y)) => x.partial_cmp(&y).unwrap_or(std::cmp::Ordering::Equal),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => a.2.cmp(&b.2),
        };
        if ascending { ord } else { ord.reverse() }
    });
    if let Some(h) = header { sheet.cells.insert(0, h); }
    for (idx, (cols, _, _)) in rows.into_iter().enumerate() {
        sheet.cells.insert((idx + 1) as u32, cols);
    }
}

pub fn compute_selection_stats(
    sheet: &Sheet,
    evaluated: &HashMap<(u32, u16), EvaluatedCell>,
    r1: u32, c1: u16, r2: u32, c2: u16,
) -> SelectionStats {
    let (ra, rb) = (r1.min(r2), r1.max(r2));
    let (ca, cb) = (c1.min(c2), c1.max(c2));
    let mut stats = SelectionStats {
        cell_count: ((rb - ra + 1) as usize).saturating_mul((cb - ca + 1) as usize),
        ..SelectionStats::default()
    };
    for (&r, cols) in sheet.cells.range(ra..=rb) {
        for (&c, cell) in cols.range(ca..=cb) {
            if !cell.raw.trim().is_empty() { stats.non_empty_count += 1; }
            if let Some(n) = evaluated.get(&(r, c)).and_then(|e| e.numeric) {
                stats.numeric_count += 1;
                stats.sum += n;
                stats.min = Some(stats.min.map_or(n, |m| m.min(n)));
                stats.max = Some(stats.max.map_or(n, |m| m.max(n)));
            }
        }
    }
    if stats.numeric_count > 0 { stats.avg = stats.sum / stats.numeric_count as f64; }
    stats
}

pub fn find_matches_in_sheet(
    sheet: &Sheet,
    evaluated: &HashMap<(u32, u16), EvaluatedCell>,
    query: &str,
) -> Vec<(u32, u16)> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() { return Vec::new(); }
    let mut hits = Vec::new();
    for (&r, cols) in &sheet.cells {
        for (&c, cell) in cols {
            let disp = evaluated.get(&(r, c)).map(|e| e.display.to_lowercase()).unwrap_or_default();
            if cell.raw.to_lowercase().contains(&needle) || disp.contains(&needle) {
                hits.push((r, c));
            }
        }
    }
    hits
}

pub fn toggle_merge_range(sheet: &mut Sheet, r1: u32, c1: u16, r2: u32, c2: u16) {
    let range = SheetMergeRange::normalized(r1, c1, r2, c2);
    if let Some(pos) = sheet.merges.iter().position(|m| m.contains(range.r1, range.c1)) {
        sheet.merges.remove(pos);
    } else if range.r1 != range.r2 || range.c1 != range.c2 {
        sheet.merges.retain(|m| m.r2 < range.r1 || m.r1 > range.r2 || m.c2 < range.c1 || m.c1 > range.c2);
        sheet.merges.push(range);
    }
}
