use crate::state::AppState;
use chrono::Local;
use slint::{ComponentHandle, ModelRc, VecModel};
use std::collections::VecDeque;
use std::rc::Rc;
use voicenote_infra::{
    local_llm_active_gpu_short_name, local_llm_active_offload_label, local_llm_server_pid,
};
use voicenote_platform::{
    build_sanitized_diagnostic_report, get_pid_ram_mb, get_process_handle_count,
    read_update_log_tail, sanitize_log_text,
};
use voicenote_ui::{DiagnosticsState, MainWindow, SlowOpUiItem};

const MAX_SLOW_OPS: usize = 30;
const SLOW_OP_THRESHOLD_MS: u64 = 100;

#[derive(Debug, Clone)]
pub struct SlowOpEntry {
    pub ts: String,
    pub op: String,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone)]
pub struct BottleneckMonitor {
    pub cpu_current_pct: f32,
    pub cpu_peak_pct: f32,
    pub ram_baseline_mb: f64,
    pub ram_current_mb: f64,
    pub ram_peak_mb: f64,
    pub handles_current: u32,
    pub handles_peak: u32,
    pub llama_pid: Option<u32>,
    pub llama_ram_mb: Option<f64>,
    pub slow_ops: VecDeque<SlowOpEntry>,
}

impl BottleneckMonitor {
    pub fn new(initial_ram_mb: f64) -> Self {
        let handles = get_process_handle_count();
        let llama_pid = local_llm_server_pid();
        let llama_ram_mb = llama_pid.and_then(get_pid_ram_mb);
        Self {
            cpu_current_pct: 0.0,
            cpu_peak_pct: 0.0,
            ram_baseline_mb: initial_ram_mb,
            ram_current_mb: initial_ram_mb,
            ram_peak_mb: initial_ram_mb,
            handles_current: handles,
            handles_peak: handles,
            llama_pid,
            llama_ram_mb,
            slow_ops: VecDeque::with_capacity(MAX_SLOW_OPS),
        }
    }

    pub fn sample_metrics(&mut self, cpu_pct: f32, ram_mb: f64) {
        self.cpu_current_pct = cpu_pct;
        if cpu_pct > self.cpu_peak_pct {
            self.cpu_peak_pct = cpu_pct;
        }
        self.ram_current_mb = ram_mb;
        if self.ram_baseline_mb <= 0.1 && ram_mb > 0.1 {
            self.ram_baseline_mb = ram_mb;
        }
        if ram_mb > self.ram_peak_mb {
            self.ram_peak_mb = ram_mb;
        }
        let handles = get_process_handle_count();
        self.handles_current = handles;
        if handles > self.handles_peak {
            self.handles_peak = handles;
        }
        self.llama_pid = local_llm_server_pid();
        self.llama_ram_mb = self.llama_pid.and_then(get_pid_ram_mb);
    }

    pub fn record_if_slow(&mut self, op: impl Into<String>, elapsed_ms: u64) {
        if elapsed_ms < SLOW_OP_THRESHOLD_MS {
            return;
        }
        let entry = SlowOpEntry {
            ts: Local::now().format("%H:%M:%S").to_string(),
            op: op.into(),
            elapsed_ms,
        };
        self.slow_ops.push_front(entry);
        while self.slow_ops.len() > MAX_SLOW_OPS {
            self.slow_ops.pop_back();
        }
    }

    pub fn ram_delta_mb(&self) -> f64 {
        self.ram_current_mb - self.ram_baseline_mb
    }

    /// 2 = green (<500), 3 = amber (500..=2000), 4 = red (>2000)
    pub fn handles_tone(&self) -> i32 {
        if self.handles_current > 2000 {
            4
        } else if self.handles_current >= 500 {
            3
        } else {
            2
        }
    }

    pub fn reset(&mut self) {
        self.cpu_peak_pct = self.cpu_current_pct;
        self.ram_baseline_mb = self.ram_current_mb;
        self.ram_peak_mb = self.ram_current_mb;
        self.handles_peak = self.handles_current;
        self.slow_ops.clear();
    }

    pub fn format_report(&self) -> String {
        let delta = self.ram_delta_mb();
        let sign = if delta >= 0.0 { "+" } else { "" };
        let offload = local_llm_active_offload_label();
        let off_sfx = if offload.is_empty() {
            String::new()
        } else {
            format!(" · {offload}")
        };
        let llama_line = match (self.llama_pid, self.llama_ram_mb) {
            (Some(pid), Some(mb)) => format!("PID {pid} · {mb:.1} MB RAM{off_sfx}"),
            (Some(pid), None) => format!("PID {pid} (RAM н/д){off_sfx}"),
            (None, _) => "Остановлен".to_string(),
        };
        let mut out = format!(
            "=== AsrQ Bottleneck Analyzer ===\n\
             CPU: {:.1}% (пик {:.1}%)\n\
             RAM: {:.1} MB (пик {:.1} MB, Δ {sign}{delta:.1} MB)\n\
             Handles: {} (пик {})\n\
             llama-server: {llama_line}\n\
             Медленные операции (>100 мс): {}\n",
            self.cpu_current_pct,
            self.cpu_peak_pct,
            self.ram_current_mb,
            self.ram_peak_mb,
            self.handles_current,
            self.handles_peak,
            self.slow_ops.len(),
        );
        for op in &self.slow_ops {
            out.push_str(&format!("  [{}] {} — {} мс\n", op.ts, op.op, op.elapsed_ms));
        }
        out
    }
}

