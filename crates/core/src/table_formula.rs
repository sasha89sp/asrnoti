use std::collections::{HashMap, HashSet};

use crate::table_formula_lexer::{parse_a1_ref, parse_ref_or_range, tokenize, Tok};
use crate::table_models::Sheet;
use crate::table_ops::{format_evaluated_display, parse_localized_number};
use crate::table_types_extra::EvaluatedCell;

#[derive(Debug, Clone, PartialEq)]
enum Val {
    Num(f64),
    Text(String),
    Bool(bool),
    Empty,
    Err(String),
    Unsupported,
}

impl Val {
    fn as_num(&self) -> Option<f64> {
        match self {
            Val::Num(n) => Some(*n),
            Val::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
            Val::Text(s) => parse_localized_number(s),
            Val::Empty => Some(0.0),
            Val::Err(_) | Val::Unsupported => None,
        }
    }

    fn as_str(&self) -> String {
        match self {
            Val::Num(n) => {
                if (n - n.round()).abs() < 1e-9 {
                    format!("{}", n.round() as i64)
                } else {
                    format!("{:.6}", n).trim_end_matches('0').trim_end_matches('.').to_string()
                }
            }
            Val::Text(s) => s.clone(),
            Val::Bool(b) => if *b { "ИСТИНА" } else { "ЛОЖЬ" }.to_string(),
            Val::Empty | Val::Unsupported => String::new(),
            Val::Err(e) => e.clone(),
        }
    }

    fn as_bool(&self) -> bool {
        match self {
            Val::Bool(b) => *b,
            Val::Num(n) => n.abs() > 1e-12,
            Val::Text(s) => !s.is_empty() && !s.eq_ignore_ascii_case("false") && s != "0",
            Val::Empty | Val::Err(_) | Val::Unsupported => false,
        }
    }
}

struct EvalContext<'a> {
    sheets: &'a [Sheet],
    cache: HashMap<(usize, u32, u16), Val>,
    visiting: HashSet<(usize, u32, u16)>,
}

impl<'a> EvalContext<'a> {
    fn find_sheet_idx(&self, name: &str) -> Option<usize> {
        let low = name.to_lowercase();
        self.sheets.iter().position(|s| s.deleted_at.is_none() && s.name.to_lowercase() == low)
    }

    fn eval_cell(&mut self, sheet_idx: usize, row: u32, col: u16) -> Val {
        let key = (sheet_idx, row, col);
        if let Some(v) = self.cache.get(&key) {
            return v.clone();
        }
        if !self.visiting.insert(key) {
            return Val::Err("#CYCLE!".into());
        }
        let val = match self.sheets.get(sheet_idx).and_then(|s| s.get_cell(row, col)) {
            None => Val::Empty,
            Some(cell) => {
                let raw = cell.raw.trim();
                if raw.is_empty() {
                    Val::Empty
                } else if let Some(formula) = raw.strip_prefix('=') {
                    let computed = self.eval_formula(sheet_idx, formula);
                    if computed == Val::Unsupported {
                        if let Some(n) = cell.cached_num {
                            Val::Num(n)
                        } else if let Some(cv) = &cell.cached_value {
                            parse_localized_number(cv).map(Val::Num).unwrap_or_else(|| Val::Text(cv.clone()))
                        } else {
                            Val::Unsupported
                        }
                    } else {
                        computed
                    }
                } else if raw.eq_ignore_ascii_case("true") || raw == "☑" {
                    Val::Bool(true)
                } else if raw.eq_ignore_ascii_case("false") || raw == "☐" {
                    Val::Bool(false)
                } else if let Some(n) = parse_localized_number(raw) {
                    Val::Num(n)
                } else {
                    Val::Text(cell.raw.clone())
                }
            }
        };
        self.visiting.remove(&key);
        self.cache.insert(key, val.clone());
        val
    }

    fn eval_formula(&mut self, sheet_idx: usize, formula: &str) -> Val {
        let Ok(tokens) = tokenize(formula) else { return Val::Err("#SYNTAX!".into()); };
        if tokens.is_empty() { return Val::Empty; }
        let mut parser = Parser { tokens: &tokens, pos: 0, sheet_idx, ctx: self };
        parser.parse_comparison()
    }
}

