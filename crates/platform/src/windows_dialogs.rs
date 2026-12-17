use std::path::{Path, PathBuf};

#[cfg(target_os = "macos")]
fn escape_applescript_str(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

#[cfg(target_os = "macos")]
fn run_osascript_path(script: &str) -> Option<PathBuf> {
    let out = std::process::Command::new("osascript")
        .arg("-e")
        .arg(script)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if path.is_empty() {
        None
    } else {
        Some(PathBuf::from(path))
    }
}

/// Opens a native OS Open-File dialog (Win32 `GetOpenFileNameW` on Windows).
/// Executed on a dedicated STA thread with `OFN_EXPLORER` so Windows Explorer shell extensions
/// and thumbnail providers in `Downloads` never conflict with Slint's main UI thread.
pub fn pick_open_file(title: &str, filter_desc: &str, filter_pattern: &str) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let title = title.to_string();
        let filter_desc = filter_desc.to_string();
        let filter_pattern = filter_pattern.to_string();
        std::thread::spawn(move || {
            use std::ffi::OsString;
            use std::os::windows::ffi::OsStringExt;
            use windows_sys::Win32::System::Com::{
                CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED,
            };
            use windows_sys::Win32::UI::Controls::Dialogs::{
                GetOpenFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR,
                OFN_PATHMUSTEXIST, OPENFILENAMEW,
            };

            let hr = unsafe { CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32) };
            let mut filter_w: Vec<u16> = Vec::new();
            filter_w.extend(filter_desc.encode_utf16());
            filter_w.push(0);
            filter_w.extend(filter_pattern.encode_utf16());
            filter_w.push(0);
            filter_w.extend("Все файлы (*.*)".encode_utf16());
            filter_w.push(0);
            filter_w.extend("*.*".encode_utf16());
            filter_w.push(0);
            filter_w.push(0);

            let title_w: Vec<u16> = title.encode_utf16().chain(Some(0)).collect();
            let mut file_buf = vec![0u16; 4096];

            let mut ofn: OPENFILENAMEW = unsafe { std::mem::zeroed() };
            ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
            ofn.lpstrFilter = filter_w.as_ptr();
            ofn.lpstrFile = file_buf.as_mut_ptr();
            ofn.nMaxFile = file_buf.len() as u32;
            ofn.lpstrTitle = title_w.as_ptr();
            ofn.Flags = OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;

            let ok = unsafe { GetOpenFileNameW(&mut ofn) != 0 };
            if hr >= 0 {
                unsafe { CoUninitialize() };
            }
            if !ok {
                return None;
            }
            let end = file_buf.iter().position(|&c| c == 0).unwrap_or(file_buf.len());
            let os = OsString::from_wide(&file_buf[..end]);
            Some(PathBuf::from(os))
        })
        .join()
        .ok()
        .flatten()
    }
    #[cfg(target_os = "macos")]
    {
        let _ = (filter_desc, filter_pattern);
        let prompt = escape_applescript_str(title);
        let script = format!("POSIX path of (choose file with prompt \"{prompt}\")");
        run_osascript_path(&script)
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = (title, filter_desc, filter_pattern);
        None
    }
}

