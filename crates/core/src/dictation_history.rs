use crate::models::generate_joplin_id;
use serde::{Deserialize, Serialize};

const MS_PER_DAY: i64 = 86_400_000;

/// Single transient dictation entry copied to the clipboard without polluting notes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardDictationEntry {
    pub id: String,
    pub text: String,
    #[serde(default)]
    pub verbatim_text: String,
    pub created_at_ms: i64,
    #[serde(default)]
    pub duration_secs: u32,
    #[serde(default)]
    pub engine_label: String,
    #[serde(default)]
    pub auto_pasted: bool,
}

impl ClipboardDictationEntry {
    pub fn new(
        text: impl Into<String>,
        verbatim_text: impl Into<String>,
        created_at_ms: i64,
        duration_secs: u32,
        engine_label: impl Into<String>,
        auto_pasted: bool,
    ) -> Self {
        Self {
            id: generate_joplin_id(),
            text: text.into(),
            verbatim_text: verbatim_text.into(),
            created_at_ms,
            duration_secs,
            engine_label: engine_label.into(),
            auto_pasted,
        }
    }
}

/// Inserts a new clipboard dictation entry at the front (newest first) and prunes expired items.
/// `retention_days == 0` disables age-based pruning (infinite retention).
pub fn push_and_prune_dictation_history(
    entries: &mut Vec<ClipboardDictationEntry>,
    entry: ClipboardDictationEntry,
    retention_days: u32,
    now_ms: i64,
) {
    entries.insert(0, entry);
    prune_dictation_history(entries, retention_days, now_ms);
}

/// Removes entries older than `retention_days` (when `retention_days > 0`).
/// Keeps all entries when `retention_days == 0` (infinite retention).
pub fn prune_dictation_history(
    entries: &mut Vec<ClipboardDictationEntry>,
    retention_days: u32,
    now_ms: i64,
) {
    if retention_days == 0 {
        return;
    }
    let max_age_ms = i64::from(retention_days.max(7)).saturating_mul(MS_PER_DAY);
    entries.retain(|item| now_ms.saturating_sub(item.created_at_ms) <= max_age_ms);
}

pub fn format_retention_label(retention_days: u32, en: bool) -> String {
    match retention_days {
        0 => if en { "∞ Forever".into() } else { "∞ Бессрочно".into() },
        365 => if en { "1 year".into() } else { "1 год".into() },
        d => if en { format!("{d} d") } else { format!("{d} дн.") },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prunes_by_retention_days_and_keeps_forever_when_zero() {
        let now = 100 * MS_PER_DAY;
        let fresh = ClipboardDictationEntry::new("fresh", "", now - 2 * MS_PER_DAY, 3, "Gemini", false);
        let old = ClipboardDictationEntry::new("old", "", now - 10 * MS_PER_DAY, 4, "Gemini", true);

        let mut list = vec![fresh.clone(), old.clone()];
        prune_dictation_history(&mut list, 7, now);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].text, "fresh");

        let mut inf_list = vec![fresh, old];
        prune_dictation_history(&mut inf_list, 0, now);
        assert_eq!(inf_list.len(), 2);
    }
}
