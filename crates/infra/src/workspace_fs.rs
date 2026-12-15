use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
#[cfg(not(target_os = "android"))]
use std::sync::atomic::Ordering;
use std::sync::Arc;
#[cfg(not(target_os = "android"))]
use std::time::{Duration, Instant};
use voicenote_core::{
    is_ignored_workspace_rel_path, sanitize_rel_project_path, CodingFileAction, ProposedCodeFile,
};

const MAX_READ_BYTES: usize = 96 * 1024;
#[cfg(not(target_os = "android"))]
const MAX_CMD_OUTPUT_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceFileEntry {
    pub rel_path: String,
    pub size_bytes: u64,
    pub line_count: usize,
}

#[derive(Debug, Clone)]
pub struct CodingRollbackEntry {
    pub rel_path: String,
    pub existed_before: bool,
    pub previous_bytes: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct CodingRollbackBatch {
    pub id: String,
    pub summary: String,
    pub entries: Vec<CodingRollbackEntry>,
}

#[derive(Debug, Clone, Default)]
pub struct CommandExecResult {
    pub command: String,
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub cancelled: bool,
    pub stdout: String,
    pub stderr: String,
    pub combined_output: String,
}

/// Validates that `root` exists as a directory and resolves `rel_path` strictly inside `root`.
pub fn resolve_workspace_child(root: &Path, rel_path: &str) -> Result<PathBuf, String> {
    let clean_rel = sanitize_rel_project_path(rel_path)?;
    let canon_root = fs::canonicalize(root)
        .map_err(|e| format!("Недоступна папка проекта {}: {e}", root.display()))?;
    if !canon_root.is_dir() {
        return Err("Указанный путь проекта не является папкой".into());
    }
    let mut cur = canon_root.clone();
    let parts: Vec<&str> = clean_rel.split('/').collect();
    for (idx, part) in parts.iter().enumerate() {
        cur.push(part);
        if cur.exists() {
            if fs::symlink_metadata(&cur)
                .map(|m| m.file_type().is_symlink())
                .unwrap_or(false)
            {
                let target = fs::canonicalize(&cur)
                    .map_err(|e| format!("Ошибка симлинка {clean_rel}: {e}"))?;
                if !target.starts_with(&canon_root) {
                    return Err(format!("Симлинк выходит за пределы проекта: {clean_rel}"));
                }
            } else if idx + 1 == parts.len() {
                let target = fs::canonicalize(&cur)
                    .map_err(|e| format!("Ошибка пути {clean_rel}: {e}"))?;
                if !target.starts_with(&canon_root) {
                    return Err(format!("Путь выходит за пределы проекта: {clean_rel}"));
                }
            }
        }
    }
    Ok(cur)
}

/// Scans `root` recursively (up to `max_files`), skipping VCS/build directories and binaries.
pub fn scan_workspace_files(root: &Path, max_files: usize) -> Result<Vec<WorkspaceFileEntry>, String> {
    let canon_root = fs::canonicalize(root)
        .map_err(|e| format!("Не удалось открыть папку проекта: {e}"))?;
    if !canon_root.is_dir() {
        return Err("Выбранный путь не является папкой".into());
    }
    let mut out = Vec::new();
    collect_files_dfs(&canon_root, &canon_root, max_files.max(1), &mut out);
    out.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    Ok(out)
}

fn collect_files_dfs(
    root: &Path,
    dir: &Path,
    max_files: usize,
    out: &mut Vec<WorkspaceFileEntry>,
) {
    if out.len() >= max_files {
        return;
    }
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut entries: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|x| x.path())).collect();
    entries.sort();
    for path in entries {
        if out.len() >= max_files {
            break;
        }
        let Ok(meta) = fs::symlink_metadata(&path) else { continue };
        if meta.file_type().is_symlink() {
            continue;
        }
        let Ok(rel) = path.strip_prefix(root) else { continue };
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if is_ignored_workspace_rel_path(&rel_str) {
            continue;
        }
        if meta.is_dir() {
            collect_files_dfs(root, &path, max_files, out);
        } else if meta.is_file() {
            let line_count = if meta.len() <= 128 * 1024 {
                fs::read(&path)
                    .map(|b| b.iter().filter(|&&c| c == b'\n').count() + usize::from(!b.is_empty()))
                    .unwrap_or(0)
            } else {
                0
            };
            out.push(WorkspaceFileEntry {
                rel_path: rel_str,
                size_bytes: meta.len(),
                line_count,
            });
        }
    }
}

