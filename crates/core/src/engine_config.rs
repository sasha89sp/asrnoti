use serde::{Deserialize, Serialize};

/// Selectable Markdown preview engine for note rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MarkdownPreviewEngine {
    /// Lightweight zero-dependency built-in preview parser (default).
    #[default]
    BuiltIn,
    /// Full CommonMark + GitHub Flavored Markdown AST parser (`comrak`).
    Comrak,
    /// Fast streaming CommonMark + GFM pull parser (`pulldown-cmark`).
    PulldownCmark,
}

impl MarkdownPreviewEngine {
    pub fn as_key(self) -> &'static str {
        match self {
            Self::BuiltIn => "builtin",
            Self::Comrak => "comrak",
            Self::PulldownCmark => "pulldown",
        }
    }

    pub fn from_key(key: &str) -> Self {
        match key.trim().to_ascii_lowercase().as_str() {
            "comrak" => Self::Comrak,
            "pulldown" | "pulldown-cmark" | "pulldown_cmark" => Self::PulldownCmark,
            _ => Self::BuiltIn,
        }
    }
}

/// Selectable spreadsheet formula evaluation engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TableFormulaEngine {
    /// Fast built-in Rust formula evaluator with native RU/EN aliases (default).
    #[default]
    BuiltIn,
    /// Full Excel-compatible formula engine (`ironcalc_base`, 180+ functions).
    IronCalc,
}

impl TableFormulaEngine {
    pub fn as_key(self) -> &'static str {
        match self {
            Self::BuiltIn => "builtin",
            Self::IronCalc => "ironcalc",
        }
    }

    pub fn from_key(key: &str) -> Self {
        match key.trim().to_ascii_lowercase().as_str() {
            "ironcalc" => Self::IronCalc,
            _ => Self::BuiltIn,
        }
    }
}

/// Selectable Excel (`.xlsx`) import engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ExcelImportEngine {
    /// Fast streaming import via `calamine` (values, formulas, merges; default).
    #[default]
    FastCalamine,
    /// Styled `.xlsx` import via `umya-spreadsheet` (preserves colors, fonts, borders, widths).
    StyledUmya,
}

impl ExcelImportEngine {
    pub fn as_key(self) -> &'static str {
        match self {
            Self::FastCalamine => "fast",
            Self::StyledUmya => "umya",
        }
    }

    pub fn from_key(key: &str) -> Self {
        match key.trim().to_ascii_lowercase().as_str() {
            "umya" | "styled_umya" => Self::StyledUmya,
            _ => Self::FastCalamine,
        }
    }
}

/// User-selectable processing engines for Markdown preview, table formulas, and Excel import.
/// All defaults preserve the original built-in fast implementations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct EnginesConfig {
    #[serde(default)]
    pub markdown_preview: MarkdownPreviewEngine,
    #[serde(default)]
    pub table_formula: TableFormulaEngine,
    #[serde(default)]
    pub excel_import: ExcelImportEngine,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_keys_roundtrip_and_default_to_builtin() {
        let def = EnginesConfig::default();
        assert_eq!(def.markdown_preview, MarkdownPreviewEngine::BuiltIn);
        assert_eq!(def.table_formula, TableFormulaEngine::BuiltIn);
        assert_eq!(def.excel_import, ExcelImportEngine::FastCalamine);

        assert_eq!(MarkdownPreviewEngine::from_key("comrak"), MarkdownPreviewEngine::Comrak);
        assert_eq!(MarkdownPreviewEngine::from_key("pulldown"), MarkdownPreviewEngine::PulldownCmark);
        assert_eq!(MarkdownPreviewEngine::from_key("other"), MarkdownPreviewEngine::BuiltIn);
        assert_eq!(TableFormulaEngine::from_key("ironcalc"), TableFormulaEngine::IronCalc);
        assert_eq!(TableFormulaEngine::from_key(""), TableFormulaEngine::BuiltIn);
        assert_eq!(ExcelImportEngine::from_key("umya"), ExcelImportEngine::StyledUmya);
        assert_eq!(ExcelImportEngine::from_key("fast"), ExcelImportEngine::FastCalamine);
    }
}
