use crate::PlatformError;
use std::sync::Mutex;

static ACTIVE_INSTANCE_GUARD: Mutex<Option<SingleInstanceGuard>> = Mutex::new(None);

/// Holds a process-wide Windows Named Mutex preventing duplicate AsrQ instances.
pub struct SingleInstanceGuard {
    #[cfg(target_os = "windows")]
    handle: *mut core::ffi::c_void,
}

#[cfg(target_os = "windows")]
unsafe impl Send for SingleInstanceGuard {}
#[cfg(target_os = "windows")]
unsafe impl Sync for SingleInstanceGuard {}

impl SingleInstanceGuard {
    pub fn acquire() -> Result<Self, PlatformError> {
        #[cfg(target_os = "windows")]
        {
            use std::ptr::null_mut;
            use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
            use windows_sys::Win32::System::Threading::CreateMutexW;

            let name = to_wide("Local\\AsrQ_SingleInstance_Mutex");
            let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
            if handle.is_null() {
                return Ok(Self { handle: null_mut() });
            }
            if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
                let first_arg = std::env::args().nth(1).unwrap_or_default();
                let is_uri = first_arg.starts_with("asrq://") || first_arg.starts_with("voicenote://");
                let ipc_cmd = if is_uri {
                    first_arg.as_str()
                } else {
                    "asrq://focus"
                };
                {
                    use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
                    use windows_sys::Win32::UI::WindowsAndMessaging::{
                        FindWindowExW, SendMessageW, HWND_MESSAGE, WM_COPYDATA,
                    };
                    let cls = to_wide("AsrQTrayClass");
                    let tray = unsafe {
                        FindWindowExW(HWND_MESSAGE, null_mut(), cls.as_ptr(), std::ptr::null())
                    };
                    if !tray.is_null() {
                        let bytes = ipc_cmd.as_bytes();
                        let cds = COPYDATASTRUCT {
                            dwData: crate::windows_tray::VOICENOTE_COPYDATA_TAG,
                            cbData: bytes.len() as u32,
                            lpData: bytes.as_ptr() as *mut core::ffi::c_void,
                        };
                        unsafe {
                            SendMessageW(
                                tray,
                                WM_COPYDATA,
                                0,
                                (&cds as *const COPYDATASTRUCT) as isize,
                            );
                        }
                    }
                }
                if !is_uri {
                    focus_existing_voicenote_window();
                }
                unsafe {
                    windows_sys::Win32::Foundation::CloseHandle(handle);
                }
                return Err(PlatformError::AlreadyRunning);
            }
            Ok(Self { handle })
        }
        #[cfg(not(target_os = "windows"))]
        {
            Ok(Self {})
        }
    }

    /// Explicitly releases the OS single-instance mutex handle before spawning a self-updated process.
    pub fn release(&mut self) {
        #[cfg(target_os = "windows")]
        if !self.handle.is_null() {
            unsafe {
                windows_sys::Win32::Foundation::CloseHandle(self.handle);
            }
            self.handle = std::ptr::null_mut();
        }
    }
}

/// Registers the process-wide single-instance guard so the self-updater can release it before restart.
pub fn register_single_instance_guard(guard: SingleInstanceGuard) {
    if let Ok(mut slot) = ACTIVE_INSTANCE_GUARD.lock() {
        *slot = Some(guard);
    }
}

/// Releases the active single-instance guard (if any) prior to spawning a replacement instance.
pub fn release_single_instance_guard() {
    if let Ok(mut slot) = ACTIVE_INSTANCE_GUARD.lock() {
        if let Some(mut g) = slot.take() {
            g.release();
        }
    }
}

