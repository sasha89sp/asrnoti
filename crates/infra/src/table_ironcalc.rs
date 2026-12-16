use ironcalc_base::cell::CellValue;
use ironcalc_base::Model;
use std::collections::{HashMap, HashSet};
use voicenote_core::{
    evaluate_sheet, format_evaluated_display, parse_localized_number, EvaluatedCell, Sheet,
    TableFormulaEngine,
};

/// Detailed outcome of evaluating a sheet with the configured formula engine.
#[derive(Debug, Clone)]
pub struct FormulaEvalOutcome {
    pub cells: HashMap<(u32, u16), EvaluatedCell>,
    pub requested_engine: TableFormulaEngine,
    pub actual_engine: TableFormulaEngine,
    pub fell_back_to_builtin: bool,
    pub elapsed_ms: u64,
    pub note: String,
}

/// Evaluates all cells on `active_sheet_id` using either the fast built-in engine (default)
/// or `ironcalc_base` (180+ Excel functions with RU→EN alias normalization), returning full engine telemetry.
pub fn evaluate_sheet_with_engine_status(
    sheets: &[Sheet],
    active_sheet_id: &str,
    engine: TableFormulaEngine,
) -> FormulaEvalOutcome {
    let t0 = std::time::Instant::now();
    match engine {
        TableFormulaEngine::BuiltIn => {
            let cells = evaluate_sheet(sheets, active_sheet_id);
            FormulaEvalOutcome {
                cells,
                requested_engine: engine,
                actual_engine: TableFormulaEngine::BuiltIn,
                fell_back_to_builtin: false,
                elapsed_ms: t0.elapsed().as_millis() as u64,
                note: String::new(),
            }
        }
        TableFormulaEngine::IronCalc => match try_evaluate_sheet_ironcalc(sheets, active_sheet_id) {
            Ok(cells) => FormulaEvalOutcome {
                cells,
                requested_engine: engine,
                actual_engine: TableFormulaEngine::IronCalc,
                fell_back_to_builtin: false,
                elapsed_ms: t0.elapsed().as_millis() as u64,
                note: String::new(),
            },
            Err(err) => {
                let cells = evaluate_sheet(sheets, active_sheet_id);
                FormulaEvalOutcome {
                    cells,
                    requested_engine: engine,
                    actual_engine: TableFormulaEngine::BuiltIn,
                    fell_back_to_builtin: true,
                    elapsed_ms: t0.elapsed().as_millis() as u64,
                    note: err,
                }
            }
        },
    }
}

/// Evaluates all cells on `active_sheet_id` using either the fast built-in engine (default)
/// or `ironcalc_base` (180+ Excel functions with RU→EN alias normalization).
pub fn evaluate_sheet_with_engine(
    sheets: &[Sheet],
    active_sheet_id: &str,
    engine: TableFormulaEngine,
) -> HashMap<(u32, u16), EvaluatedCell> {
    evaluate_sheet_with_engine_status(sheets, active_sheet_id, engine).cells
}

/// Evaluates a workbook sheet via `ironcalc_base::Model`, translating Russian Excel function
/// aliases and `;` argument separators into standard English Excel syntax.
/// Falls back transparently to the built-in evaluator if model creation fails.
pub fn evaluate_sheet_ironcalc(
    sheets: &[Sheet],
    active_sheet_id: &str,
) -> HashMap<(u32, u16), EvaluatedCell> {
    try_evaluate_sheet_ironcalc(sheets, active_sheet_id)
        .unwrap_or_else(|_| evaluate_sheet(sheets, active_sheet_id))
}

