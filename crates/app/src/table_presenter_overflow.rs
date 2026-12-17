use voicenote_ui::TableCellUiItem;

/// Expands horizontal rendering width (`overflow_w_px`) of left-aligned, non-wrapped text
/// cells into consecutive empty, unformatted, unselected right-hand cells (LibreOffice Calc / Excel style),
/// marking covered cells with `overflow_covered = true` so their backgrounds don't clip the overflowing text.
pub fn apply_horizontal_overflow(items: &mut [TableCellUiItem], text_overflow_enabled: bool) {
    let n = items.len();
    for item in items.iter_mut() {
        item.overflow_w_px = item.width_px;
        item.overflow_covered = false;
    }
    if !text_overflow_enabled {
        return;
    }

    for ci in 0..n {
        let cell = &items[ci];
        if cell.overflow_covered
            || cell.width_px <= 0
            || cell.is_checkbox
            || cell.wrap
            || cell.is_merge_continuation
            || cell.display.is_empty()
            || cell.align != "left"
        {
            continue;
        }
        let first_line_chars = cell
            .display
            .as_str()
            .lines()
            .next()
            .map(|l| l.chars().count())
            .unwrap_or(0);
        let fs = (cell.font_size_px.max(9)) as f32;
        let est_px = (first_line_chars as f32 * fs * 0.62 + 16.0).ceil() as i32;
        if est_px <= cell.width_px {
            continue;
        }

        let base_w = cell.width_px;
        let mut extra_w = 0i32;
        let mut covered_end = ci;
        for k in (ci + 1)..n {
            let next = &items[k];
            if next.width_px <= 0
                || !next.display.is_empty()
                || next.is_checkbox
                || next.has_bg
                || next.is_in_range
                || next.is_active
                || next.has_ref_highlight
                || next.border_mode != "none"
            {
                break;
            }
            extra_w += next.width_px;
            covered_end = k;
            if base_w + extra_w >= est_px {
                break;
            }
        }
        if extra_w > 0 {
            items[ci].overflow_w_px = base_w + extra_w;
            for k in (ci + 1)..=covered_end {
                items[k].overflow_covered = true;
            }
        }
    }
}
