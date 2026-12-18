use serde::{Deserialize, Serialize};

fn default_true() -> bool {
    true
}

fn default_notes_line_height_pct() -> u16 {
    120
}

fn default_bg_mode() -> String {
    "grey".to_string()
}

fn default_tables_font_size() -> u8 {
    11
}

pub const BG_MODES: &[(&str, &str, &str)] = &[
    ("grey", "Серый", "Grey"),
    ("black", "Чёрный", "Black"),
    ("light", "Светлый", "Light"),
];

pub const TABLES_FONT_SIZE_PRESETS: &[u8] = &[8, 9, 10, 11, 12, 13, 14, 16, 18, 20, 24, 28, 32];
pub const NOTES_FONT_SIZE_PRESETS_PX10: &[u16] = &[100, 110, 120, 125, 130, 140, 150, 160, 180, 200, 240];

pub const NOTES_FONT_PRESETS: &[(&str, &str)] = &[
    ("", "Системный"),
    ("Segoe UI", "Segoe UI"),
    ("Calibri", "Calibri"),
    ("Georgia", "Georgia"),
    ("Consolas", "Consolas"),
    ("Cascadia Mono", "Cascadia Mono"),
    ("Arial", "Arial"),
];

pub const TABLES_FONT_PRESETS: &[(&str, &str)] = &[
    ("", "Системный"),
    ("Consolas", "Consolas"),
    ("Cascadia Mono", "Cascadia Mono"),
    ("Courier New", "Courier New"),
    ("Segoe UI", "Segoe UI"),
    ("Calibri", "Calibri"),
    ("Arial", "Arial"),
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayPrefs {
    #[serde(default)]
    pub notes_font_family: String,
    #[serde(default = "default_notes_line_height_pct")]
    pub notes_line_height_pct: u16,
    #[serde(default)]
    pub notes_clean_mode: bool,
    #[serde(default = "default_bg_mode")]
    pub notes_bg_mode: String,
    #[serde(default)]
    pub notes_font_size_px10: u16,
    #[serde(default)]
    pub tables_font_family: String,
    #[serde(default = "default_true")]
    pub tables_show_grid: bool,
    #[serde(default)]
    pub tables_pure_black_bg: bool,
    #[serde(default = "default_bg_mode")]
    pub tables_bg_mode: String,
    #[serde(default = "default_true")]
    pub tables_text_overflow: bool,
    #[serde(default = "default_tables_font_size")]
    pub tables_font_size: u8,
}

impl Default for DisplayPrefs {
    fn default() -> Self {
        Self {
            notes_font_family: String::new(),
            notes_line_height_pct: default_notes_line_height_pct(),
            notes_clean_mode: false,
            notes_bg_mode: default_bg_mode(),
            notes_font_size_px10: 0,
            tables_font_family: String::new(),
            tables_show_grid: true,
            tables_pure_black_bg: false,
            tables_bg_mode: default_bg_mode(),
            tables_text_overflow: true,
            tables_font_size: default_tables_font_size(),
        }
    }
}

impl DisplayPrefs {
    pub fn effective_tables_bg_mode(&self) -> &'static str {
        if self.tables_pure_black_bg && (self.tables_bg_mode.is_empty() || self.tables_bg_mode == "grey") {
            "black"
        } else {
            normalize_bg_mode(&self.tables_bg_mode)
        }
    }

    pub fn effective_notes_bg_mode(&self) -> &'static str {
        normalize_bg_mode(&self.notes_bg_mode)
    }

    pub fn effective_notes_font_size_px(&self, legacy_px: f32) -> f32 {
        if self.notes_font_size_px10 == 0 { legacy_px } else { (self.notes_font_size_px10 as f32) / 10.0 }
    }

    pub fn notes_font_size_px(&self) -> f32 {
        self.effective_notes_font_size_px(12.5)
    }

    pub fn set_notes_font_size_px(&mut self, px: f32) {
        let val = if px.is_finite() && (6.0..=48.0).contains(&px) { px } else { 12.5 };
        self.notes_font_size_px10 = (val * 10.0).round().clamp(60.0, 480.0) as u16;
    }
}