/// Waits up to `max_ms` for an exiting parent updater process `pid` to terminate.
pub fn wait_for_process_exit(pid: u32, max_ms: u64) {
    if pid == 0 || pid == std::process::id() {
        return;
    }
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{
            OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
        };
        let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
        if !handle.is_null() {
            unsafe {
                let _ = WaitForSingleObject(handle, max_ms.min(30_000) as u32);
                CloseHandle(handle);
            }
        }
    }
    #[cfg(unix)]
    {
        let start = std::time::Instant::now();
        let pid_str = pid.to_string();
        while start.elapsed().as_millis() < u128::from(max_ms) {
            let alive = std::process::Command::new("kill")
                .args(["-0", &pid_str])
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if !alive {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
}

/// Restores and brings an existing visible AsrQ Win32 window to the foreground.
pub fn focus_existing_voicenote_window() {
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            FindWindowW, SetForegroundWindow, ShowWindow, SW_RESTORE,
        };
        let title = to_wide("AsrQ");
        let existing = unsafe { FindWindowW(std::ptr::null(), title.as_ptr()) };
        if !existing.is_null() {
            unsafe {
                ShowWindow(existing, SW_RESTORE);
                SetForegroundWindow(existing);
            }
        }
    }
}

/// Returns the Windows virtual desktop bounding rect `(left, top, width, height)` for off-screen validation.
pub fn windows_virtual_screen_bounds() -> Option<(i32, i32, i32, i32)> {
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
            SM_YVIRTUALSCREEN,
        };
        let x = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
        let y = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
        let w = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
        let h = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
        if w > 0 && h > 0 {
            return Some((x, y, w, h));
        }
    }
    None
}

/// Shows a native Win32 error dialog so fatal startup failures are never silent under `windows_subsystem = "windows"`.
pub fn show_fatal_error_dialog(title: &str, message: &str) {
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
        let t = to_wide(title);
        let m = to_wide(message);
        unsafe {
            MessageBoxW(std::ptr::null_mut(), m.as_ptr(), t.as_ptr(), MB_OK | MB_ICONERROR);
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        eprintln!("{title}: {message}");
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        #[cfg(target_os = "windows")]
        if !self.handle.is_null() {
            unsafe {
                windows_sys::Win32::Foundation::CloseHandle(self.handle);
            }
            self.handle = std::ptr::null_mut();
        }
    }
}

/// Detects whether Windows Apps currently prefer Dark Mode via HKCU Personalize registry key.
pub fn detect_windows_dark_theme() -> bool {
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::Foundation::ERROR_SUCCESS;
        use windows_sys::Win32::System::Registry::{
            RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD,
        };
        let subkey = to_wide("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
        let value_name = to_wide("AppsUseLightTheme");
        let mut data: u32 = 0;
        let mut size: u32 = std::mem::size_of::<u32>() as u32;
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                value_name.as_ptr(),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                (&mut data as *mut u32).cast(),
                &mut size,
            )
        };
        if status == ERROR_SUCCESS {
            return data == 0;
        }
    }
    true
}

/// Reads the Windows 11 DWM accent color (ABGR DWORD) and returns `#rrggbb`.
pub fn detect_windows_accent_hex() -> String {
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::Foundation::ERROR_SUCCESS;
        use windows_sys::Win32::System::Registry::{
            RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD,
        };
        let subkey = to_wide("Software\\Microsoft\\Windows\\DWM");
        let value_name = to_wide("AccentColor");
        let mut abgr: u32 = 0;
        let mut size: u32 = std::mem::size_of::<u32>() as u32;
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                value_name.as_ptr(),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                (&mut abgr as *mut u32).cast(),
                &mut size,
            )
        };
        if status == ERROR_SUCCESS {
            let r = abgr & 0xff;
            let g = (abgr >> 8) & 0xff;
            let b = (abgr >> 16) & 0xff;
            return format!("#{r:02x}{g:02x}{b:02x}");
        }
    }
    "#2563eb".into()
}

/// Synchronizes Windows autostart via either Registry (`HKCU\...\Run\VoiceNote`) or
/// Startup Shortcut (`%APPDATA%\...\Startup\VoiceNote.lnk`), repairing moved portable paths.
pub fn sync_windows_autostart(
    enabled: bool,
    minimized: bool,
    use_shortcut: bool,
) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        if !enabled {
            let r1 = sync_registry_autostart(false, minimized);
            let r2 = sync_shortcut_autostart(false, minimized);
            return r1.and(r2);
        }
        if use_shortcut {
            let _ = sync_registry_autostart(false, minimized);
            sync_shortcut_autostart(true, minimized)
        } else {
            let _ = sync_shortcut_autostart(false, minimized);
            sync_registry_autostart(true, minimized)
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (enabled, minimized, use_shortcut);
        Ok(())
    }
}

