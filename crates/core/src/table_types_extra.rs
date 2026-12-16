use serde::{Deserialize, Serialize};
use std::collections::HashMap;

fn default_rev() -> u64 {
    1
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct SheetCursorState {
    pub active_row: u32,
    pub active_col: u16,
    pub scroll_row: u32,
    pub scroll_col: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct WorkbookViewPosition {
    pub active_sheet_id: Option<String>,
    #[serde(default)]
    pub sheet_cursors: HashMap<String, SheetCursorState>,
}

fn default_zoom_pct() -> u16 {
    100
}

fn default_text_scale_pct() -> u16 {
    100
}

pub fn clamp_table_zoom(pct: i32) -> u16 {
    if pct <= 0 {
        return 100;
    }
    pct.clamp(50, 200) as u16
}

pub fn clamp_table_text_scale(pct: i32) -> u16 {
    if pct <= 0 {
        return 100;
    }
    pct.clamp(80, 200) as u16
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableViewMemory {
    #[serde(default)]
    pub active_workbook_id: Option<String>,
    #[serde(default)]
    pub workbooks: HashMap<String, WorkbookViewPosition>,
    #[serde(default)]
    pub recent_colors: Vec<String>,
    #[serde(default)]
    pub formula_protection: Option<bool>,
    #[serde(default = "default_zoom_pct")]
    pub zoom_pct: u16,
    #[serde(default = "default_text_scale_pct")]
    pub text_scale_pct: u16,
    #[serde(default)]
    pub workbook_order: Vec<String>,
}

impl Default for TableViewMemory {
    fn default() -> Self {
        Self {
            active_workbook_id: None,
            workbooks: HashMap::new(),
            recent_colors: Vec::new(),
            formula_protection: None,
            zoom_pct: 100,
            text_scale_pct: 100,
            workbook_order: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SheetRevision {
    pub id: String,
    pub sheet_id: String,
    pub workbook_id: String,
    pub created_at: String,
    pub summary: String,
    pub payload_json: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiParsingProfile {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub workbook_id: Option<String>,
    #[serde(default)]
    pub sheet_id: Option<String>,
    pub prompt_instructions: String,
    #[serde(default)]
    pub column_mapping_json: String,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default)]
    pub deleted_at: Option<String>,
    #[serde(default = "default_rev")]
    pub rev: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct EvaluatedCell {
    pub display: String,
    pub numeric: Option<f64>,
    pub is_error: bool,
    pub is_negative: bool,
    pub is_formula: bool,
    pub is_cached_excel: bool,
    pub error_hint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormulaRefHighlight {
    pub sheet_name: Option<String>,
    pub r1: u32,
    pub c1: u16,
    pub r2: u32,
    pub c2: u16,
    pub color_index: u8,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct SelectionStats {
    pub cell_count: usize,
    pub non_empty_count: usize,
    pub numeric_count: usize,
    pub sum: f64,
    pub avg: f64,
    pub min: Option<f64>,
    pub max: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ExcelImportReport {
    pub workbook_id: String,
    pub workbook_title: String,
    pub sheets_imported: usize,
    pub cells_imported: usize,
    pub formulas_imported: usize,
    pub cached_complex_formulas: usize,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum GlobalSearchScope {
    #[default]
    All,
    Tables,
    Notes,
    Tasks,
    Trash,
}

impl GlobalSearchScope {
    pub fn from_str(s: &str) -> Self {
        match s {
            "tables" => Self::Tables,
            "notes" => Self::Notes,
            "tasks" => Self::Tasks,
            "trash" => Self::Trash,
            _ => Self::All,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Tables => "tables",
            Self::Notes => "notes",
            Self::Tasks => "tasks",
            Self::Trash => "trash",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GlobalSearchResult {
    pub kind: String,
    pub item_id: String,
    pub sub_id: String,
    pub cell_ref: String,
    pub row: u32,
    pub col: u16,
    pub title: String,
    pub subtitle: String,
    pub snippet: String,
    pub updated_at: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_table_text_scale_and_preserves_legacy_json() {
        assert_eq!(clamp_table_text_scale(0), 100);
        assert_eq!(clamp_table_text_scale(-20), 100);
        assert_eq!(clamp_table_text_scale(50), 80);
        assert_eq!(clamp_table_text_scale(130), 130);
        assert_eq!(clamp_table_text_scale(320), 200);

        let parsed: TableViewMemory = serde_json::from_str(r#"{"zoom_pct": 120}"#).unwrap();
        assert_eq!(parsed.zoom_pct, 120);
        assert_eq!(parsed.text_scale_pct, 100);
    }
}
