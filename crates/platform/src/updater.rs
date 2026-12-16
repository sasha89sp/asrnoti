use chrono::Utc;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

/// Appends a timestamped, sanitized diagnostic line to `UserData/update.log`.
pub fn append_update_log(data_root: &Path, message: &str) {
    let log_path = data_root.join("update.log");
    if let Some(parent) = log_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&log_path) {
        let ts = Utc::now().to_rfc3339();
        let _ = writeln!(f, "[{ts}] {}", crate::sanitize_log_text(message));
    }
}

/// Reads the last `max_lines` of `UserData/update.log` (empty if absent).
pub fn read_update_log_tail(data_root: &Path, max_lines: usize) -> String {
    let Ok(raw) = fs::read_to_string(data_root.join("update.log")) else {
        return String::new();
    };
    let lines: Vec<&str> = raw.lines().collect();
    let start = lines.len().saturating_sub(max_lines);
    crate::sanitize_log_text(&lines[start..].join("\n"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApplyUpdateOutcome {
    RestartLaunched,
    PermissionRequired(String),
    HandedOffToSystemInstaller(String),
}

/// Cleans up leftover backup binaries (`*.old.exe`, `AsrQ.app.old`) and stale `.part` downloads.
pub fn cleanup_old_update_artifacts(updates_dir: &Path) {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            if let Ok(entries) = fs::read_dir(dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                        if name.ends_with(".old.exe") || name.ends_with(".old") {
                            let _ = fs::remove_file(&path);
                        }
                    }
                }
            }
            #[cfg(target_os = "macos")]
            if let Some(app_old) = exe
                .ancestors()
                .find(|p| p.extension().and_then(|e| e.to_str()) == Some("app"))
                .and_then(|app| app.parent().map(|parent| parent.join("AsrQ.app.old")))
            {
                if app_old.exists() {
                    let _ = fs::remove_dir_all(&app_old);
                }
            }
        }
    }

    if let Ok(entries) = fs::read_dir(updates_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                if name.ends_with(".part") {
                    let _ = fs::remove_file(&path);
                }
            }
        }
    }
}

/// Applies a SHA-256 verified update package for the current OS.
pub fn apply_verified_update(
    verified_artifact: &Path,
    staging_dir: &Path,
    autostart_enabled: bool,
    autostart_minimized: bool,
    autostart_use_shortcut: bool,
) -> Result<ApplyUpdateOutcome, String> {
    #[cfg(target_os = "windows")]
    {
        apply_windows_update(
            verified_artifact,
            staging_dir,
            autostart_enabled,
            autostart_minimized,
            autostart_use_shortcut,
        )
    }
    #[cfg(target_os = "macos")]
    {
        let _ = (autostart_enabled, autostart_minimized, autostart_use_shortcut);
        apply_macos_update(verified_artifact, staging_dir)
    }
    #[cfg(target_os = "android")]
    {
        let _ = (staging_dir, autostart_enabled, autostart_minimized, autostart_use_shortcut);
        apply_android_update(verified_artifact)
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "android")))]
    {
        let _ = (
            verified_artifact,
            staging_dir,
            autostart_enabled,
            autostart_minimized,
            autostart_use_shortcut,
        );
        Err("Самообновление на этой ОС не поддерживается".into())
    }
}

#[cfg(target_os = "windows")]
fn retry_win_op<T, E: std::fmt::Display, F: FnMut() -> Result<T, E>>(
    attempts: usize,
    delay_ms: u64,
    mut op: F,
) -> Result<T, E> {
    let mut i = 0usize;
    loop {
        match op() {
            Ok(v) => return Ok(v),
            Err(e) => {
                i += 1;
                if i >= attempts {
                    return Err(e);
                }
                std::thread::sleep(std::time::Duration::from_millis(delay_ms));
            }
        }
    }
}

