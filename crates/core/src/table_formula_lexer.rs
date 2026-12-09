use crate::table_ops::{col_to_letters, letters_to_col};
use crate::table_types_extra::FormulaRefHighlight;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Tok {
    Num(f64),
    Str(String),
    Ident(String),
    SheetRef(String, String),
    Colon,
    Comma,
    Semi,
    LParen,
    RParen,
    Plus,
    Minus,
    Star,
    Slash,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Debug, Clone)]
pub struct ParsedCellRef {
    pub col_abs: bool,
    pub col: u16,
    pub row_abs: bool,
    pub row: u32,
}

pub(crate) fn tokenize(expr: &str) -> Result<Vec<Tok>, String> {
    let chars: Vec<char> = expr.chars().collect();
    let has_semi = expr.contains(';');
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if ch.is_whitespace() {
            i += 1;
            continue;
        }
        match ch {
            '+' => { out.push(Tok::Plus); i += 1; }
            '-' => { out.push(Tok::Minus); i += 1; }
            '*' => { out.push(Tok::Star); i += 1; }
            '/' => { out.push(Tok::Slash); i += 1; }
            '(' => { out.push(Tok::LParen); i += 1; }
            ')' => { out.push(Tok::RParen); i += 1; }
            ':' => { out.push(Tok::Colon); i += 1; }
            ';' => { out.push(Tok::Semi); i += 1; }
            ',' => { out.push(Tok::Comma); i += 1; }
            '=' => { out.push(Tok::Eq); i += 1; }
            '<' => {
                if i + 1 < chars.len() && chars[i + 1] == '=' {
                    out.push(Tok::Le); i += 2;
                } else if i + 1 < chars.len() && chars[i + 1] == '>' {
                    out.push(Tok::Ne); i += 2;
                } else {
                    out.push(Tok::Lt); i += 1;
                }
            }
            '>' => {
                if i + 1 < chars.len() && chars[i + 1] == '=' {
                    out.push(Tok::Ge); i += 2;
                } else {
                    out.push(Tok::Gt); i += 1;
                }
            }
            '!' if i + 1 < chars.len() && chars[i + 1] == '=' => {
                out.push(Tok::Ne); i += 2;
            }
            '"' => {
                i += 1;
                let mut s = String::new();
                while i < chars.len() {
                    if chars[i] == '"' {
                        if i + 1 < chars.len() && chars[i + 1] == '"' {
                            s.push('"');
                            i += 2;
                        } else {
                            i += 1;
                            break;
                        }
                    } else {
                        s.push(chars[i]);
                        i += 1;
                    }
                }
                out.push(Tok::Str(s));
            }
            '\'' => {
                i += 1;
                let mut sheet = String::new();
                while i < chars.len() && chars[i] != '\'' {
                    sheet.push(chars[i]);
                    i += 1;
                }
                if i < chars.len() && chars[i] == '\'' { i += 1; }
                if i < chars.len() && chars[i] == '!' {
                    i += 1;
                    let start = i;
                    while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '$' || chars[i] == ':') {
                        i += 1;
                    }
                    out.push(Tok::SheetRef(sheet, chars[start..i].iter().collect()));
                } else {
                    return Err("#NAME?".into());
                }
            }
            c if c.is_ascii_digit() => {
                let start = i;
                let mut seen_dot = false;
                while i < chars.len() {
                    let cur = chars[i];
                    if cur.is_ascii_digit() {
                        i += 1;
                    } else if cur == '.' && !seen_dot {
                        seen_dot = true;
                        i += 1;
                    } else if cur == ','
                        && !seen_dot
                        && i + 1 < chars.len()
                        && chars[i + 1].is_ascii_digit()
                        && (has_semi || !inside_paren_before(&chars, start))
                    {
                        seen_dot = true;
                        i += 1;
                    } else {
                        break;
                    }
                }
                let raw: String = chars[start..i].iter().collect();
                let num = raw.replace(',', ".").parse::<f64>().map_err(|_| "#VALUE!".to_string())?;
                out.push(Tok::Num(num));
            }
            c if c.is_alphabetic() || c == '$' || c == '_' => {
                let start = i;
                while i < chars.len()
                    && (chars[i].is_alphanumeric() || chars[i] == '$' || chars[i] == '_' || chars[i] == '.')
                {
                    i += 1;
                }
                let ident: String = chars[start..i].iter().collect();
                if i < chars.len() && chars[i] == '!' {
                    i += 1;
                    let t_start = i;
                    while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '$' || chars[i] == ':') {
                        i += 1;
                    }
                    out.push(Tok::SheetRef(ident, chars[t_start..i].iter().collect()));
                } else {
                    out.push(Tok::Ident(ident));
                }
            }
            _ => return Err("#ERROR!".into()),
        }
    }
    Ok(out)
}

fn inside_paren_before(chars: &[char], pos: usize) -> bool {
    let mut depth = 0i32;
    for &c in &chars[..pos] {
        if c == '(' { depth += 1; } else if c == ')' { depth -= 1; }
    }
    depth > 0
}