pub fn parse_font_size_input(raw: &str) -> Option<f32> {
    let mut s = raw.trim().to_ascii_lowercase();
    for suffix in ["pt", "px", "пт", "пкс"] {
        if let Some(stripped) = s.strip_suffix(suffix) {
            s = stripped.trim().to_string();
        }
    }
    let val = s.replace(',', ".").parse::<f32>().ok()?;
    if val.is_finite() && val > 0.0 { Some(val.clamp(6.0, 48.0)) } else { None }
}

pub fn normalize_bg_mode(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "black" | "pure_black" => "black",
        "light" | "white" => "light",
        _ => "grey",
    }
}

pub fn bg_mode_label(mode: &str, en: bool) -> &'static str {
    match normalize_bg_mode(mode) {
        "black" => if en { "Black" } else { "Чёрный" },
        "light" => if en { "Light" } else { "Светлый" },
        _ => if en { "Grey" } else { "Серый" },
    }
}

pub fn clamp_notes_line_height_pct(v: i32) -> u16 {
    v.clamp(100, 180) as u16
}

pub fn normalize_font_family_key(raw: &str) -> String {
    raw.trim().to_string()
}

pub fn font_preset_label(family: &str, en: bool) -> String {
    let trimmed = family.trim();
    if trimmed.is_empty() {
        if en { "System" } else { "Системный" }.into()
    } else {
        trimmed.to_string()
    }
}

pub fn cycle_tables_font_family(current: &str) -> &'static str {
    let cur = current.trim();
    let idx = TABLES_FONT_PRESETS
        .iter()
        .position(|(k, _)| k.eq_ignore_ascii_case(cur))
        .unwrap_or(0);
    TABLES_FONT_PRESETS[(idx + 1) % TABLES_FONT_PRESETS.len()].0
}

pub fn html_to_plain_text(html: &str) -> String {
    let md = crate::html_to_md::html_to_markdown(html);
    strip_markdown_to_plain_text(&md)
}

/// Strips Markdown & lightweight inline HTML markup down to clean readable plain text
/// while keeping punctuation, numbers, sentences, and paragraph breaks intact.
pub fn strip_markdown_to_plain_text(input: &str) -> String {
    let norm = input.replace("\r\n", "\n").replace('\r', "\n");
    let mut out: Vec<String> = Vec::new();
    let mut in_fence = false;

    for raw_line in norm.lines() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            out.push(raw_line.trim_end().to_string());
            continue;
        }
        if is_md_hr_or_table_sep(trimmed) || is_reference_def(trimmed) {
            continue;
        }

        let stripped_prefix = strip_line_block_prefix(raw_line);
        let processed = if looks_like_pipe_table_row(stripped_prefix) {
            clean_pipe_table_row(stripped_prefix)
        } else {
            strip_inline_markdown(stripped_prefix)
        };
        out.push(processed.trim_end().to_string());
    }

    collapse_blank_lines(&out)
}

fn is_md_hr_or_table_sep(trimmed: &str) -> bool {
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.contains('|') {
        let no_pipes = trimmed.replace('|', "").replace(':', "").replace('-', "").replace(' ', "");
        if no_pipes.is_empty() && trimmed.contains('-') {
            return true;
        }
    }
    if trimmed.len() >= 3 {
        let non_ws: Vec<char> = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
        if non_ws.len() >= 3
            && (non_ws.iter().all(|&c| c == '-')
                || non_ws.iter().all(|&c| c == '*')
                || non_ws.iter().all(|&c| c == '_'))
        {
            return true;
        }
    }
    false
}

fn is_reference_def(trimmed: &str) -> bool {
    if !trimmed.starts_with('[') {
        return false;
    }
    if let Some(close) = trimmed.find("]:") {
        let rest = trimmed[close + 2..].trim();
        return rest.starts_with("http://") || rest.starts_with("https://") || rest.starts_with('<');
    }
    false
}

