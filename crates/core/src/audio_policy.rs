use crate::config::AudioPolicyConfig;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordingEvaluation {
    DiscardAccidentalPress,
    DiscardSilentRecording,
    ReachedDurationLimit,
    Valid,
}

/// Evaluates whether a captured recording should be kept, discarded, or capped.
pub fn evaluate_recording_duration(
    duration_ms: u64,
    peak_rms: f32,
    policy: &AudioPolicyConfig,
) -> RecordingEvaluation {
    if duration_ms < u64::from(policy.min_press_ms) {
        return RecordingEvaluation::DiscardAccidentalPress;
    }
    if peak_rms < 0.008 {
        return RecordingEvaluation::DiscardSilentRecording;
    }
    let limit_ms = u64::from(policy.max_duration_minutes) * 60_000;
    if duration_ms >= limit_ms {
        return RecordingEvaluation::ReachedDurationLimit;
    }
    RecordingEvaluation::Valid
}

/// Computes normalized RMS amplitude in range `[0.0, 1.0]` from signed 16-bit PCM samples.
pub fn detect_silence_rms(pcm_i16: &[i16]) -> f32 {
    if pcm_i16.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = pcm_i16
        .iter()
        .map(|&s| {
            let v = f64::from(s) / f64::from(i16::MAX);
            v * v
        })
        .sum();
    (sum_sq / pcm_i16.len() as f64).sqrt() as f32
}

/// Removes trailing stop codeword (e.g. "стоп запись") case-insensitively along with trailing punctuation.
pub fn strip_codeword_suffix(transcript: &str, codeword: &str) -> (String, bool) {
    let needle = codeword.trim().to_lowercase();
    if needle.is_empty() {
        return (transcript.to_string(), false);
    }

    let trimmed_end = transcript.trim_end_matches(|c: char| {
        c.is_whitespace() || matches!(c, '.' | '!' | '?' | ',' | ';' | ':')
    });

    if trimmed_end.to_lowercase().ends_with(&needle) {
        let cut_chars = needle.chars().count();
        let total_chars = trimmed_end.chars().count();
        let kept: String = trimmed_end
            .chars()
            .take(total_chars.saturating_sub(cut_chars))
            .collect();
        let cleaned = kept
            .trim_end_matches(|c: char| c.is_whitespace() || matches!(c, ',' | '-' | '—' | ':'))
            .to_string();
        return (cleaned, true);
    }

    (transcript.to_string(), false)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamingSessionMeta {
    pub session_id: String,
    pub target_folder_id: String,
    pub started_at_ms: i64,
    pub chunk_files: Vec<String>,
    pub finalized: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_russian_codeword_from_transcript_end() {
        let (clean, matched) = strip_codeword_suffix("Купить кофе и хлеб, стоп запись.", "стоп запись");
        assert!(matched);
        assert_eq!(clean, "Купить кофе и хлеб");
    }

    #[test]
    fn discards_short_accidental_press() {
        let policy = AudioPolicyConfig::default();
        assert_eq!(
            evaluate_recording_duration(450, 0.4, &policy),
            RecordingEvaluation::DiscardAccidentalPress
        );
    }
}
