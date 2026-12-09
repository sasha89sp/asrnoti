use crate::table_models::{CellNumberFormat, CellStyle, Sheet, TableCell, MAX_TABLE_COLS};
use crate::table_types_extra::EvaluatedCell;

pub fn col_to_letters(mut col: u16) -> String {
    let mut buf = Vec::new();
    loop {
        buf.push((b'A' + (col % 26) as u8) as char);
        if col < 26 { break; }
        col = col / 26 - 1;
    }
    buf.into_iter().rev().collect()
}

pub fn letters_to_col(letters: &str) -> Option<u16> {
    if letters.is_empty() || letters.len() > 3 { return None; }
    let mut acc: u32 = 0;
    for b in letters.bytes() {
        if !b.is_ascii_alphabetic() { return None; }
        acc = acc * 26 + (b.to_ascii_uppercase() - b'A') as u32 + 1;
    }
    if acc == 0 || acc > MAX_TABLE_COLS as u32 * 4 { return None; }
    Some((acc - 1) as u16)
}

pub fn format_cell_ref(row: u32, col: u16) -> String {
    format!("{}{}", col_to_letters(col), row + 1)
}

pub fn parse_cell_ref_coords(cell_ref: &str) -> Option<(u32, u16)> {
    let clean = cell_ref.trim().trim_start_matches('!').replace('$', "");
    let split = clean.find(|c: char| c.is_ascii_digit())?;
    let col = letters_to_col(&clean[..split])?;
    let row = clean[split..].parse::<u32>().ok()?.checked_sub(1)?;
    Some((row, col))
}

pub fn parse_localized_number(raw: &str) -> Option<f64> {
    let mut s = raw.trim().replace(['\u{00A0}', ' '], "");
    if s.is_empty() { return None; }
    let is_percent = s.ends_with('%');
    if is_percent { s.pop(); }
    s = s.trim_end_matches(['₽', '$', '€']).to_string();
    let has_comma = s.contains(',');
    let has_dot = s.contains('.');
    let normalized = if has_comma && !has_dot {
        s.replace(',', ".")
    } else if has_comma && has_dot {
        if s.rfind(',') > s.rfind('.') {
            s.replace('.', "").replace(',', ".")
        } else {
            s.replace(',', "")
        }
    } else {
        s
    };
    let n = normalized.parse::<f64>().ok()?;
    Some(if is_percent { n / 100.0 } else { n })
}

pub fn format_grouped_number(n: f64, decimals: usize) -> String {
    let neg = n < -1e-12;
    let formatted = format!("{:.*}", decimals, n.abs());
    let (int_part, frac_part) = match formatted.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (formatted.as_str(), None),
    };
    let mut grouped = String::with_capacity(int_part.len() + 6);
    for (idx, ch) in int_part.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 { grouped.push(' '); }
        grouped.push(ch);
    }
    let int_grouped: String = grouped.chars().rev().collect();
    let sign = if neg { "−" } else { "" };
    match frac_part {
        Some(f) if decimals > 0 => format!("{sign}{int_grouped},{f}"),
        _ => format!("{sign}{int_grouped}"),
    }
}

pub fn excel_serial_to_ru_date(serial: f64) -> String {
    let days = serial.floor() as i64;
    if days <= 0 { return String::new(); }
    let jdn = days + 2_415_019;
    let a = jdn + 32_044;
    let b = (4 * a + 3) / 146_097;
    let c = a - (146_097 * b) / 4;
    let d = (4 * c + 3) / 1_461;
    let e = c - (1_461 * d) / 4;
    let m = (5 * e + 2) / 153;
    let day = e - (153 * m + 2) / 5 + 1;
    let month = m + 3 - 12 * (m / 10);
    let year = 100 * b + d - 4_800 + (m / 10);
    format!("{:02}.{:02}.{:04}", day, month, year)
}

pub fn normalize_ru_date_text(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let sep = if s.contains('.') {
        Some('.')
    } else if s.contains('-') {
        Some('-')
    } else if s.contains('/') {
        Some('/')
    } else {
        None
    };
    if let Some(ch) = sep {
        let parts: Vec<&str> = s.split(ch).map(str::trim).collect();
        if parts.len() == 3 && parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())) {
            let (d, m, mut y) = if parts[0].len() == 4 {
                (
                    parts[2].parse::<u32>().ok()?,
                    parts[1].parse::<u32>().ok()?,
                    parts[0].parse::<u32>().ok()?,
                )
            } else {
                (
                    parts[0].parse::<u32>().ok()?,
                    parts[1].parse::<u32>().ok()?,
                    parts[2].parse::<u32>().ok()?,
                )
            };
            if y < 100 {
                y += 2000;
            }
            if (1..=31).contains(&d) && (1..=12).contains(&m) && (1900..=2999).contains(&y) {
                return Some(format!("{:02}.{:02}.{:04}", d, m, y));
            }
        }
    } else if s.len() == 8 && s.chars().all(|c| c.is_ascii_digit()) {
        let y = s[0..4].parse::<u32>().ok()?;
        let m = s[4..6].parse::<u32>().ok()?;
        let d = s[6..8].parse::<u32>().ok()?;
        if (1..=31).contains(&d) && (1..=12).contains(&m) && (1900..=2999).contains(&y) {
            return Some(format!("{:02}.{:02}.{:04}", d, m, y));
        }
    }
    None
}