#[cfg(target_os = "windows")]
fn sync_registry_autostart(enabled: bool, minimized: bool) -> Result<(), String> {
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
        KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
    };

    let subkey = to_wide("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    let val_name = to_wide("AsrQ");
    let legacy_val_name = to_wide("VoiceNote");
    let mut hkey: HKEY = null_mut();
    let rc = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            std::ptr::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            std::ptr::null(),
            &mut hkey,
            std::ptr::null_mut(),
        )
    };
    if rc != ERROR_SUCCESS {
        return Err(format!("RegCreateKeyExW failed ({rc})"));
    }

    let res = if enabled {
        let exe = std::env::current_exe()
            .map_err(|e| e.to_string())?
            .display()
            .to_string();
        let cmd = if minimized {
            format!("\"{exe}\" --minimized")
        } else {
            format!("\"{exe}\"")
        };
        let wide_cmd = to_wide(&cmd);
        let bytes = (wide_cmd.len() * 2) as u32;
        let set_rc = unsafe {
            RegSetValueExW(
                hkey,
                val_name.as_ptr(),
                0,
                REG_SZ,
                wide_cmd.as_ptr().cast(),
                bytes,
            )
        };
        if set_rc == ERROR_SUCCESS {
            unsafe {
                let _ = RegDeleteValueW(hkey, legacy_val_name.as_ptr());
            }
            Ok(())
        } else {
            Err(format!("RegSetValueExW failed ({set_rc})"))
        }
    } else {
        unsafe {
            let _ = RegDeleteValueW(hkey, val_name.as_ptr());
            let _ = RegDeleteValueW(hkey, legacy_val_name.as_ptr());
        }
        Ok(())
    };

    unsafe {
        RegCloseKey(hkey);
    }
    res
}

#[cfg(target_os = "windows")]
fn sync_shortcut_autostart(enabled: bool, minimized: bool) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    use std::path::PathBuf;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let appdata = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .ok_or_else(|| "APPDATA is not set".to_string())?;
    let startup_dir = appdata
        .join("Microsoft")
        .join("Windows")
        .join("Start Menu")
        .join("Programs")
        .join("Startup");
    let lnk_path = startup_dir.join("AsrQ.lnk");
    let legacy_lnk_path = startup_dir.join("VoiceNote.lnk");
    if legacy_lnk_path.exists() {
        let _ = std::fs::remove_file(&legacy_lnk_path);
    }

    if !enabled {
        if lnk_path.exists() {
            std::fs::remove_file(&lnk_path).map_err(|e| e.to_string())?;
        }
        return Ok(());
    }

    std::fs::create_dir_all(&startup_dir).map_err(|e| e.to_string())?;
    let exe_path = std::env::current_exe().map_err(|e| e.to_string())?;
    let work_dir = exe_path
        .parent()
        .map(|p| p.display().to_string())
        .unwrap_or_default();

    let esc = |s: &str| s.replace('\'', "''");
    let lnk_esc = esc(&lnk_path.display().to_string());
    let exe_esc = esc(&exe_path.display().to_string());
    let dir_esc = esc(&work_dir);
    let args = if minimized { "--minimized" } else { "" };

    let script = format!(
        "$ws = New-Object -ComObject WScript.Shell; \
         $sc = $ws.CreateShortcut('{lnk_esc}'); \
         $sc.TargetPath = '{exe_esc}'; \
         $sc.Arguments = '{args}'; \
         $sc.WorkingDirectory = '{dir_esc}'; \
         $sc.IconLocation = '{exe_esc},0'; \
         $sc.WindowStyle = 7; \
         $sc.Save()"
    );

    let status = std::process::Command::new("powershell.exe")
        .creation_flags(CREATE_NO_WINDOW)
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .status()
        .map_err(|e| format!("Ошибка создания ярлыка: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("PowerShell завершился с кодом {}", status))
    }
}

#[cfg(target_os = "windows")]
pub(crate) fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
