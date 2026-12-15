use crate::{AppPaths, HotkeyStatus, TargetOs};
use chrono::Utc;
use std::fs;
use std::path::Path;
use std::sync::Mutex;
use std::time::Instant;

/// Live runtime process diagnostics displayed in the «Диагностика» settings tab.
#[derive(Debug, Clone)]
pub struct ProcessDiagnostics {
    pub os_label: String,
    pub ram_mb: f64,
    pub cpu_pct: f32,
    pub uptime_secs: u64,
    pub data_dir_writable: bool,
    pub note_count: usize,
    pub notebook_count: usize,
    pub hotkey_summary: String,
    pub error_count: usize,
}

/// Scrubs credentials, API keys, Basic/Bearer tokens, Recovery Keys, and URL passwords from logs.
pub fn sanitize_log_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for line in input.lines() {
        let mut clean = line.to_string();
        for marker in [
            "AIza",
            "VN26-",
            "x-goog-api-key",
            "Authorization:",
            "Basic ",
            "Bearer ",
            "password=",
            "passwd=",
            "ghp_",
            "github_pat_",
            "gho_",
            "ghu_",
            "ghs_",
            "x-access-token",
        ] {
            if let Some(pos) = clean.find(marker) {
                let prefix = &clean[..pos];
                clean = format!("{prefix}[REDACTED]");
            }
        }
        // Scrub user:pass@host inside URLs
        if let Some(scheme_end) = clean.find("://") {
            let after_scheme = &clean[scheme_end + 3..];
            if let Some(at_pos) = after_scheme.find('@') {
                if after_scheme[..at_pos].contains(':') {
                    let head = &clean[..scheme_end + 3];
                    let tail = &after_scheme[at_pos + 1..];
                    clean = format!("{head}[REDACTED]@{tail}");
                }
            }
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&clean);
    }
    out
}

/// Returns current process resident memory usage (RSS / Working Set) in MiB.
pub fn current_process_ram_mb() -> f64 {
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::System::ProcessStatus::{
            K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
        };
        use windows_sys::Win32::System::Threading::GetCurrentProcess;

        let mut counters: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
        counters.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        let ok = unsafe {
            K32GetProcessMemoryInfo(
                GetCurrentProcess(),
                &mut counters,
                counters.cb,
            )
        };
        if ok != 0 {
            return counters.WorkingSetSize as f64 / (1024.0 * 1024.0);
        }
        return 0.0;
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        if let Ok(statm) = fs::read_to_string("/proc/self/statm") {
            let parts: Vec<&str> = statm.split_whitespace().collect();
            if let Some(rss_pages) = parts.get(1).and_then(|v| v.parse::<u64>().ok()) {
                return (rss_pages * 4096) as f64 / (1024.0 * 1024.0);
            }
        }
        0.0
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "android")))]
    {
        0.0
    }
}

/// Returns current open OS handle / file-descriptor count for this process.
pub fn get_process_handle_count() -> u32 {
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessHandleCount};
        let mut count: u32 = 0;
        let ok = unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut count) };
        if ok != 0 { count } else { 0 }
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        fs::read_dir("/proc/self/fd")
            .map(|rd| rd.count() as u32)
            .unwrap_or(0)
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "android")))]
    {
        0
    }
}

/// Returns resident memory usage (Working Set / RSS) in MiB for an arbitrary child process PID.
pub fn get_pid_ram_mb(pid: u32) -> Option<f64> {
    if pid == 0 {
        return None;
    }
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::ProcessStatus::{
            K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
        };
        use windows_sys::Win32::System::Threading::{
            OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return None;
        }
        let mut counters: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
        counters.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        let ok = unsafe { K32GetProcessMemoryInfo(handle, &mut counters, counters.cb) };
        unsafe {
            CloseHandle(handle);
        }
        if ok != 0 {
            Some(counters.WorkingSetSize as f64 / (1024.0 * 1024.0))
        } else {
            None
        }
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        let statm = fs::read_to_string(format!("/proc/{pid}/statm")).ok()?;
        let parts: Vec<&str> = statm.split_whitespace().collect();
        let rss_pages = parts.get(1)?.parse::<u64>().ok()?;
        Some((rss_pages * 4096) as f64 / (1024.0 * 1024.0))
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "android")))]
    {
        let _ = pid;
        None
    }
}

static PREV_CPU_SAMPLE: Mutex<Option<(Instant, u64)>> = Mutex::new(None);

/// Measures current process CPU usage (%) across Windows (`GetProcessTimes`) and Linux/Android (`/proc/self/stat`).
pub fn current_process_cpu_pct() -> f32 {
    let now = Instant::now();
    let total_cpu_100ns = sample_process_cpu_100ns();
    let Ok(mut guard) = PREV_CPU_SAMPLE.lock() else {
        return 0.0;
    };
    let pct = match *guard {
        Some((prev_t, prev_cpu)) => {
            let wall_100ns = now.duration_since(prev_t).as_nanos() / 100;
            if wall_100ns > 10_000 {
                let delta_cpu = total_cpu_100ns.saturating_sub(prev_cpu);
                let raw = (delta_cpu as f64 / wall_100ns as f64) * 100.0;
                (raw as f32).clamp(0.0, 100.0)
            } else {
                0.0
            }
        }
        None => 0.0,
    };
    *guard = Some((now, total_cpu_100ns));
    pct
}