pub fn format_evaluated_display(eval: &EvaluatedCell, raw: &str, style: &CellStyle) -> String {
    if style.format == CellNumberFormat::Checkbox {
        let checked = matches!(
            raw.trim().to_lowercase().as_str(),
            "true" | "1" | "да" | "yes" | "☑" | "[x]"
        ) || eval.numeric.map(|n| n != 0.0).unwrap_or(false);
        return if checked { "☑" } else { "☐" }.to_string();
    }
    if style.format == CellNumberFormat::DateRu {
        if let Some(norm) = normalize_ru_date_text(&eval.display).or_else(|| normalize_ru_date_text(raw)) {
            return norm;
        }
        if let Some(n) = eval.numeric {
            if n >= 1.0 {
                return excel_serial_to_ru_date(n);
            }
        }
        return eval.display.clone();
    }
    if let Some(n) = eval.numeric {
        return match style.format {
            CellNumberFormat::CurrencyRub => format!("{} ₽", format_grouped_number(n, 2)),
            CellNumberFormat::Percent => format!("{}%", format_grouped_number(n * 100.0, 1)),
            CellNumberFormat::Decimal2 => format_grouped_number(n, 2),
            CellNumberFormat::DateRu => excel_serial_to_ru_date(n),
            CellNumberFormat::Plain => {
                if (n - n.round()).abs() < 1e-9 {
                    format_grouped_number(n, 0)
                } else {
                    format_grouped_number(n, 2).trim_end_matches('0').trim_end_matches(',').to_string()
                }
            }
            CellNumberFormat::Checkbox => if n != 0.0 { "☑" } else { "☐" }.to_string(),
        };
    }
    eval.display.clone()
}

pub fn create_new_month_template_sheet(
    src: &Sheet,
    new_id: String,
    new_name: String,
    position: i32,
    now: &str,
) -> Sheet {
    let mut next = Sheet::new(new_id, &src.workbook_id, new_name, position, now);
    next.row_count = src.row_count;
    next.col_count = src.col_count;
    next.frozen_rows = src.frozen_rows;
    next.frozen_cols = src.frozen_cols;
    next.col_widths = src.col_widths.clone();
    next.row_heights = src.row_heights.clone();
    next.hidden_rows = src.hidden_rows.clone();
    next.hidden_cols = src.hidden_cols.clone();
    next.merges = src.merges.clone();
    next.default_profile_id = src.default_profile_id.clone();

    for (&r, cols) in &src.cells {
        for (&c, cell) in cols {
            let trimmed = cell.raw.trim();
            let keep_value = r == 0
                || trimmed.starts_with('=')
                || (c == 0 && parse_localized_number(trimmed).is_none() && cell.style.format != CellNumberFormat::Checkbox);
            let mut cloned = TableCell {
                raw: if keep_value { cell.raw.clone() } else { String::new() },
                style: cell.style.clone(),
                cached_value: None,
                cached_num: None,
                is_cached_excel_formula: false,
            };
            if cloned.style.format == CellNumberFormat::Checkbox && !keep_value {
                cloned.raw = "false".to_string();
            }
            if !cloned.is_empty() {
                next.set_cell(r, c, cloned);
            }
        }
    }
    next
}

pub fn parse_tsv_csv_grid(text: &str) -> Vec<Vec<String>> {
    let delim = if text.contains('\t') { '\t' } else if text.contains(';') { ';' } else { ',' };
    text.replace("\r\n", "\n")
        .split('\n')
        .filter(|line| !line.is_empty())
        .map(|line| line.split(delim).map(|c| c.trim().trim_matches('"').to_string()).collect())
        .collect()
}

/// Encodes a 2D table selection into RFC-4180 TSV for OS clipboard copy.
/// Cells containing tabs, newlines, or quotes are safely quoted so round-trip paste stays exact.
pub fn format_clipboard_tsv(rows: &[Vec<String>]) -> String {
    rows.iter()
        .map(|row| {
            row.iter()
                .map(|cell| {
                    if cell.contains(['\t', '\n', '\r', '"']) {
                        format!("\"{}\"", cell.replace('"', "\"\""))
                    } else {
                        cell.clone()
                    }
                })
                .collect::<Vec<_>>()
                .join("\t")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Parses clipboard text for pasting into a spreadsheet.
/// Never splits plain prose on `,` or `;`. Splits into a grid ONLY when tab-separated (TSV)
/// or explicitly marked as internal multi-row copy (`treat_newlines_as_rows`); otherwise keeps
/// the entire text verbatim inside a single 1×1 cell.
pub fn parse_clipboard_table_grid(text: &str, treat_newlines_as_rows: bool) -> Vec<Vec<String>> {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    if normalized.is_empty() {
        return Vec::new();
    }
    if !normalized.contains('\t') && !treat_newlines_as_rows {
        return vec![vec![normalized]];
    }
    let body = normalized.strip_suffix('\n').unwrap_or(&normalized);
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut cur_row: Vec<String> = Vec::new();
    let mut cur_cell = String::new();
    let mut in_quotes = false;
    let mut chars = body.chars().peekable();
    let mut at_cell_start = true;

    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cur_cell.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                cur_cell.push(ch);
            }
        } else if ch == '"' && at_cell_start {
            in_quotes = true;
            at_cell_start = false;
        } else if ch == '\t' {
            cur_row.push(std::mem::take(&mut cur_cell));
            at_cell_start = true;
        } else if ch == '\n' {
            cur_row.push(std::mem::take(&mut cur_cell));
            rows.push(std::mem::take(&mut cur_row));
            at_cell_start = true;
        } else {
            cur_cell.push(ch);
            at_cell_start = false;
        }
    }
    cur_row.push(cur_cell);
    rows.push(cur_row);
    rows
}