pub fn project_diagnostics_state(state: &AppState, ui: &MainWindow) {
    let b = &state.bottleneck;
    let en = state.config.language == voicenote_core::Language::En;
    let unit = if en { "MB" } else { "МБ" };
    let peak_lbl = if en { "Peak" } else { "Пик" };
    let g = ui.global::<DiagnosticsState>();
    g.set_cpu_now_text(format!("{:.1}%", b.cpu_current_pct).into());
    g.set_cpu_peak_text(format!("{peak_lbl}: {:.1}%", b.cpu_peak_pct).into());
    g.set_ram_now_text(format!("{:.1} {unit}", b.ram_current_mb).into());
    g.set_ram_peak_text(format!("{peak_lbl}: {:.1} {unit}", b.ram_peak_mb).into());
    let delta = b.ram_delta_mb();
    let sign = if delta >= 0.0 { "+" } else { "" };
    g.set_ram_delta_text(format!("Δ {sign}{delta:.1} {unit}").into());
    g.set_handles_text(format!("{}", b.handles_current).into());
    g.set_handles_peak_text(format!("{peak_lbl}: {}", b.handles_peak).into());
    g.set_handles_tone(b.handles_tone());
    g.set_llama_running(b.llama_pid.is_some());
    let offload = local_llm_active_offload_label();
    let off_sfx = if offload.is_empty() {
        String::new()
    } else {
        format!(" · {offload}")
    };
    let llama_txt = match (b.llama_pid, b.llama_ram_mb) {
        (Some(pid), Some(mb)) => format!("PID {pid} · {mb:.1} {unit}{off_sfx}"),
        (Some(pid), None) => format!("PID {pid}{off_sfx}"),
        (None, _) => if en { "Stopped".into() } else { "Остановлен".into() },
    };
    g.set_llama_status_text(llama_txt.into());

    let items: Vec<SlowOpUiItem> = b
        .slow_ops
        .iter()
        .map(|op| SlowOpUiItem {
            ts: op.ts.clone().into(),
            op: op.op.clone().into(),
            elapsed_label: format!("{} {}", op.elapsed_ms, if en { "ms" } else { "мс" }).into(),
            is_critical: op.elapsed_ms >= 500,
        })
        .collect();
    g.set_slow_ops_count(items.len() as i32);
    g.set_slow_ops(ModelRc::from(Rc::new(VecModel::from(items))));
}

/// Builds a single unified diagnostic report combining system/RAM/CPU telemetry,
/// active Markdown/Table/Excel/STT/LLM engines, SQLite RAM cache stats, slow operations,
/// self-updater log (`update.log`), recent events, and `crash.log` (all strictly sanitized).
pub fn build_full_diagnostics_bundle(state: &AppState) -> String {
    let base = build_sanitized_diagnostic_report(
        env!("CARGO_PKG_VERSION"),
        &state.diagnostics,
        state.sync_rev,
        state.vault_manager.is_initialized(),
        state.config.webdav.e2ee_enabled,
        &state.event_log,
        &state.crash_log_tail,
    );

    let (cached_notes, cached_sheets, store_rev) = state.store.cache_stats();
    let (formula_actual, eval_ms, fell_back, eval_note) = state
        .tables
        .eval_cache
        .lock()
        .map(|c| {
            (
                format!("{:?}", c.actual_engine),
                c.last_eval_ms,
                c.fell_back_to_builtin,
                c.eval_note.clone(),
            )
        })
        .unwrap_or_else(|_| ("BuiltIn".into(), 0, false, String::new()));

    let import_status = if state.tables.last_import_engine_status.is_empty() {
        "Нет импортов в этой сессии".to_string()
    } else {
        state.tables.last_import_engine_status.clone()
    };
    let offload = local_llm_active_offload_label();
    let gpu_name = local_llm_active_gpu_short_name();
    let update_tail = read_update_log_tail(&state.platform.paths().data_root, 60);

    let engines_and_cache = format!(
        "\n--- Active Engines & Caches ---\n\
         Markdown Engine: {:?}\n\
         Table Formula Engine: configured={:?}, active={} ({} ms, fallback={})\n\
         Table Formula Note: {}\n\
         Excel Import Engine: {:?} | Last import: {}\n\
         Table View Scale: zoom={}% | text_scale={}%\n\
         SQLite RAM Cache: notes={}, sheets={}, rev=#{}\n\
         STT Mode: {:?} (preferred_offline={})\n\
         Local LLM: mode={:?}, provider={:?}, gpu_pref={:?}, model={}, offload={}, gpu={}\n\n\
         {}\n\
         --- update.log Tail (Sanitized) ---\n\
         {}\n",
        state.config.engines.markdown_preview,
        state.config.engines.table_formula,
        formula_actual,
        eval_ms,
        fell_back,
        eval_note,
        state.config.engines.excel_import,
        import_status,
        state.tables.zoom_pct,
        state.tables.text_scale_pct,
        cached_notes,
        cached_sheets,
        store_rev,
        state.config.audio.offline_mode,
        state.config.audio.preferred_offline_model_id,
        state.config.local_llm.usage_mode,
        state.config.local_llm.provider,
        state.config.local_llm.gpu_backend,
        state.config.local_llm.active_model_id,
        if offload.is_empty() { "-" } else { &offload },
        if gpu_name.is_empty() { "-" } else { &gpu_name },
        state.bottleneck.format_report(),
        sanitize_log_text(&update_tail),
    );

    format!("{base}{}", sanitize_log_text(&engines_and_cache))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bottleneck_report_records_slow_ops_and_formats() {
        let mut m = BottleneckMonitor::new(42.0);
        m.record_if_slow("fast_op", 15);
        assert!(m.slow_ops.is_empty());
        m.record_if_slow("excel_import_20_sheets", 240);
        assert_eq!(m.slow_ops.len(), 1);
        let text = m.format_report();
        assert!(text.contains("excel_import_20_sheets"));
        assert!(text.contains("240 мс"));
    }
}