enum ArgItem {
    Single(Val),
    Range(usize, u32, u16, u32, u16),
}

struct Parser<'a, 'b> {
    tokens: &'a [Tok],
    pos: usize,
    sheet_idx: usize,
    ctx: &'b mut EvalContext<'a>,
}

impl<'a, 'b> Parser<'a, 'b> {
    fn peek(&self) -> Option<&Tok> { self.tokens.get(self.pos) }

    fn parse_comparison(&mut self) -> Val {
        let left = self.parse_add();
        let Some(op) = self.peek().cloned() else { return left; };
        match op {
            Tok::Eq | Tok::Ne | Tok::Lt | Tok::Le | Tok::Gt | Tok::Ge => {
                self.pos += 1;
                let right = self.parse_add();
                compare_vals(&left, &right, &op)
            }
            _ => left,
        }
    }

    fn parse_add(&mut self) -> Val {
        let mut left = self.parse_mul();
        while let Some(op @ (Tok::Plus | Tok::Minus)) = self.peek().cloned() {
            self.pos += 1;
            let right = self.parse_mul();
            left = match (left, right) {
                (Val::Unsupported, _) | (_, Val::Unsupported) => Val::Unsupported,
                (Val::Err(e), _) | (_, Val::Err(e)) => Val::Err(e),
                (l, r) => match (l.as_num(), r.as_num()) {
                    (Some(a), Some(b)) => Val::Num(if op == Tok::Plus { a + b } else { a - b }),
                    _ => Val::Err("#VALUE!".into()),
                },
            };
        }
        left
    }

    fn parse_mul(&mut self) -> Val {
        let mut left = self.parse_unary();
        while let Some(op @ (Tok::Star | Tok::Slash)) = self.peek().cloned() {
            self.pos += 1;
            let right = self.parse_unary();
            left = match (left, right) {
                (Val::Unsupported, _) | (_, Val::Unsupported) => Val::Unsupported,
                (Val::Err(e), _) | (_, Val::Err(e)) => Val::Err(e),
                (l, r) => match (l.as_num(), r.as_num()) {
                    (Some(a), Some(b)) => {
                        if op == Tok::Star { Val::Num(a * b) }
                        else if b.abs() < 1e-12 { Val::Err("#DIV/0!".into()) }
                        else { Val::Num(a / b) }
                    }
                    _ => Val::Err("#VALUE!".into()),
                },
            };
        }
        left
    }

    fn parse_unary(&mut self) -> Val {
        if self.peek() == Some(&Tok::Minus) {
            self.pos += 1;
            let v = self.parse_unary();
            return v.as_num().map(|n| Val::Num(-n)).unwrap_or(v);
        }
        if self.peek() == Some(&Tok::Plus) {
            self.pos += 1;
            return self.parse_unary();
        }
        self.parse_primary()
    }

    fn parse_primary(&mut self) -> Val {
        let Some(tok) = self.peek().cloned() else { return Val::Empty; };
        match tok {
            Tok::Num(n) => { self.pos += 1; Val::Num(n) }
            Tok::Str(s) => { self.pos += 1; Val::Text(s) }
            Tok::LParen => {
                self.pos += 1;
                let v = self.parse_comparison();
                if self.peek() == Some(&Tok::RParen) { self.pos += 1; }
                v
            }
            Tok::SheetRef(sheet_name, target) => {
                self.pos += 1;
                let Some(idx) = self.ctx.find_sheet_idx(&sheet_name) else { return Val::Err("#REF!".into()); };
                parse_a1_ref(&target)
                    .map(|r| self.ctx.eval_cell(idx, r.row, r.col))
                    .unwrap_or_else(|| Val::Err("#REF!".into()))
            }
            Tok::Ident(ident) => {
                self.pos += 1;
                if self.peek() == Some(&Tok::LParen) {
                    self.pos += 1;
                    return self.eval_function(&ident);
                }
                let up = ident.to_uppercase();
                if up == "TRUE" || up == "ИСТИНА" { return Val::Bool(true); }
                if up == "FALSE" || up == "ЛОЖЬ" { return Val::Bool(false); }
                parse_a1_ref(&ident)
                    .map(|r| self.ctx.eval_cell(self.sheet_idx, r.row, r.col))
                    .unwrap_or_else(|| Val::Err("#NAME?".into()))
            }
            _ => { self.pos += 1; Val::Err("#SYNTAX!".into()) }
        }
    }