#[cfg(target_os = "windows")]
fn apply_windows_update(
    verified_exe: &Path,
    staging_dir: &Path,
    autostart_enabled: bool,
    autostart_minimized: bool,
    autostart_use_shortcut: bool,
) -> Result<ApplyUpdateOutcome, String> {
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

    let data_root = staging_dir.parent().unwrap_or(staging_dir);
    append_update_log(
        data_root,
        &format!("apply_windows_update start artifact={}", verified_exe.display()),
    );
    let current_exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let exe_dir = current_exe
        .parent()
        .ok_or_else(|| "Не удалось определить папку исполняемого файла".to_string())?;
    let stem = current_exe
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("AsrQ");
    let mut backup_exe = exe_dir.join(format!("{stem}.old.exe"));

    if !crate::verify_dir_writable(exe_dir) {
        let msg = format!(
            "Нет прав на запись в папку {} (удалите ограничения или перенесите программу)",
            exe_dir.display()
        );
        append_update_log(data_root, &format!("writable check failed: {msg}"));
        return Err(msg);
    }
    if backup_exe.exists() && fs::remove_file(&backup_exe).is_err() {
        backup_exe = exe_dir.join(format!("{stem}.{}.old.exe", std::process::id()));
    }

    if let Err(e) = retry_win_op(20, 200, || fs::rename(&current_exe, &backup_exe)) {
        let msg = format!("Не удалось переместить текущий .exe (возможно, заблокирован антивирусом): {e}");
        append_update_log(data_root, &msg);
        return Err(msg);
    }
    append_update_log(data_root, &format!("renamed current exe -> {}", backup_exe.display()));

    if let Err(copy_err) = retry_win_op(20, 200, || copy_and_sync(verified_exe, &current_exe)) {
        let _ = retry_win_op(10, 150, || fs::rename(&backup_exe, &current_exe));
        let msg = format!("Ошибка записи нового .exe: {copy_err}");
        append_update_log(data_root, &msg);
        return Err(msg);
    }
    let _ = fs::remove_file(verified_exe);
    append_update_log(data_root, &format!("copied new exe -> {}", current_exe.display()));

    if autostart_enabled {
        let _ = crate::sync_windows_autostart(true, autostart_minimized, autostart_use_shortcut);
    }

    crate::release_single_instance_guard();
    append_update_log(data_root, "released single instance guard");

    let pid_str = std::process::id().to_string();
    let restart_minimized = autostart_minimized && std::env::args().any(|a| a == "--minimized");
    let spawn_res = retry_win_op(20, 200, || {
        let mut cmd = std::process::Command::new(&current_exe);
        cmd.current_dir(exe_dir);
        cmd.args(["--wait-exit-pid", &pid_str]);
        if restart_minimized {
            cmd.arg("--minimized");
        }
        cmd.creation_flags(CREATE_NEW_PROCESS_GROUP);
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        cmd.spawn()
    });

    match spawn_res {
        Ok(child) => {
            append_update_log(data_root, &format!("spawned new exe pid={}", child.id()));
            Ok(ApplyUpdateOutcome::RestartLaunched)
        }
        Err(e) => {
            if let Ok(guard) = crate::SingleInstanceGuard::acquire() {
                crate::register_single_instance_guard(guard);
            }
            let msg = format!("Не удалось запустить обновлённый AsrQ: {e}");
            append_update_log(data_root, &msg);
            Err(msg)
        }
    }
}