fn sample_process_cpu_100ns() -> u64 {
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
        let mut creation: FILETIME = unsafe { std::mem::zeroed() };
        let mut exit: FILETIME = unsafe { std::mem::zeroed() };
        let mut kernel: FILETIME = unsafe { std::mem::zeroed() };
        let mut user: FILETIME = unsafe { std::mem::zeroed() };
        let ok = unsafe {
            GetProcessTimes(
                GetCurrentProcess(),
                &mut creation,
                &mut exit,
                &mut kernel,
                &mut user,
            )
        };
        if ok != 0 {
            let k = (u64::from(kernel.dwHighDateTime) << 32) | u64::from(kernel.dwLowDateTime);
            let u = (u64::from(user.dwHighDateTime) << 32) | u64::from(user.dwLowDateTime);
            return k.saturating_add(u);
        }
        0
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        if let Ok(stat) = fs::read_to_string("/proc/self/stat") {
            if let Some(rparen) = stat.rfind(')') {
                let fields: Vec<&str> = stat[rparen + 2..].split_whitespace().collect();
                let utime = fields.get(11).and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
                let stime = fields.get(12).and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
                // Linux default USER_HZ=100 -> 1 tick = 10ms = 100_000 * 100ns.
                return (utime + stime).saturating_mul(100_000);
            }
        }
        0
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "android")))]
    {
        0
    }
}

/// Checks whether a directory is writable (detects read-only Program Files installs on Windows).
pub fn verify_dir_writable(dir: &Path) -> bool {
    if fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(".voicenote_write_probe");
    match fs::write(&probe, b"ok") {
        Ok(()) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

pub fn collect_process_diagnostics(
    os: TargetOs,
    paths: &AppPaths,
    started_at: Instant,
    note_count: usize,
    notebook_count: usize,
    hotkey_status: &HotkeyStatus,
    error_count: usize,
) -> ProcessDiagnostics {
    ProcessDiagnostics {
        os_label: format!("{os:?} ({})", std::env::consts::ARCH),
        ram_mb: current_process_ram_mb(),
        cpu_pct: current_process_cpu_pct(),
        uptime_secs: started_at.elapsed().as_secs(),
        data_dir_writable: verify_dir_writable(&paths.data_root),
        note_count,
        notebook_count,
        hotkey_summary: hotkey_status.summary.clone(),
        error_count,
    }
}

pub fn read_crash_log_tail(crash_log_path: &Path, max_lines: usize) -> String {
    let Ok(raw) = fs::read_to_string(crash_log_path) else {
        return "Файл crash.log пуст — критических сбоев не зафиксировано.".into();
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "Файл crash.log пуст — критических сбоев не зафиксировано.".into();
    }
    let lines: Vec<&str> = trimmed.lines().collect();
    let start = lines.len().saturating_sub(max_lines);
    sanitize_log_text(&lines[start..].join("\n"))
}

pub fn clear_crash_log(crash_log_path: &Path) -> Result<(), std::io::Error> {
    if crash_log_path.exists() {
        fs::write(crash_log_path, "")?;
    }
    Ok(())
}

/// Builds a strictly sanitized diagnostic bundle safe to share or copy to clipboard.
pub fn build_sanitized_diagnostic_report(
    app_version: &str,
    diag: &ProcessDiagnostics,
    sync_rev: u64,
    vault_initialized: bool,
    e2ee_enabled: bool,
    event_log: &[String],
    crash_tail: &str,
) -> String {
    let ts = Utc::now().to_rfc3339();
    let events: Vec<String> = event_log
        .iter()
        .take(30)
        .map(|l| sanitize_log_text(l))
        .collect();
    format!(
        "=== AsrQ Diagnostic Report (Sanitized) ===\n\
         Generated: {ts}\n\
         Version: {app_version}\n\
         OS/Arch: {}\n\
         RAM (Working Set / RSS): {:.1} MB | CPU: {:.1}%\n\
         Uptime: {}s | Errors: {}\n\
         Data Dir Writable: {}\n\
         Notes: {} | Notebooks: {}\n\
         Sync Rev: #{} | E2EE Enabled: {} | Vault Initialized: {}\n\
         Hotkeys: {}\n\n\
         --- Recent Events (Sanitized) ---\n\
         {}\n\n\
         --- crash.log Tail (Sanitized) ---\n\
         {}\n",
        diag.os_label,
        diag.ram_mb,
        diag.cpu_pct,
        diag.uptime_secs,
        diag.error_count,
        diag.data_dir_writable,
        diag.note_count,
        diag.notebook_count,
        sync_rev,
        e2ee_enabled,
        vault_initialized,
        diag.hotkey_summary,
        events.join("\n"),
        sanitize_log_text(crash_tail),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_all_sensitive_tokens_and_urls() {
        let dirty = "key=AIzaSySecret12345\nAuthorization: Basic dXNlcjpwYXNz\nhttps://alice:topsecret@webdav.yandex.ru/dav\nRecovery: VN26-ABCD-EFGH-1234\ntoken=ghp_SecretGitHubToken99\npat=github_pat_11ABCDEFG";
        let clean = sanitize_log_text(dirty);
        assert!(!clean.contains("AIzaSySecret12345"));
        assert!(!clean.contains("dXNlcjpwYXNz"));
        assert!(!clean.contains("topsecret"));
        assert!(!clean.contains("VN26-ABCD"));
        assert!(!clean.contains("SecretGitHubToken99"));
        assert!(!clean.contains("11ABCDEFG"));
        assert!(clean.contains("[REDACTED]"));
    }
}
