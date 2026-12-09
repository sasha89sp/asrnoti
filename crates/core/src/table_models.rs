use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_TABLE_SHEETS_PER_WORKBOOK: usize = 20;
pub const MAX_TABLE_ROWS: u32 = 5_000;
pub const MAX_TABLE_COLS: u16 = 64;
pub const DEFAULT_TABLE_ROWS: u32 = 100;
pub const DEFAULT_TABLE_COLS: u16 = 16;
pub const MAX_UNDO_STEPS: usize = 80;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CellAlign {
    #[default]
    Auto,
    Left,
    Center,
    Right,
}

impl CellAlign {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Left => "left",
            Self::Center => "center",
            Self::Right => "right",
        }
    }
    pub fn from_str(s: &str) -> Self {
        match s {
            "left" => Self::Left,
            "center" => Self::Center,
            "right" => Self::Right,
            _ => Self::Auto,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CellNumberFormat {
    #[default]
    Plain,
    CurrencyRub,
    Percent,
    Decimal2,
    DateRu,
    Checkbox,
}

impl CellNumberFormat {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Plain => "plain",
            Self::CurrencyRub => "currency_rub",
            Self::Percent => "percent",
            Self::Decimal2 => "decimal2",
            Self::DateRu => "date_ru",
            Self::Checkbox => "checkbox",
        }
    }
    pub fn from_str(s: &str) -> Self {
        match s {
            "currency_rub" | "currency" => Self::CurrencyRub,
            "percent" => Self::Percent,
            "decimal2" | "decimal" => Self::Decimal2,
            "date_ru" | "date" => Self::DateRu,
            "checkbox" => Self::Checkbox,
            _ => Self::Plain,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CellBorderStyle {
    #[default]
    None,
    All,
    Outer,
    BottomTotal,
}

impl CellBorderStyle {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::None => "none",
            Self::All => "all",
            Self::Outer => "outer",
            Self::BottomTotal => "bottom_total",
        }
    }
    pub fn from_str(s: &str) -> Self {
        match s {
            "all" => Self::All,
            "outer" => Self::Outer,
            "bottom_total" => Self::BottomTotal,
            _ => Self::None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct CellStyle {
    #[serde(default)]
    pub bold: bool,
    #[serde(default)]
    pub italic: bool,
    #[serde(default)]
    pub underline: bool,
    #[serde(default)]
    pub strike: bool,
    #[serde(default)]
    pub font_size: u8,
    #[serde(default)]
    pub fg_hex: Option<String>,
    #[serde(default)]
    pub bg_hex: Option<String>,
    #[serde(default)]
    pub align: CellAlign,
    #[serde(default)]
    pub wrap: bool,
    #[serde(default)]
    pub format: CellNumberFormat,
    #[serde(default)]
    pub border: CellBorderStyle,
}

impl CellStyle {
    pub fn is_default(&self) -> bool {
        !self.bold && !self.italic && !self.underline && !self.strike
            && self.font_size == 0 && self.fg_hex.is_none() && self.bg_hex.is_none()
            && self.align == CellAlign::Auto && !self.wrap
            && self.format == CellNumberFormat::Plain && self.border == CellBorderStyle::None
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct TableCell {
    #[serde(default)]
    pub raw: String,
    #[serde(default)]
    pub style: CellStyle,
    #[serde(default)]
    pub cached_value: Option<String>,
    #[serde(default)]
    pub cached_num: Option<f64>,
    #[serde(default)]
    pub is_cached_excel_formula: bool,
}

impl TableCell {
    pub fn is_empty(&self) -> bool {
        self.raw.is_empty() && self.style.is_default() && self.cached_value.is_none()
    }
    pub fn with_raw(raw: impl Into<String>) -> Self {
        Self { raw: raw.into(), ..Self::default() }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SheetMergeRange {
    pub r1: u32,
    pub c1: u16,
    pub r2: u32,
    pub c2: u16,
}

impl SheetMergeRange {
    pub fn normalized(r1: u32, c1: u16, r2: u32, c2: u16) -> Self {
        Self { r1: r1.min(r2), c1: c1.min(c2), r2: r1.max(r2), c2: c1.max(c2) }
    }
    pub fn contains(&self, r: u32, c: u16) -> bool {
        r >= self.r1 && r <= self.r2 && c >= self.c1 && c <= self.c2
    }
}

fn default_rev() -> u64 { 1 }
fn default_rows() -> u32 { DEFAULT_TABLE_ROWS }
fn default_cols() -> u16 { DEFAULT_TABLE_COLS }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Workbook {
    pub id: String,
    pub title: String,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default)]
    pub deleted_at: Option<String>,
    #[serde(default)]
    pub active_sheet_id: Option<String>,
    #[serde(default = "default_rev")]
    pub rev: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sheet {
    pub id: String,
    pub workbook_id: String,
    pub name: String,
    #[serde(default)]
    pub position: i32,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default)]
    pub deleted_at: Option<String>,
    #[serde(default = "default_rev")]
    pub rev: u64,
    #[serde(default = "default_rows")]
    pub row_count: u32,
    #[serde(default = "default_cols")]
    pub col_count: u16,
    #[serde(default)]
    pub frozen_rows: u32,
    #[serde(default)]
    pub frozen_cols: u16,
    #[serde(default)]
    pub col_widths: BTreeMap<u16, u16>,
    #[serde(default)]
    pub row_heights: BTreeMap<u32, u16>,
    #[serde(default)]
    pub hidden_rows: BTreeSet<u32>,
    #[serde(default)]
    pub hidden_cols: BTreeSet<u16>,
    #[serde(default)]
    pub merges: Vec<SheetMergeRange>,
    #[serde(default)]
    pub cells: BTreeMap<u32, BTreeMap<u16, TableCell>>,
    #[serde(default)]
    pub row_attachments: BTreeMap<u32, Vec<String>>,
    #[serde(default)]
    pub default_profile_id: Option<String>,
}

impl Sheet {
    pub fn new(
        id: impl Into<String>,
        workbook_id: impl Into<String>,
        name: impl Into<String>,
        position: i32,
        now: &str,
    ) -> Self {
        Self {
            id: id.into(),
            workbook_id: workbook_id.into(),
            name: name.into(),
            position,
            created_at: now.to_string(),
            updated_at: now.to_string(),
            deleted_at: None,
            rev: 1,
            row_count: DEFAULT_TABLE_ROWS,
            col_count: DEFAULT_TABLE_COLS,
            frozen_rows: 1,
            frozen_cols: 0,
            col_widths: BTreeMap::new(),
            row_heights: BTreeMap::new(),
            hidden_rows: BTreeSet::new(),
            hidden_cols: BTreeSet::new(),
            merges: Vec::new(),
            cells: BTreeMap::new(),
            row_attachments: BTreeMap::new(),
            default_profile_id: None,
        }
    }

    pub fn get_cell(&self, row: u32, col: u16) -> Option<&TableCell> {
        self.cells.get(&row).and_then(|cols| cols.get(&col))
    }

    pub fn set_cell(&mut self, row: u32, col: u16, cell: TableCell) {
        if row >= MAX_TABLE_ROWS || col >= MAX_TABLE_COLS {
            return;
        }
        if row + 1 > self.row_count {
            self.row_count = (row + 1).min(MAX_TABLE_ROWS);
        }
        if col + 1 > self.col_count {
            self.col_count = (col + 1).min(MAX_TABLE_COLS);
        }
        if cell.is_empty() {
            if let Some(cols) = self.cells.get_mut(&row) {
                cols.remove(&col);
                if cols.is_empty() {
                    self.cells.remove(&row);
                }
            }
            return;
        }
        self.cells.entry(row).or_default().insert(col, cell);
    }

    pub fn populated_cell_count(&self) -> usize {
        self.cells.values().map(|r| r.values().filter(|c| !c.raw.is_empty()).count()).sum()
    }

    pub fn max_used_row(&self) -> u32 {
        self.cells.keys().next_back().copied().unwrap_or(0)
    }

    pub fn max_used_col(&self) -> u16 {
        self.cells.values().filter_map(|r| r.keys().next_back().copied()).max().unwrap_or(0)
    }

    pub fn col_width_px(&self, col: u16) -> u16 {
        self.col_widths.get(&col).copied().unwrap_or(116)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SheetSnapshot {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub frozen_rows: u32,
    #[serde(default)]
    pub frozen_cols: u16,
    pub row_count: u32,
    pub col_count: u16,
    pub col_widths: BTreeMap<u16, u16>,
    pub row_heights: BTreeMap<u32, u16>,
    pub hidden_rows: BTreeSet<u32>,
    pub hidden_cols: BTreeSet<u16>,
    pub merges: Vec<SheetMergeRange>,
    pub cells: BTreeMap<u32, BTreeMap<u16, TableCell>>,
    pub row_attachments: BTreeMap<u32, Vec<String>>,
}

impl SheetSnapshot {
    pub fn from_sheet(sheet: &Sheet) -> Self {
        Self {
            name: sheet.name.clone(),
            frozen_rows: sheet.frozen_rows,
            frozen_cols: sheet.frozen_cols,
            row_count: sheet.row_count,
            col_count: sheet.col_count,
            col_widths: sheet.col_widths.clone(),
            row_heights: sheet.row_heights.clone(),
            hidden_rows: sheet.hidden_rows.clone(),
            hidden_cols: sheet.hidden_cols.clone(),
            merges: sheet.merges.clone(),
            cells: sheet.cells.clone(),
            row_attachments: sheet.row_attachments.clone(),
        }
    }
    pub fn apply_to(&self, sheet: &mut Sheet) {
        if !self.name.is_empty() {
            sheet.name = self.name.clone();
        }
        sheet.frozen_rows = self.frozen_rows;
        sheet.frozen_cols = self.frozen_cols;
        sheet.row_count = self.row_count;
        sheet.col_count = self.col_count;
        sheet.col_widths = self.col_widths.clone();
        sheet.row_heights = self.row_heights.clone();
        sheet.hidden_rows = self.hidden_rows.clone();
        sheet.hidden_cols = self.hidden_cols.clone();
        sheet.merges = self.merges.clone();
        sheet.cells = self.cells.clone();
        sheet.row_attachments = self.row_attachments.clone();
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SheetUndoStack {
    #[serde(default)]
    pub undo: Vec<SheetSnapshot>,
    #[serde(default)]
    pub redo: Vec<SheetSnapshot>,
}

impl SheetUndoStack {
    pub fn push(&mut self, before: SheetSnapshot) {
        self.undo.push(before);
        if self.undo.len() > MAX_UNDO_STEPS {
            let excess = self.undo.len() - MAX_UNDO_STEPS;
            self.undo.drain(0..excess);
        }
        self.redo.clear();
    }
    pub fn undo(&mut self, current: SheetSnapshot) -> Option<SheetSnapshot> {
        let prev = self.undo.pop()?;
        self.redo.push(current);
        if self.redo.len() > MAX_UNDO_STEPS {
            let excess = self.redo.len() - MAX_UNDO_STEPS;
            self.redo.drain(0..excess);
        }
        Some(prev)
    }
    pub fn redo(&mut self, current: SheetSnapshot) -> Option<SheetSnapshot> {
        let next = self.redo.pop()?;
        self.undo.push(current);
        if self.undo.len() > MAX_UNDO_STEPS {
            let excess = self.undo.len() - MAX_UNDO_STEPS;
            self.undo.drain(0..excess);
        }
        Some(next)
    }
    pub fn can_undo(&self) -> bool { !self.undo.is_empty() }
    pub fn can_redo(&self) -> bool { !self.redo.is_empty() }
}