pub fn parse_a1_ref(token: &str) -> Option<ParsedCellRef> {
    let bytes = token.as_bytes();
    let mut i = 0usize;
    let col_abs = if i < bytes.len() && bytes[i] == b'$' { i += 1; true } else { false };
    let col_start = i;
    while i < bytes.len() && bytes[i].is_ascii_alphabetic() { i += 1; }
    if i == col_start { return None; }
    let col = letters_to_col(&token[col_start..i])?;
    let row_abs = if i < bytes.len() && bytes[i] == b'$' { i += 1; true } else { false };
    let row_start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() { i += 1; }
    if i == row_start || i != bytes.len() { return None; }
    let row_1 = token[row_start..i].parse::<u32>().ok()?;
    if row_1 == 0 { return None; }
    Some(ParsedCellRef { col_abs, col, row_abs, row: row_1 - 1 })
}

pub fn format_a1_ref(r: &ParsedCellRef) -> String {
    format!(
        "{}{}{}{}",
        if r.col_abs { "$" } else { "" },
        col_to_letters(r.col),
        if r.row_abs { "$" } else { "" },
        r.row + 1
    )
}

pub(crate) fn parse_ref_or_range(s: &str) -> Option<(u32, u16, u32, u16)> {
    if let Some((left, right)) = s.split_once(':') {
        let a = parse_a1_ref(left)?;
        let b = parse_a1_ref(right)?;
        Some((a.row.min(b.row), a.col.min(b.col), a.row.max(b.row), a.col.max(b.col)))
    } else {
        let a = parse_a1_ref(s)?;
        Some((a.row, a.col, a.row, a.col))
    }
}

pub fn shift_formula_refs(
    formula: &str,
    row_shift: Option<(u32, i32)>,
    col_shift: Option<(u16, i32)>,
) -> String {
    if !formula.starts_with('=') { return formula.to_string(); }
    transform_formula_refs(formula, |mut r| {
        if let Some((at, delta)) = row_shift {
            if !r.row_abs {
                if delta > 0 && r.row >= at { r.row = r.row.saturating_add(delta as u32); }
                else if delta < 0 && r.row > at { r.row = r.row.saturating_sub((-delta) as u32); }
            }
        }
        if let Some((at, delta)) = col_shift {
            if !r.col_abs {
                if delta > 0 && r.col >= at { r.col = r.col.saturating_add(delta as u16); }
                else if delta < 0 && r.col > at { r.col = r.col.saturating_sub((-delta) as u16); }
            }
        }
        r
    })
}

pub fn offset_formula_for_fill(formula: &str, d_row: i32, d_col: i32) -> String {
    if !formula.starts_with('=') { return formula.to_string(); }
    transform_formula_refs(formula, |mut r| {
        if !r.row_abs { r.row = (r.row as i64 + d_row as i64).max(0) as u32; }
        if !r.col_abs { r.col = (r.col as i64 + d_col as i64).max(0) as u16; }
        r
    })
}

fn transform_formula_refs<F: Fn(ParsedCellRef) -> ParsedCellRef>(formula: &str, f: F) -> String {
    let chars: Vec<char> = formula.chars().collect();
    let mut out = String::with_capacity(formula.len() + 8);
    let mut i = 0usize;
    let mut in_quotes = false;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '"' {
            in_quotes = !in_quotes;
            out.push(ch);
            i += 1;
            continue;
        }
        if !in_quotes && (ch == '$' || ch.is_ascii_alphabetic()) {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '$') {
                i += 1;
            }
            let seg: String = chars[start..i].iter().collect();
            let skip = i < chars.len() && (chars[i] == '(' || chars[i] == '!');
            if !skip {
                if let Some(parsed) = parse_a1_ref(&seg) {
                    out.push_str(&format_a1_ref(&f(parsed)));
                    continue;
                }
            }
            out.push_str(&seg);
        } else {
            out.push(ch);
            i += 1;
        }
    }
    out
}

pub fn extract_formula_references(formula: &str) -> Vec<FormulaRefHighlight> {
    let Some(body) = formula.strip_prefix('=') else { return Vec::new(); };
    let Ok(tokens) = tokenize(body) else { return Vec::new(); };
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < tokens.len() {
        let color_index = (out.len() % 6) as u8;
        match &tokens[i] {
            Tok::SheetRef(sheet, target) => {
                if let Some((r1, c1, r2, c2)) = parse_ref_or_range(target) {
                    out.push(FormulaRefHighlight { sheet_name: Some(sheet.clone()), r1, c1, r2, c2, color_index });
                }
            }
            Tok::Ident(ident) => {
                if let Some(a) = parse_a1_ref(ident) {
                    if i + 2 < tokens.len() && tokens[i + 1] == Tok::Colon {
                        if let Tok::Ident(b_id) = &tokens[i + 2] {
                            if let Some(b) = parse_a1_ref(b_id) {
                                out.push(FormulaRefHighlight {
                                    sheet_name: None,
                                    r1: a.row.min(b.row), c1: a.col.min(b.col),
                                    r2: a.row.max(b.row), c2: a.col.max(b.col),
                                    color_index,
                                });
                                i += 3;
                                continue;
                            }
                        }
                    }
                    out.push(FormulaRefHighlight { sheet_name: None, r1: a.row, c1: a.col, r2: a.row, c2: a.col, color_index });
                }
            }
            _ => {}
        }
        i += 1;
    }
    out
}