    fn parse_func_args(&mut self) -> Vec<ArgItem> {
        let mut args = Vec::new();
        while let Some(t) = self.peek() {
            if *t == Tok::RParen { self.pos += 1; break; }
            if let Some(range) = self.try_parse_range_arg() {
                args.push(range);
            } else {
                args.push(ArgItem::Single(self.parse_comparison()));
            }
            if matches!(self.peek(), Some(Tok::Semi | Tok::Comma)) { self.pos += 1; }
        }
        args
    }

    fn try_parse_range_arg(&mut self) -> Option<ArgItem> {
        match self.peek()?.clone() {
            Tok::SheetRef(sheet_name, target) if target.contains(':') => {
                let (r1, c1, r2, c2) = parse_ref_or_range(&target)?;
                self.pos += 1;
                let idx = self.ctx.find_sheet_idx(&sheet_name)?;
                Some(ArgItem::Range(idx, r1, c1, r2, c2))
            }
            Tok::Ident(a_id) if self.tokens.get(self.pos + 1) == Some(&Tok::Colon) => {
                let Tok::Ident(b_id) = self.tokens.get(self.pos + 2)? else { return None; };
                let a = parse_a1_ref(&a_id)?;
                let b = parse_a1_ref(b_id)?;
                self.pos += 3;
                Some(ArgItem::Range(self.sheet_idx, a.row.min(b.row), a.col.min(b.col), a.row.max(b.row), a.col.max(b.col)))
            }
            _ => None,
        }
    }

    fn collect_nums(&mut self, args: &[ArgItem]) -> Result<Vec<f64>, Val> {
        let mut nums = Vec::new();
        for arg in args {
            match *arg {
                ArgItem::Single(ref v) => match v {
                    Val::Unsupported => return Err(Val::Unsupported),
                    Val::Err(e) => return Err(Val::Err(e.clone())),
                    Val::Empty => {}
                    _ => if let Some(n) = v.as_num() { nums.push(n); }
                },
                ArgItem::Range(s_idx, r1, c1, r2, c2) => {
                    let Some(sheet) = self.ctx.sheets.get(s_idx) else { continue; };
                    let keys: Vec<(u32, u16)> = sheet.cells.range(r1..=r2)
                        .flat_map(|(&r, cols)| cols.range(c1..=c2).map(move |(&c, _)| (r, c)))
                        .collect();
                    for (r, c) in keys {
                        match self.ctx.eval_cell(s_idx, r, c) {
                            Val::Err(e) => return Err(Val::Err(e)),
                            Val::Num(n) => nums.push(n),
                            Val::Text(ref s) => if let Some(n) = parse_localized_number(s) { nums.push(n); },
                            _ => {}
                        }
                    }
                }
            }
        }
        Ok(nums)
    }

    fn eval_function(&mut self, name: &str) -> Val {
        let args = self.parse_func_args();
        let canonical = match name.to_uppercase().as_str() {
            "SUM" | "СУММ" => "SUM",
            "AVG" | "AVERAGE" | "СРЗНАЧ" => "AVG",
            "MIN" | "МИН" => "MIN",
            "MAX" | "МАКС" => "MAX",
            "COUNT" | "СЧЁТ" | "СЧЕТ" => "COUNT",
            "SUMIF" | "СУММЕСЛИ" => "SUMIF",
            "IF" | "ЕСЛИ" => "IF",
            "ROUND" | "ОКРУГЛ" => "ROUND",
            _ => return Val::Unsupported,
        };
        match canonical {
            "SUM" => self.collect_nums(&args).map(|n| Val::Num(n.into_iter().sum())).unwrap_or_else(|e| e),
            "AVG" => self.collect_nums(&args).map(|n| Val::Num(if n.is_empty() { 0.0 } else { n.iter().sum::<f64>() / n.len() as f64 })).unwrap_or_else(|e| e),
            "MIN" => self.collect_nums(&args).map(|n| Val::Num(n.into_iter().reduce(f64::min).unwrap_or(0.0))).unwrap_or_else(|e| e),
            "MAX" => self.collect_nums(&args).map(|n| Val::Num(n.into_iter().reduce(f64::max).unwrap_or(0.0))).unwrap_or_else(|e| e),
            "COUNT" => self.collect_nums(&args).map(|n| Val::Num(n.len() as f64)).unwrap_or_else(|e| e),
            "IF" => {
                let cond = matches!(args.first(), Some(ArgItem::Single(v)) if v.as_bool());
                let idx = if cond { 1 } else { 2 };
                match args.get(idx) { Some(ArgItem::Single(v)) => v.clone(), _ => Val::Empty }
            }
            "ROUND" => {
                let n = match args.first() { Some(ArgItem::Single(v)) => v.as_num().unwrap_or(0.0), _ => 0.0 };
                let d = match args.get(1) { Some(ArgItem::Single(v)) => v.as_num().unwrap_or(0.0) as i32, _ => 0 };
                let factor = 10_f64.powi(d.clamp(-6, 9));
                Val::Num((n * factor).round() / factor)
            }
            "SUMIF" => self.eval_sumif(&args),
            _ => Val::Unsupported,
        }
    }