#[cfg(target_os = "windows")]
fn copy_and_sync(src: &Path, dst: &Path) -> Result<(), std::io::Error> {
    fs::copy(src, dst)?;
    if let Ok(file) = fs::OpenOptions::new().read(true).open(dst) {
        let _ = file.sync_all();
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn apply_macos_update(
    verified_zip: &Path,
    staging_dir: &Path,
) -> Result<ApplyUpdateOutcome, String> {
    let extract_root = staging_dir.join("extracted");
    if extract_root.exists() {
        let _ = fs::remove_dir_all(&extract_root);
    }
    fs::create_dir_all(&extract_root).map_err(|e| format!("create extract dir: {e}"))?;

    extract_zip_secure(verified_zip, &extract_root)?;
    let new_app = find_app_bundle(&extract_root)
        .ok_or_else(|| "В архиве обновления не найден пакет AsrQ.app".to_string())?;
    ensure_macos_exec_permissions(&new_app);

    let current_exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let current_app = current_exe
        .ancestors()
        .find(|p| p.extension().and_then(|e| e.to_str()) == Some("app"))
        .map(Path::to_path_buf);

    if let Some(ref running_app) = current_app {
        let path_str = running_app.to_string_lossy();
        let on_read_only_dmg = path_str.starts_with("/Volumes/");
        if !on_read_only_dmg {
            if let Some(parent_dir) = running_app.parent() {
                if crate::verify_dir_writable(parent_dir) {
                    let backup_app = parent_dir.join("AsrQ.app.old");
                    if backup_app.exists() {
                        let _ = fs::remove_dir_all(&backup_app);
                    }
                    fs::rename(running_app, &backup_app)
                        .map_err(|e| format!("Не удалось переместить старый AsrQ.app: {e}"))?;
                    if let Err(err) = fs::rename(&new_app, running_app) {
                        if let Err(copy_err) = copy_dir_recursive(&new_app, running_app) {
                            let _ = fs::remove_dir_all(running_app);
                            let _ = fs::rename(&backup_app, running_app);
                            return Err(format!("Ошибка замены AsrQ.app: {err}; {copy_err}"));
                        }
                    }
                    let _ = fs::remove_file(verified_zip);
                    let _ = std::process::Command::new("xattr")
                        .args(["-cr", &running_app.display().to_string()])
                        .status();
                    let pid_str = std::process::id().to_string();
                    std::process::Command::new("open")
                        .args([
                            "-n",
                            &running_app.display().to_string(),
                            "--args",
                            "--wait-exit-pid",
                            &pid_str,
                        ])
                        .spawn()
                        .map_err(|e| format!("Не удалось перезапустить AsrQ.app: {e}"))?;
                    return Ok(ApplyUpdateOutcome::RestartLaunched);
                }
            }
        }
    }

    let _ = std::process::Command::new("xattr")
        .args(["-cr", &new_app.display().to_string()])
        .status();
    let _ = std::process::Command::new("open")
        .args(["-R", &new_app.display().to_string()])
        .spawn();
    Ok(ApplyUpdateOutcome::HandedOffToSystemInstaller(format!(
        "Обновление распаковано в {} — перетащите AsrQ.app в «Программы»",
        new_app.display()
    )))
}

#[cfg(target_os = "macos")]
fn extract_zip_secure(zip_path: &Path, dst_root: &Path) -> Result<(), String> {
    let file = fs::File::open(zip_path).map_err(|e| format!("open zip: {e}"))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| format!("zip read: {e}"))?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| format!("zip entry: {e}"))?;
        let Some(rel) = entry.enclosed_name() else {
            continue;
        };
        let out_path = dst_root.join(rel);
        if entry.is_dir() {
            fs::create_dir_all(&out_path).map_err(|e| format!("mkdir: {e}"))?;
        } else {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("mkdir: {e}"))?;
            }
            let mut out = fs::File::create(&out_path).map_err(|e| format!("create: {e}"))?;
            std::io::copy(&mut entry, &mut out).map_err(|e| format!("extract: {e}"))?;
            #[cfg(unix)]
            if let Some(mode) = entry.unix_mode() {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&out_path, fs::Permissions::from_mode(mode));
            }
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn find_app_bundle(root: &Path) -> Option<std::path::PathBuf> {
    let direct = root.join("AsrQ.app");
    if direct.is_dir() {
        return Some(direct);
    }
    for entry in fs::read_dir(root).ok()?.flatten() {
        let p = entry.path();
        if p.is_dir() && p.extension().and_then(|e| e.to_str()) == Some("app") {
            return Some(p);
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn ensure_macos_exec_permissions(app_dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let macos_dir = app_dir.join("Contents").join("MacOS");
        if let Ok(entries) = fs::read_dir(macos_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_file() {
                    let _ = fs::set_permissions(&p, fs::Permissions::from_mode(0o755));
                }
            }
        }
    }
}

#[cfg(target_os = "macos")]
fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), std::io::Error> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let target = dst.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir_recursive(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

#[cfg(target_os = "android")]
fn apply_android_update(verified_apk: &Path) -> Result<ApplyUpdateOutcome, String> {
    let raw = verified_apk.display().to_string();
    let res = crate::android::trigger_android_install_apk(&raw)?;
    if let Some(msg) = res.strip_prefix("PERM:") {
        Ok(ApplyUpdateOutcome::PermissionRequired(msg.to_string()))
    } else if let Some(err) = res.strip_prefix("ERR:") {
        Err(err.to_string())
    } else {
        Ok(ApplyUpdateOutcome::HandedOffToSystemInstaller(
            "Запущен системный установщик Android для обновления AsrQ".into(),
        ))
    }
}