fn try_evaluate_sheet_ironcalc(
    sheets: &[Sheet],
    active_sheet_id: &str,
) -> Result<HashMap<(u32, u16), EvaluatedCell>, String> {
    let Some(target_pos) = sheets.iter().position(|s| s.id == active_sheet_id) else {
        return Ok(HashMap::new());
    };
    let mut model = Model::new_empty("asrq", "en", "UTC", "en")
        .map_err(|e| format!("IronCalc init failed: {e}"))?;

    // Map each AsrQ sheet to an IronCalc sheet index (index 0 is pre-created as "Sheet1").
    let mut sheet_indices: HashMap<String, u32> = HashMap::new();
    let mut used_names: HashSet<String> = HashSet::new();
    let mut sheet1_taken = false;
    let mut next_idx: u32 = 1;

    for sh in sheets {
        let base_name = sanitize_excel_sheet_name(&sh.name);
        if !sheet1_taken && base_name.eq_ignore_ascii_case("Sheet1") {
            sheet1_taken = true;
            used_names.insert("sheet1".into());
            sheet_indices.insert(sh.id.clone(), 0);
            continue;
        }
        let mut candidate = base_name.clone();
        let mut suffix = 2usize;
        while used_names.contains(&candidate.to_lowercase()) || candidate.eq_ignore_ascii_case("Sheet1") {
            candidate = format!("{base_name}_{suffix}");
            suffix += 1;
        }
        if model.add_sheet(&candidate).is_ok() {
            used_names.insert(candidate.to_lowercase());
            sheet_indices.insert(sh.id.clone(), next_idx);
            next_idx += 1;
        }
    }

    let Some(&target_ic_idx) = sheet_indices.get(active_sheet_id) else {
        return Err("IronCalc: active sheet mapping missing".into());
    };

    // Populate cells across all workbook sheets so cross-sheet formulas (Sheet2!B5) resolve.
    for sh in sheets {
        let Some(&ic_idx) = sheet_indices.get(&sh.id) else {
            continue;
        };
        for (&r, cols) in &sh.cells {
            let row_1 = (r + 1) as i32;
            for (&c, cell) in cols {
                let raw = cell.raw.trim();
                if raw.is_empty() {
                    continue;
                }
                let col_1 = i32::from(c) + 1;
                let input = if raw.starts_with('=') {
                    normalize_formula_for_ironcalc(raw)
                } else if let Some(num) = parse_localized_number(raw) {
                    format!("{num}")
                } else {
                    cell.raw.clone()
                };
                let _ = model.set_user_input(ic_idx, row_1, col_1, input);
            }
        }
    }

    model.evaluate();

    let sheet = &sheets[target_pos];
    let mut out = HashMap::new();
    for (&r, cols) in &sheet.cells {
        let row_1 = (r + 1) as i32;
        for (&c, cell) in cols {
            let col_1 = i32::from(c) + 1;
            let is_formula = cell.raw.trim_start().starts_with('=');
            let mut eval = match model.get_cell_value_by_index(target_ic_idx, row_1, col_1) {
                Ok(CellValue::None) => {
                    if is_formula && cell.cached_value.is_some() {
                        EvaluatedCell {
                            display: cell.cached_value.clone().unwrap_or_default(),
                            numeric: cell.cached_num,
                            is_error: false,
                            is_negative: cell.cached_num.map(|n| n < 0.0).unwrap_or(false),
                            is_formula,
                            is_cached_excel: true,
                            error_hint: Some("Формула Excel (кэш)".into()),
                        }
                    } else {
                        EvaluatedCell::default()
                    }
                }
                Ok(CellValue::Number(n)) => {
                    let clean = if n.is_infinite() || n.is_nan() { 0.0 } else { n };
                    EvaluatedCell {
                        display: String::new(),
                        numeric: Some(clean),
                        is_error: false,
                        is_negative: clean < 0.0,
                        is_formula,
                        is_cached_excel: false,
                        error_hint: None,
                    }
                }
                Ok(CellValue::Boolean(b)) => EvaluatedCell {
                    display: if b { "ИСТИНА" } else { "ЛОЖЬ" }.into(),
                    numeric: None,
                    is_error: false,
                    is_negative: false,
                    is_formula,
                    is_cached_excel: false,
                    error_hint: None,
                },
                Ok(CellValue::String(s)) => {
                    if is_formula && is_excel_error_code(&s) {
                        if let Some(ref cached) = cell.cached_value {
                            if cell.is_cached_excel_formula {
                                EvaluatedCell {
                                    display: cached.clone(),
                                    numeric: cell.cached_num,
                                    is_error: false,
                                    is_negative: cell.cached_num.map(|n| n < 0.0).unwrap_or(false),
                                    is_formula,
                                    is_cached_excel: true,
                                    error_hint: Some(format!("Кэш Excel ({s})")),
                                }
                            } else {
                                EvaluatedCell {
                                    display: s.clone(),
                                    numeric: None,
                                    is_error: true,
                                    is_negative: false,
                                    is_formula,
                                    is_cached_excel: false,
                                    error_hint: Some(s),
                                }
                            }
                        } else {
                            EvaluatedCell {
                                display: s.clone(),
                                numeric: None,
                                is_error: true,
                                is_negative: false,
                                is_formula,
                                is_cached_excel: false,
                                error_hint: Some(s),
                            }
                        }
                    } else {
                        EvaluatedCell {
                            display: s,
                            numeric: None,
                            is_error: false,
                            is_negative: false,
                            is_formula,
                            is_cached_excel: false,
                            error_hint: None,
                        }
                    }
                }
                #[allow(unreachable_patterns)]
                Ok(_) => EvaluatedCell {
                    display: model
                        .get_formatted_cell_value(target_ic_idx, row_1, col_1)
                        .unwrap_or_default(),
                    numeric: None,
                    is_error: false,
                    is_negative: false,
                    is_formula,
                    is_cached_excel: false,
                    error_hint: None,
                },
                Err(err) => EvaluatedCell {
                    display: "#ОШИБКА".into(),
                    numeric: None,
                    is_error: true,
                    is_negative: false,
                    is_formula,
                    is_cached_excel: false,
                    error_hint: Some(err),
                },
            };

            if !eval.is_error {
                eval.display = format_evaluated_display(&eval, &cell.raw, &cell.style);
            }
            out.insert((r, c), eval);
        }
    }
    Ok(out)
}