fn strip_line_block_prefix(line: &str) -> &str {
    let mut s = line.trim_start();
    // Strip nested blockquotes (> > text)
    while let Some(rest) = s.strip_prefix('>') {
        s = rest.trim_start_matches(' ');
    }
    // Strip ATX heading markers (# .. ###### )
    let hashes = s.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) {
        let after = &s[hashes..];
        if after.is_empty() || after.starts_with(' ') || after.starts_with('\t') {
            return after.trim_start();
        }
    }
    // Strip GFM task list or bullet list prefixes
    for pat in ["- [ ] ", "- [x] ", "- [X] ", "* [ ] ", "* [x] ", "* [X] "] {
        if let Some(rest) = s.strip_prefix(pat) {
            return rest.trim_start();
        }
    }
    for pat in ["- ", "* ", "+ "] {
        if let Some(rest) = s.strip_prefix(pat) {
            return rest.trim_start();
        }
    }
    s
}

fn looks_like_pipe_table_row(s: &str) -> bool {
    let t = s.trim();
    t.starts_with('|') && t.ends_with('|') && t.len() >= 2
}

fn clean_pipe_table_row(s: &str) -> String {
    let inner = s.trim().trim_start_matches('|').trim_end_matches('|');
    let cells: Vec<String> = inner
        .split('|')
        .map(|cell| strip_inline_markdown(cell.trim()))
        .filter(|c| !c.is_empty())
        .collect();
    cells.join("  ")
}

fn strip_inline_markdown(input: &str) -> String {
    // 1. Unescape common backslash-escaped markdown characters via placeholder tokens
    let mut text = strip_inline_html_tags(input);
    text = replace_md_links(&text);
    text = text.replace('`', "");

    // Strip paired bold/strike wrappers first
    for marker in ["***", "___", "**", "__", "~~"] {
        text = text.replace(marker, "");
    }
    text = strip_single_star_and_underscore(&text);
    unescape_md_punct(&text)
}

fn strip_inline_html_tags(input: &str) -> String {
    let mut s = input
        .replace("<br>", " ")
        .replace("<br/>", " ")
        .replace("<br />", " ")
        .replace("<BR>", " ");
    for tag in [
        "<u>", "</u>", "<b>", "</b>", "<strong>", "</strong>", "<em>", "</em>", "<i>", "</i>",
        "<del>", "</del>", "<s>", "</s>", "<code>", "</code>", "<sup>", "</sup>", "<sub>", "</sub>",
        "<mark>", "</mark>",
    ] {
        s = s.replace(tag, "");
    }
    s
}