/// Reads a workspace file as UTF-8 text (truncated safely at `MAX_READ_BYTES`).
pub fn read_workspace_file_text(root: &Path, rel_path: &str) -> Result<String, String> {
    let abs = resolve_workspace_child(root, rel_path)?;
    let meta = fs::metadata(&abs).map_err(|e| format!("Файл {rel_path}: {e}"))?;
    if !meta.is_file() {
        return Err(format!("{rel_path} не является файлом"));
    }
    let f = fs::File::open(&abs).map_err(|e| format!("Не удалось прочитать {rel_path}: {e}"))?;
    let mut buf = Vec::new();
    f.take((MAX_READ_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|e| format!("Ошибка чтения {rel_path}: {e}"))?;
    let truncated = buf.len() > MAX_READ_BYTES;
    if truncated {
        buf.truncate(MAX_READ_BYTES);
    }
    if buf.iter().take(1024).any(|&b| b == 0) {
        return Err(format!("Файл {rel_path} бинарный и не может быть прочитан как текст"));
    }
    let mut text = String::from_utf8_lossy(&buf).into_owned();
    if truncated {
        text.push_str("\n\n... [файл обрезан по лимиту 96 КБ]");
    }
    Ok(text)
}

/// Atomically applies selected `ProposedCodeFile` changes inside `root` and records a rollback batch.
pub fn apply_proposed_code_files(
    root: &Path,
    files: &[ProposedCodeFile],
    batch_id: &str,
) -> Result<CodingRollbackBatch, String> {
    let selected: Vec<&ProposedCodeFile> = files.iter().filter(|f| f.selected).collect();
    if selected.is_empty() {
        return Err("Не выбран ни один файл для применения".into());
    }
    let mut resolved = Vec::with_capacity(selected.len());
    for f in selected {
        let clean = sanitize_rel_project_path(&f.path)?;
        let abs = resolve_workspace_child(root, &clean)?;
        resolved.push((clean, abs, f));
    }

    let mut backups = Vec::with_capacity(resolved.len());
    for (clean, abs, f) in resolved {
        let existed_before = abs.exists();
        let previous_bytes = if existed_before && abs.is_file() {
            fs::read(&abs).unwrap_or_default()
        } else {
            Vec::new()
        };
        backups.push(CodingRollbackEntry {
            rel_path: clean.clone(),
            existed_before,
            previous_bytes,
        });

        match f.action {
            CodingFileAction::Delete => {
                if abs.exists() {
                    fs::remove_file(&abs)
                        .map_err(|e| format!("Не удалось удалить {clean}: {e}"))?;
                }
            }
            CodingFileAction::Create | CodingFileAction::Modify => {
                if let Some(parent) = abs.parent() {
                    fs::create_dir_all(parent)
                        .map_err(|e| format!("Не удалось создать папку для {clean}: {e}"))?;
                }
                write_file_atomic(&abs, f.content.as_bytes())
                    .map_err(|e| format!("Ошибка записи {clean}: {e}"))?;
            }
        }
    }

    let summary = format!("Применено файлов: {}", backups.len());
    Ok(CodingRollbackBatch {
        id: batch_id.to_string(),
        summary,
        entries: backups,
    })
}

/// Restores files modified/created/deleted by an earlier `CodingRollbackBatch`.
pub fn rollback_code_files(root: &Path, batch: &CodingRollbackBatch) -> Result<usize, String> {
    let mut count = 0usize;
    for entry in batch.entries.iter().rev() {
        let abs = resolve_workspace_child(root, &entry.rel_path)?;
        if entry.existed_before {
            if let Some(parent) = abs.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            write_file_atomic(&abs, &entry.previous_bytes)
                .map_err(|e| format!("Откат {}: {e}", entry.rel_path))?;
        } else if abs.exists() {
            fs::remove_file(&abs).map_err(|e| format!("Удаление {}: {e}", entry.rel_path))?;
        }
        count += 1;
    }
    Ok(count)
}

fn write_file_atomic(target: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    let tmp = target.with_file_name(format!(".{file_name}.asrq_tmp"));
    {
        use std::io::Write;
        let mut f = fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, target)?;
    Ok(())
}

/// Runs a shell command strictly inside `workspace_root` (desktop only) with timeout and bounded output.
pub fn run_sandboxed_command(
    workspace_root: &Path,
    command: &str,
    cancel: &Arc<AtomicBool>,
    timeout_secs: u64,
) -> Result<CommandExecResult, String> {
    #[cfg(target_os = "android")]
    {
        let _ = (workspace_root, command, cancel, timeout_secs);
        Err("Запуск консольных команд доступен только на ПК (Windows / macOS / Linux)".into())
    }
    #[cfg(not(target_os = "android"))]
    {
        let cmd_trimmed = command.trim();
        if cmd_trimmed.is_empty() {
            return Err("Введите команду для запуска".into());
        }
        let canon_root = fs::canonicalize(workspace_root)
            .map_err(|e| format!("Недоступна папка проекта: {e}"))?;
        if !canon_root.is_dir() {
            return Err("Рабочая папка проекта не найдена".into());
        }

        let mut proc_cmd = {
            #[cfg(target_os = "windows")]
            {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                let mut c = std::process::Command::new("cmd");
                c.args(["/C", cmd_trimmed]).creation_flags(CREATE_NO_WINDOW);
                c
            }
            #[cfg(not(target_os = "windows"))]
            {
                let mut c = std::process::Command::new("sh");
                c.args(["-lc", cmd_trimmed]);
                c
            }
        };
        proc_cmd
            .current_dir(&canon_root)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());

        let mut child = proc_cmd
            .spawn()
            .map_err(|e| format!("Не удалось запустить команду: {e}"))?;

        let stdout_pipe = child.stdout.take();
        let stderr_pipe = child.stderr.take();
        let out_handle = std::thread::spawn(move || read_pipe_bounded(stdout_pipe));
        let err_handle = std::thread::spawn(move || read_pipe_bounded(stderr_pipe));

        let deadline = Instant::now() + Duration::from_secs(timeout_secs.clamp(5, 180));
        let mut timed_out = false;
        let mut cancelled = false;
        let exit_status = loop {
            if cancel.load(Ordering::Relaxed) {
                cancelled = true;
                let _ = child.kill();
                break child.wait().ok();
            }
            match child.try_wait() {
                Ok(Some(st)) => break Some(st),
                Ok(None) => {
                    if Instant::now() >= deadline {
                        timed_out = true;
                        let _ = child.kill();
                        break child.wait().ok();
                    }
                    std::thread::sleep(Duration::from_millis(60));
                }
                Err(_) => break None,
            }
        };

        let stdout = out_handle.join().unwrap_or_default();
        let stderr = err_handle.join().unwrap_or_default();
        let exit_code = exit_status.and_then(|s| s.code());
        let mut combined = String::new();
        if !stdout.is_empty() {
            combined.push_str(&stdout);
        }
        if !stderr.is_empty() {
            if !combined.is_empty() {
                combined.push_str("\n--- stderr ---\n");
            }
            combined.push_str(&stderr);
        }
        if timed_out {
            combined.push_str("\n[Таймаут выполнения команды]");
        } else if cancelled {
            combined.push_str("\n[Остановлено пользователем]");
        } else if combined.trim().is_empty() {
            combined = format!(
                "Команда завершена с кодом {}",
                exit_code.map(|c| c.to_string()).unwrap_or_else(|| "?".into())
            );
        }

        Ok(CommandExecResult {
            command: cmd_trimmed.to_string(),
            exit_code,
            timed_out,
            cancelled,
            stdout,
            stderr,
            combined_output: combined,
        })
    }
}

#[cfg(not(target_os = "android"))]
fn read_pipe_bounded<R: Read>(pipe: Option<R>) -> String {
    let Some(mut r) = pipe else { return String::new() };
    let mut out = Vec::new();
    let mut chunk = [0u8; 4096];
    let mut truncated = false;
    loop {
        match r.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                if out.len() < MAX_CMD_OUTPUT_BYTES {
                    let take = n.min(MAX_CMD_OUTPUT_BYTES - out.len());
                    out.extend_from_slice(&chunk[..take]);
                    if take < n {
                        truncated = true;
                    }
                } else {
                    truncated = true;
                }
            }
            Err(_) => break,
        }
    }
    let mut s = String::from_utf8_lossy(&out).into_owned();
    if truncated {
        s.push_str("\n... [вывод обрезан до 16 КБ]");
    }
    s
}