fn is_excel_error_code(s: &str) -> bool {
    matches!(
        s.trim(),
        "#DIV/0!"
            | "#VALUE!"
            | "#REF!"
            | "#NAME?"
            | "#NUM!"
            | "#N/A"
            | "#NULL!"
            | "#ERROR!"
            | "#CALC!"
            | "#SPILL!"
    )
}

fn sanitize_excel_sheet_name(name: &str) -> String {
    let clean: String = name
        .trim()
        .chars()
        .map(|c| match c {
            ':' | '\\' | '/' | '?' | '*' | '[' | ']' => '_',
            _ => c,
        })
        .take(31)
        .collect();
    if clean.is_empty() {
        "Лист".into()
    } else {
        clean
    }
}

/// Translates Russian Excel function names, `;` argument separators, and localized
/// decimal commas inside numeric literals into English Excel syntax for IronCalc.
pub fn normalize_formula_for_ironcalc(raw: &str) -> String {
    let chars: Vec<char> = raw.chars().collect();
    let mut out = String::with_capacity(raw.len() + 16);
    let mut i = 0usize;
    let mut in_str = false;
    let mut in_single = false;

    while i < chars.len() {
        let ch = chars[i];
        if in_str {
            out.push(ch);
            if ch == '"' {
                if i + 1 < chars.len() && chars[i + 1] == '"' {
                    out.push('"');
                    i += 2;
                    continue;
                }
                in_str = false;
            }
            i += 1;
            continue;
        }
        if in_single {
            out.push(ch);
            if ch == '\'' {
                in_single = false;
            }
            i += 1;
            continue;
        }
        if ch == '"' {
            in_str = true;
            out.push(ch);
            i += 1;
            continue;
        }
        if ch == '\'' {
            in_single = true;
            out.push(ch);
            i += 1;
            continue;
        }
        if ch == ';' {
            out.push(',');
            i += 1;
            continue;
        }
        // Decimal comma inside numeric literal (e.g. `0,1` → `0.1`, but not `A1,B1`).
        if ch == ','
            && i > 0
            && i + 1 < chars.len()
            && chars[i - 1].is_ascii_digit()
            && chars[i + 1].is_ascii_digit()
            && !looks_like_cell_ref_end(&chars, i - 1)
        {
            out.push('.');
            i += 1;
            continue;
        }
        if ch.is_alphabetic() || ch == '_' {
            let start = i;
            while i < chars.len()
                && (chars[i].is_alphanumeric() || chars[i] == '_' || chars[i] == '.')
            {
                i += 1;
            }
            let ident: String = chars[start..i].iter().collect();
            let next_is_paren = chars.get(i).copied() == Some('(');
            if next_is_paren {
                if let Some(en_fn) = ru_to_en_excel_fn(&ident) {
                    out.push_str(en_fn);
                } else {
                    out.push_str(&ident);
                }
            } else {
                out.push_str(&ident);
            }
            continue;
        }
        out.push(ch);
        i += 1;
    }
    out
}

fn looks_like_cell_ref_end(chars: &[char], digit_idx: usize) -> bool {
    let mut k = digit_idx;
    while k > 0 && chars[k].is_ascii_digit() {
        k -= 1;
    }
    chars[k].is_ascii_alphabetic()
}

