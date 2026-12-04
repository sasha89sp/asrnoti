use crate::PlatformError;

/// Holds a process-wide Windows Named Mutex preventing duplicate VoiceNote instances.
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
            use windows_sys::Win32::UI::WindowsAndMessaging::{
                FindWindowW, SetForegroundWindow, ShowWindow, SW_RESTORE,
            };

            let name = to_wide("Local\\VoiceNote_SingleInstance_Mutex");
            let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
            if handle.is_null() {
                return Ok(Self { handle: null_mut() });
            }
            if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
                let title = to_wide("VoiceNote");
                let existing = unsafe { FindWindowW(std::ptr::null(), title.as_ptr()) };
                if !existing.is_null() {
                    unsafe {
                        ShowWindow(existing, SW_RESTORE);
                        SetForegroundWindow(existing);
                    }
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

/// Synchronizes HKCU\...\Run\VoiceNote autostart entry and self-heals the path if the portable folder moved.
pub fn sync_windows_autostart(enabled: bool, minimized: bool) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        use std::ptr::null_mut;
        use windows_sys::Win32::Foundation::ERROR_SUCCESS;
        use windows_sys::Win32::System::Registry::{
            RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
            KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
        };

        let subkey = to_wide("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
        let val_name = to_wide("VoiceNote");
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
                Ok(())
            } else {
                Err(format!("RegSetValueExW failed ({set_rc})"))
            }
        } else {
            unsafe {
                let _ = RegDeleteValueW(hkey, val_name.as_ptr());
            }
            Ok(())
        };

        unsafe {
            RegCloseKey(hkey);
        }
        return res;
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (enabled, minimized);
        Ok(())
    }
}

/// Attenuates Windows system audio output during voice recording and restores the original level.
pub struct WindowsAutoDucker {
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    saved_volume: Option<u32>,
}

impl WindowsAutoDucker {
    pub fn new() -> Self {
        Self { saved_volume: None }
    }

    pub fn duck(&mut self) {
        #[cfg(target_os = "windows")]
        {
            use windows_sys::Win32::Media::Audio::{waveOutGetVolume, waveOutSetVolume};
            if self.saved_volume.is_some() {
                return;
            }
            let mut vol: u32 = 0;
            let rc = unsafe { waveOutGetVolume(std::ptr::null_mut(), &mut vol) };
            if rc == 0 {
                self.saved_volume = Some(vol);
                let left = ((vol & 0xffff) / 5).min(0xffff);
                let right = (((vol >> 16) & 0xffff) / 5).min(0xffff);
                let ducked = left | (right << 16);
                unsafe {
                    let _ = waveOutSetVolume(std::ptr::null_mut(), ducked);
                }
            }
        }
    }

    pub fn restore(&mut self) {
        #[cfg(target_os = "windows")]
        if let Some(orig) = self.saved_volume.take() {
            use windows_sys::Win32::Media::Audio::waveOutSetVolume;
            unsafe {
                let _ = waveOutSetVolume(std::ptr::null_mut(), orig);
            }
        }
    }
}

impl Default for WindowsAutoDucker {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for WindowsAutoDucker {
    fn drop(&mut self) {
        self.restore();
    }
}

#[cfg(target_os = "windows")]
pub(crate) fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