    fn eval_sumif(&mut self, args: &[ArgItem]) -> Val {
        let Some(&ArgItem::Range(c_s, cr1, cc1, cr2, cc2)) = args.first() else { return Val::Err("#VALUE!".into()); };
        let Some(ArgItem::Single(v)) = args.get(1) else { return Val::Err("#VALUE!".into()); };
        let criteria = v.as_str();
        let (s_s, sr1, sc1) = match args.get(2) {
            Some(&ArgItem::Range(ss, r1, c1, _, _)) => (ss, r1, c1),
            _ => (c_s, cr1, cc1),
        };
        let mut total = 0.0;
        for dr in 0..=cr2.saturating_sub(cr1) {
            for dc in 0..=cc2.saturating_sub(cc1) {
                if matches_criteria(&self.ctx.eval_cell(c_s, cr1 + dr, cc1 + dc), &criteria) {
                    if let Some(n) = self.ctx.eval_cell(s_s, sr1 + dr, sc1 + dc).as_num() { total += n; }
                }
            }
        }
        Val::Num(total)
    }
}

fn compare_vals(l: &Val, r: &Val, op: &Tok) -> Val {
    let res = if let (Some(a), Some(b)) = (l.as_num(), r.as_num()) {
        match op {
            Tok::Eq => (a - b).abs() < 1e-9,
            Tok::Ne => (a - b).abs() >= 1e-9,
            Tok::Lt => a < b,
            Tok::Le => a <= b,
            Tok::Gt => a > b,
            Tok::Ge => a >= b,
            _ => false,
        }
    } else {
        let (a, b) = (l.as_str().to_lowercase(), r.as_str().to_lowercase());
        match op {
            Tok::Eq => a == b,
            Tok::Ne => a != b,
            Tok::Lt => a < b,
            Tok::Le => a <= b,
            Tok::Gt => a > b,
            Tok::Ge => a >= b,
            _ => false,
        }
    };
    Val::Bool(res)
}

fn matches_criteria(val: &Val, criteria: &str) -> bool {
    let trimmed = criteria.trim();
    for (prefix, op) in [(">=", Tok::Ge), ("<=", Tok::Le), ("<>", Tok::Ne), ("!=", Tok::Ne), (">", Tok::Gt), ("<", Tok::Lt), ("=", Tok::Eq)] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            let rhs = parse_localized_number(rest).map(Val::Num).unwrap_or_else(|| Val::Text(rest.trim().to_string()));
            return compare_vals(val, &rhs, &op).as_bool();
        }
    }
    val.as_str().trim().eq_ignore_ascii_case(trimmed)
}