/// Opens a native OS Open-File dialog allowing selecting one or multiple files.
pub fn pick_open_files(title: &str, filter_desc: &str, filter_pattern: &str) -> Vec<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let title = title.to_string();
        let filter_desc = filter_desc.to_string();
        let filter_pattern = filter_pattern.to_string();
        std::thread::spawn(move || {
            use std::ffi::OsString;
            use std::os::windows::ffi::OsStringExt;
            use windows_sys::Win32::System::Com::{
                CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED,
            };
            use windows_sys::Win32::UI::Controls::Dialogs::{
                GetOpenFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR,
                OFN_PATHMUSTEXIST, OPENFILENAMEW,
            };

            const OFN_ALLOWMULTISELECT: u32 = 0x0000_0200;
            let hr = unsafe { CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32) };
            let mut filter_w: Vec<u16> = Vec::new();
            filter_w.extend(filter_desc.encode_utf16());
            filter_w.push(0);
            filter_w.extend(filter_pattern.encode_utf16());
            filter_w.push(0);
            filter_w.extend("Все файлы (*.*)".encode_utf16());
            filter_w.push(0);
            filter_w.extend("*.*".encode_utf16());
            filter_w.push(0);
            filter_w.push(0);

            let title_w: Vec<u16> = title.encode_utf16().chain(Some(0)).collect();
            let mut file_buf = vec![0u16; 32768];

            let mut ofn: OPENFILENAMEW = unsafe { std::mem::zeroed() };
            ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
            ofn.lpstrFilter = filter_w.as_ptr();
            ofn.lpstrFile = file_buf.as_mut_ptr();
            ofn.nMaxFile = file_buf.len() as u32;
            ofn.lpstrTitle = title_w.as_ptr();
            ofn.Flags = OFN_EXPLORER
                | OFN_ALLOWMULTISELECT
                | OFN_FILEMUSTEXIST
                | OFN_PATHMUSTEXIST
                | OFN_NOCHANGEDIR;

            let ok = unsafe { GetOpenFileNameW(&mut ofn) != 0 };
            if hr >= 0 {
                unsafe { CoUninitialize() };
            }
            if !ok {
                return Vec::new();
            }

            let mut parts: Vec<OsString> = Vec::new();
            let mut start = 0usize;
            while start < file_buf.len() {
                let rel_end = file_buf[start..].iter().position(|&c| c == 0).unwrap_or(0);
                if rel_end == 0 {
                    break;
                }
                parts.push(OsString::from_wide(&file_buf[start..start + rel_end]));
                start += rel_end + 1;
            }
            match parts.len() {
                0 => Vec::new(),
                1 => vec![PathBuf::from(&parts[0])],
                _ => {
                    let dir = PathBuf::from(&parts[0]);
                    parts[1..].iter().map(|name| dir.join(name)).collect()
                }
            }
        })
        .join()
        .unwrap_or_default()
    }
    #[cfg(not(target_os = "windows"))]
    {
        pick_open_file(title, filter_desc, filter_pattern).into_iter().collect()
    }
}

/// Opens a native OS Save-File dialog (Win32 `GetSaveFileNameW` on Windows).
pub fn pick_save_file(
    title: &str,
    default_name: &str,
    filter_desc: &str,
    filter_pattern: &str,
    default_ext: &str,
) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let title = title.to_string();
        let default_name = default_name.to_string();
        let filter_desc = filter_desc.to_string();
        let filter_pattern = filter_pattern.to_string();
        let default_ext = default_ext.to_string();
        std::thread::spawn(move || {
            use std::ffi::OsString;
            use std::os::windows::ffi::OsStringExt;
            use windows_sys::Win32::System::Com::{
                CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED,
            };
            use windows_sys::Win32::UI::Controls::Dialogs::{
                GetSaveFileNameW, OFN_EXPLORER, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT,
                OPENFILENAMEW,
            };

            let hr = unsafe { CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32) };
            let mut filter_w: Vec<u16> = Vec::new();
            filter_w.extend(filter_desc.encode_utf16());
            filter_w.push(0);
            filter_w.extend(filter_pattern.encode_utf16());
            filter_w.push(0);
            filter_w.push(0);

            let title_w: Vec<u16> = title.encode_utf16().chain(Some(0)).collect();
            let ext_w: Vec<u16> = default_ext.encode_utf16().chain(Some(0)).collect();
            let mut file_buf = vec![0u16; 4096];
            for (i, ch) in default_name.encode_utf16().take(file_buf.len() - 1).enumerate() {
                file_buf[i] = ch;
            }

            let mut ofn: OPENFILENAMEW = unsafe { std::mem::zeroed() };
            ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
            ofn.lpstrFilter = filter_w.as_ptr();
            ofn.lpstrFile = file_buf.as_mut_ptr();
            ofn.nMaxFile = file_buf.len() as u32;
            ofn.lpstrTitle = title_w.as_ptr();
            ofn.lpstrDefExt = ext_w.as_ptr();
            ofn.Flags = OFN_EXPLORER | OFN_OVERWRITEPROMPT | OFN_NOCHANGEDIR;

            let ok = unsafe { GetSaveFileNameW(&mut ofn) != 0 };
            if hr >= 0 {
                unsafe { CoUninitialize() };
            }
            if !ok {
                return None;
            }
            let end = file_buf.iter().position(|&c| c == 0).unwrap_or(file_buf.len());
            let os = OsString::from_wide(&file_buf[..end]);
            Some(PathBuf::from(os))
        })
        .join()
        .ok()
        .flatten()
    }
    #[cfg(target_os = "macos")]
    {
        let _ = (filter_desc, filter_pattern, default_ext);
        let prompt = escape_applescript_str(title);
        let def = escape_applescript_str(default_name);
        let script = format!(
            "POSIX path of (choose file name with prompt \"{prompt}\" default name \"{def}\")"
        );
        run_osascript_path(&script)
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = (title, default_name, filter_desc, filter_pattern, default_ext);
        None
    }
}