fn ru_to_en_excel_fn(name: &str) -> Option<&'static str> {
    match name.to_uppercase().as_str() {
        "СУММ" => Some("SUM"),
        "СРЗНАЧ" => Some("AVERAGE"),
        "МИН" => Some("MIN"),
        "МАКС" => Some("MAX"),
        "СЧЁТ" | "СЧЕТ" => Some("COUNT"),
        "СЧЁТЗ" | "СЧЕТЗ" => Some("COUNTA"),
        "СЧИТАТЬПУСТОТЫ" => Some("COUNTBLANK"),
        "СУММЕСЛИ" => Some("SUMIF"),
        "СУММЕСЛИМН" => Some("SUMIFS"),
        "СЧЁТЕСЛИ" | "СЧЕТЕСЛИ" => Some("COUNTIF"),
        "СЧЁТЕСЛИМН" | "СЧЕТЕСЛИМН" => Some("COUNTIFS"),
        "СРЗНАЧЕСЛИ" => Some("AVERAGEIF"),
        "ЕСЛИ" => Some("IF"),
        "ЕСЛИОШИБКА" => Some("IFERROR"),
        "И" => Some("AND"),
        "ИЛИ" => Some("OR"),
        "НЕ" => Some("NOT"),
        "ОКРУГЛ" => Some("ROUND"),
        "ОКРУГЛВВЕРХ" => Some("ROUNDUP"),
        "ОКРУГЛВНИЗ" => Some("ROUNDDOWN"),
        "АБС" => Some("ABS"),
        "КОРЕНЬ" => Some("SQRT"),
        "СТЕПЕНЬ" => Some("POWER"),
        "ОСТАТ" => Some("MOD"),
        "ЦЕЛОЕ" => Some("INT"),
        "ВПР" => Some("VLOOKUP"),
        "ГПР" => Some("HLOOKUP"),
        "ИНДЕКС" => Some("INDEX"),
        "ПОИСКПОЗ" => Some("MATCH"),
        "ПРОСМОТРX" => Some("XLOOKUP"),
        "СЦЕПИТЬ" => Some("CONCATENATE"),
        "СЦЕП" => Some("CONCAT"),
        "ДЛСТР" => Some("LEN"),
        "ЛЕВСИМВ" => Some("LEFT"),
        "ПРАВСИМВ" => Some("RIGHT"),
        "ПСТР" => Some("MID"),
        "ПРОПИСН" => Some("UPPER"),
        "СТРОЧН" => Some("LOWER"),
        "СЖПРОБЕЛЫ" => Some("TRIM"),
        "СЕГОДНЯ" => Some("TODAY"),
        "ТДАТА" => Some("NOW"),
        "ГОД" => Some("YEAR"),
        "МЕСЯЦ" => Some("MONTH"),
        "ДЕНЬ" => Some("DAY"),
        "ДАТА" => Some("DATE"),
        "ПЛТ" => Some("PMT"),
        "ЧПС" => Some("NPV"),
        "ВСД" => Some("IRR"),
        "МЕДИАНА" => Some("MEDIAN"),
        "СУММПРОИЗВ" => Some("SUMPRODUCT"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voicenote_core::TableCell;

    #[test]
    fn normalizes_russian_formulas_and_evaluates_with_ironcalc() {
        assert_eq!(
            normalize_formula_for_ironcalc("=ЕСЛИ(B5>1500;ОКРУГЛ(B5*0,1;2);0)"),
            "=IF(B5>1500,ROUND(B5*0.1,2),0)"
        );
        let mut s1 = Sheet::new("s1", "w1", "Бюджет", 0, "2026-01-01T00:00:00Z");
        s1.set_cell(0, 0, TableCell::with_raw("100"));
        s1.set_cell(1, 0, TableCell::with_raw("250,50"));
        s1.set_cell(2, 0, TableCell::with_raw("=СУММ(A1:A2)"));
        s1.set_cell(3, 0, TableCell::with_raw("=СРЗНАЧ(A1:A2)"));
        let res = evaluate_sheet_ironcalc(&[s1.clone()], "s1");
        assert_eq!(res.get(&(2, 0)).and_then(|c| c.numeric), Some(350.5));
        assert_eq!(res.get(&(3, 0)).and_then(|c| c.numeric), Some(175.25));

        let out_ic = evaluate_sheet_with_engine_status(&[s1.clone()], "s1", TableFormulaEngine::IronCalc);
        assert_eq!(out_ic.actual_engine, TableFormulaEngine::IronCalc);
        assert!(!out_ic.fell_back_to_builtin);

        let out_bi = evaluate_sheet_with_engine_status(&[s1], "s1", TableFormulaEngine::BuiltIn);
        assert_eq!(out_bi.actual_engine, TableFormulaEngine::BuiltIn);
        assert!(!out_bi.fell_back_to_builtin);
        assert_eq!(out_bi.cells.get(&(2, 0)).and_then(|c| c.numeric), Some(350.5));
    }
}