pub fn evaluate_sheet(sheets: &[Sheet], active_sheet_id: &str) -> HashMap<(u32, u16), EvaluatedCell> {
    let Some(active_idx) = sheets.iter().position(|s| s.id == active_sheet_id) else {
        return HashMap::new();
    };
    let mut ctx = EvalContext { sheets, cache: HashMap::new(), visiting: HashSet::new() };
    let mut out = HashMap::new();
    let sheet = &sheets[active_idx];
    for (&r, cols) in &sheet.cells {
        for (&c, cell) in cols {
            let is_formula = cell.raw.trim_start().starts_with('=');
            let val = ctx.eval_cell(active_idx, r, c);
            let mut eval = match val {
                Val::Unsupported => EvaluatedCell {
                    display: cell.cached_value.clone().unwrap_or_else(|| cell.raw.clone()),
                    numeric: cell.cached_num,
                    is_error: false,
                    is_negative: cell.cached_num.map(|n| n < 0.0).unwrap_or(false),
                    is_formula,
                    is_cached_excel: true,
                    error_hint: Some("Формула Excel (кэш)".into()),
                },
                Val::Err(e) => EvaluatedCell {
                    display: e.clone(), numeric: None, is_error: true, is_negative: false,
                    is_formula, is_cached_excel: false, error_hint: Some(e),
                },
                Val::Num(n) => {
                    let clean = if n.is_infinite() || n.is_nan() { 0.0 } else { n };
                    EvaluatedCell {
                        display: String::new(), numeric: Some(clean), is_error: false,
                        is_negative: clean < 0.0, is_formula,
                        is_cached_excel: cell.is_cached_excel_formula,
                        error_hint: cell.is_cached_excel_formula.then(|| "Формула Excel (кэш)".into()),
                    }
                }
                Val::Bool(b) => EvaluatedCell {
                    display: if b { "ИСТИНА" } else { "ЛОЖЬ" }.into(), numeric: None, is_error: false,
                    is_negative: false, is_formula, is_cached_excel: cell.is_cached_excel_formula, error_hint: None,
                },
                Val::Text(s) => EvaluatedCell {
                    display: s, numeric: None, is_error: false, is_negative: false, is_formula,
                    is_cached_excel: cell.is_cached_excel_formula,
                    error_hint: cell.is_cached_excel_formula.then(|| "Формула Excel (кэш)".into()),
                },
                Val::Empty => EvaluatedCell::default(),
            };
            if !eval.is_error {
                eval.display = format_evaluated_display(&eval, &cell.raw, &cell.style);
            }
            out.insert((r, c), eval);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::table_formula_lexer::shift_formula_refs;
    use crate::table_models::TableCell;

    #[test]
    fn evaluates_russian_aliases_and_cross_sheet_refs() {
        let mut s1 = Sheet::new("s1", "w1", "Ноябрь", 0, "2026-01-01T00:00:00Z");
        s1.set_cell(0, 0, TableCell::with_raw("Категория"));
        s1.set_cell(0, 1, TableCell::with_raw("Сумма"));
        s1.set_cell(1, 0, TableCell::with_raw("Еда"));
        s1.set_cell(1, 1, TableCell::with_raw("1250,50"));
        s1.set_cell(2, 0, TableCell::with_raw("Транспорт"));
        s1.set_cell(2, 1, TableCell::with_raw("500"));
        s1.set_cell(3, 0, TableCell::with_raw("Еда"));
        s1.set_cell(3, 1, TableCell::with_raw("249,50"));
        s1.set_cell(4, 1, TableCell::with_raw("=СУММ(B2:B4)"));
        s1.set_cell(5, 1, TableCell::with_raw("=СУММЕСЛИ(A2:A4;\"Еда\";B2:B4)"));
        s1.set_cell(6, 1, TableCell::with_raw("=ЕСЛИ(B5>1500;ОКРУГЛ(B5*0,1;2);0)"));
        let mut s2 = Sheet::new("s2", "w1", "Декабрь", 1, "2026-01-01T00:00:00Z");
        s2.set_cell(0, 0, TableCell::with_raw("=Ноябрь!B5+100"));
        let sheets = vec![s1, s2];
        let e1 = evaluate_sheet(&sheets, "s1");
        assert_eq!(e1.get(&(4, 1)).and_then(|c| c.numeric), Some(2000.0));
        assert_eq!(e1.get(&(5, 1)).and_then(|c| c.numeric), Some(1500.0));
        assert_eq!(e1.get(&(6, 1)).and_then(|c| c.numeric), Some(200.0));
        assert_eq!(evaluate_sheet(&sheets, "s2").get(&(0, 0)).and_then(|c| c.numeric), Some(2100.0));
    }

    #[test]
    fn preserves_absolute_refs_on_shift() {
        assert_eq!(shift_formula_refs("=$B$1+B2+$C3+D$4", Some((1, 5)), None), "=$B$1+B7+$C8+D$4");
    }
}