/// Opens a directory in the OS file manager (Windows Explorer / xdg-open / Finder).
pub fn open_directory_in_shell(dir: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

        let op: Vec<u16> = "open\0".encode_utf16().collect();
        let target: Vec<u16> = dir
            .to_string_lossy()
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let rc = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                op.as_ptr(),
                target.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        } as isize;
        if rc <= 32 {
            return Err(format!("ShellExecuteW вернул код {rc}"));
        }
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(dir)
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    #[cfg(target_os = "linux")]
    {
        std::process::Command::new("xdg-open")
            .arg(dir)
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = dir;
        Err("Открытие проводника недоступно на мобильной ОС".into())
    }
}

/// Opens a file with the OS default application (ShellExecuteW / xdg-open / open).
pub fn open_file_in_shell(path: &Path) -> Result<(), String> {
    open_directory_in_shell(path)
}

/// Opens an HTTP/HTTPS URL in the OS default web browser.
pub fn open_url_in_browser(url: &str) -> Result<(), String> {
    let trimmed = url.trim();
    if !(trimmed.starts_with("https://") || trimmed.starts_with("http://")) {
        return Err("Некорректный адрес ссылки".into());
    }
    open_directory_in_shell(Path::new(trimmed))
}

/// Opens a native OS folder selection dialog (Win32 `SHBrowseForFolderW` on Windows).
pub fn pick_folder(title: &str) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        use std::ffi::OsString;
        use std::os::windows::ffi::OsStringExt;
        use windows_sys::Win32::System::Com::CoTaskMemFree;
        use windows_sys::Win32::UI::Shell::{
            SHBrowseForFolderW, SHGetPathFromIDListW, BROWSEINFOW,
        };

        const BIF_RETURNONLYFSDIRS: u32 = 0x0001;
        const BIF_NEWDIALOGSTYLE: u32 = 0x0040;

        let title_w: Vec<u16> = title.encode_utf16().chain(Some(0)).collect();
        let mut bi: BROWSEINFOW = unsafe { std::mem::zeroed() };
        bi.lpszTitle = title_w.as_ptr();
        bi.ulFlags = BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE;

        let pidl = unsafe { SHBrowseForFolderW(&mut bi) };
        if pidl.is_null() {
            return None;
        }
        let mut path_buf = vec![0u16; 4096];
        let ok = unsafe { SHGetPathFromIDListW(pidl, path_buf.as_mut_ptr()) != 0 };
        unsafe {
            CoTaskMemFree(pidl.cast());
        }
        if !ok {
            return None;
        }
        let end = path_buf.iter().position(|&c| c == 0).unwrap_or(path_buf.len());
        if end == 0 {
            return None;
        }
        Some(PathBuf::from(OsString::from_wide(&path_buf[..end])))
    }
    #[cfg(target_os = "macos")]
    {
        let prompt = escape_applescript_str(title);
        let script = format!("POSIX path of (choose folder with prompt \"{prompt}\")");
        run_osascript_path(&script)
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = title;
        None
    }
}