fn replace_md_links(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < chars.len() {
        let is_img = chars[i] == '!' && i + 1 < chars.len() && chars[i + 1] == '[';
        if is_img || chars[i] == '[' {
            let label_start = if is_img { i + 2 } else { i + 1 };
            if let Some(close_br) = find_char(&chars, label_start, ']') {
                let label: String = chars[label_start..close_br].iter().collect();
                if close_br + 1 < chars.len() && chars[close_br + 1] == '(' {
                    if let Some(close_par) = find_char(&chars, close_br + 2, ')') {
                        out.push_str(&label);
                        i = close_par + 1;
                        continue;
                    }
                } else if close_br + 1 < chars.len() && chars[close_br + 1] == '[' {
                    if let Some(close_ref) = find_char(&chars, close_br + 2, ']') {
                        out.push_str(&label);
                        i = close_ref + 1;
                        continue;
                    }
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn find_char(chars: &[char], start: usize, target: char) -> Option<usize> {
    let mut i = start;
    while i < chars.len() {
        if chars[i] == '\\' && i + 1 < chars.len() {
            i += 2;
            continue;
        }
        if chars[i] == target {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn strip_single_star_and_underscore(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '\\' && i + 1 < chars.len() {
            out.push(ch);
            out.push(chars[i + 1]);
            i += 2;
            continue;
        }
        if ch == '*' || ch == '_' {
            let prev_alnum = i > 0 && chars[i - 1].is_alphanumeric();
            let next_space = i + 1 >= chars.len() || chars[i + 1].is_whitespace();
            // Do not touch snake_case identifiers or isolated `* ` multiplication/spaces
            if ch == '_' && prev_alnum && i + 1 < chars.len() && chars[i + 1].is_alphanumeric() {
                out.push(ch);
                i += 1;
                continue;
            }
            if !prev_alnum && !next_space {
                // Potential opening emphasis delimiter: find matching closing delimiter
                if let Some(end) = find_closing_delim(&chars, i + 1, ch) {
                    let inner: String = chars[i + 1..end].iter().collect();
                    out.push_str(&inner);
                    i = end + 1;
                    continue;
                }
            }
        }
        out.push(ch);
        i += 1;
    }
    out
}

fn find_closing_delim(chars: &[char], start: usize, delim: char) -> Option<usize> {
    for j in start..chars.len() {
        if chars[j] == '\\' {
            continue;
        }
        if chars[j] == delim && j > start && !chars[j - 1].is_whitespace() {
            let after_alnum = delim == '_' && j + 1 < chars.len() && chars[j + 1].is_alphanumeric();
            if !after_alnum {
                return Some(j);
            }
        }
    }
    None
}

fn unescape_md_punct(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(&next) = chars.peek() {
                if matches!(next, '*' | '_' | '#' | '`' | '[' | ']' | '~' | '>' | '-' | '+') {
                    out.push(next);
                    chars.next();
                    continue;
                }
            }
        }
        out.push(c);
    }
    out
}

fn collapse_blank_lines(lines: &[String]) -> String {
    let mut res = Vec::with_capacity(lines.len());
    let mut blanks = 0usize;
    for l in lines {
        if l.trim().is_empty() {
            blanks += 1;
            if blanks <= 1 && !res.is_empty() {
                res.push(String::new());
            }
        } else {
            blanks = 0;
            res.push(l.clone());
        }
    }
    while res.last().map(|s| s.is_empty()).unwrap_or(false) {
        res.pop();
    }
    res.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_markdown_preserving_punctuation_and_identifiers() {
        let md = "### 1. Привет, **мир**!\n> Цитата с *курсивом*, `кодом` и [ссылкой](https://example.com).\n- [x] Проверить snake_case_name и <u>подчёркивание</u>!\n---\n| Колонка | Значение |\n| --- | --- |\n| Заголовок | 100% |\n```rust\nlet x = 1;\n```";
        let plain = strip_markdown_to_plain_text(md);
        assert!(plain.contains("1. Привет, мир!"));
        assert!(plain.contains("Цитата с курсивом, кодом и ссылкой."));
        assert!(plain.contains("Проверить snake_case_name и подчёркивание!"));
        assert!(plain.contains("Колонка  Значение"));
        assert!(plain.contains("Заголовок  100%"));
        assert!(plain.contains("let x = 1;"));
        assert!(!plain.contains("**"));
        assert!(!plain.contains("###"));
        assert!(!plain.contains("```"));
        assert!(!plain.contains("<u>"));
    }

    #[test]
    fn cycles_tables_font_presets() {
        assert_eq!(cycle_tables_font_family(""), "Consolas");
        assert_eq!(cycle_tables_font_family("Consolas"), "Cascadia Mono");
        assert_eq!(cycle_tables_font_family("Arial"), "");
    }

    #[test]
    fn normalizes_bg_modes_and_font_sizes() {
        assert_eq!(normalize_bg_mode("black"), "black");
        assert_eq!(normalize_bg_mode("white"), "light");
        assert_eq!(normalize_bg_mode("other"), "grey");
        assert_eq!(bg_mode_label("black", false), "Чёрный");
        let mut p = DisplayPrefs::default();
        assert_eq!(p.effective_notes_font_size_px(14.5), 14.5);
        p.set_notes_font_size_px(16.0);
        assert_eq!(p.effective_notes_font_size_px(14.5), 16.0);
        assert_eq!(parse_font_size_input("14,5 px"), Some(14.5));
        assert_eq!(parse_font_size_input("18pt"), Some(18.0));
        assert_eq!(parse_font_size_input("abc"), None);
    }
}
