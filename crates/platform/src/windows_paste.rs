/// Captures the currently focused foreground window handle before recording starts.
pub fn capture_foreground_window() -> isize {
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
        let hwnd = unsafe { GetForegroundWindow() };
        hwnd as isize
    }
    #[cfg(not(target_os = "windows"))]
    {
        0
    }
}

/// Copies UTF-8 text into the native system clipboard (Windows `CF_UNICODETEXT`).
pub fn copy_text_to_clipboard(text: &str) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        use std::ptr::null_mut;
        use windows_sys::Win32::Foundation::GlobalFree;
        use windows_sys::Win32::System::DataExchange::{
            CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
        };
        use windows_sys::Win32::System::Memory::{
            GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE,
        };

        const CF_UNICODETEXT_FMT: u32 = 13;
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let byte_len = wide.len() * std::mem::size_of::<u16>();

        unsafe {
            if OpenClipboard(null_mut()) == 0 {
                return Err("Не удалось открыть буфер обмена Windows".into());
            }
            EmptyClipboard();
            let hmem = GlobalAlloc(GMEM_MOVEABLE, byte_len);
            if hmem.is_null() {
                CloseClipboard();
                return Err("Не удалось выделить память буфера обмена".into());
            }
            let ptr = GlobalLock(hmem) as *mut u16;
            if ptr.is_null() {
                GlobalFree(hmem);
                CloseClipboard();
                return Err("GlobalLock failed".into());
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
            GlobalUnlock(hmem);
            if SetClipboardData(CF_UNICODETEXT_FMT, hmem).is_null() {
                GlobalFree(hmem);
                CloseClipboard();
                return Err("SetClipboardData failed".into());
            }
            CloseClipboard();
        }
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        use std::io::Write;
        use std::process::{Command, Stdio};
        let mut child = Command::new("pbcopy")
            .stdin(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Не удалось запустить pbcopy: {e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(text.as_bytes())
                .map_err(|e| format!("Ошибка записи в pbcopy: {e}"))?;
        }
        let status = child
            .wait()
            .map_err(|e| format!("Ошибка ожидания pbcopy: {e}"))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("pbcopy завершился с кодом {status}"))
        }
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = text;
        Ok(())
    }
}

/// Copies text to clipboard or types directly (`KEYEVENTF_UNICODE`), restores focus to `hwnd_raw`,
/// and optionally preserves/restores prior clipboard text (`protect_clipboard`).
pub fn paste_into_window_with_options(
    hwnd_raw: isize,
    text: &str,
    direct_input: bool,
    protect_clipboard: bool,
) -> Result<(), String> {
    if text.is_empty() {
        return Ok(());
    }

    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
            KEYEVENTF_UNICODE, VK_CONTROL, VK_V,
        };
        use windows_sys::Win32::UI::WindowsAndMessaging::SetForegroundWindow;

        if direct_input {
            focus_hwnd(hwnd_raw);
            let mut batch: Vec<INPUT> = Vec::with_capacity(200);
            for unit in text.encode_utf16() {
                if unit == b'\n' as u16 {
                    // Send Enter directly so multiline transcripts keep line breaks
                    for flags in [0u32, KEYEVENTF_KEYUP] {
                        batch.push(INPUT {
                            r#type: INPUT_KEYBOARD,
                            Anonymous: INPUT_0 {
                                ki: KEYBDINPUT {
                                    wVk: 0x0D,
                                    wScan: 0,
                                    dwFlags: flags,
                                    time: 0,
                                    dwExtraInfo: 0,
                                },
                            },
                        });
                    }
                } else {
                    for flags in [KEYEVENTF_UNICODE, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP] {
                        batch.push(INPUT {
                            r#type: INPUT_KEYBOARD,
                            Anonymous: INPUT_0 {
                                ki: KEYBDINPUT {
                                    wVk: 0,
                                    wScan: unit,
                                    dwFlags: flags,
                                    time: 0,
                                    dwExtraInfo: 0,
                                },
                            },
                        });
                    }
                }
                if batch.len() >= 180 {
                    let _ = unsafe {
                        SendInput(
                            batch.len() as u32,
                            batch.as_ptr(),
                            std::mem::size_of::<INPUT>() as i32,
                        )
                    };
                    batch.clear();
                }
            }
            if !batch.is_empty() {
                let sent = unsafe {
                    SendInput(
                        batch.len() as u32,
                        batch.as_ptr(),
                        std::mem::size_of::<INPUT>() as i32,
                    )
                };
                if sent == 0 {
                    return Err("Не удалось отправить прямой ввод текста в активное окно".into());
                }
            }
            return Ok(());
        }

        let previous_clip = if protect_clipboard {
            read_clipboard_text_windows()
        } else {
            None
        };

        copy_text_to_clipboard(text)?;
        focus_hwnd(hwnd_raw);

        let make_key = |vk: u16, flags: u32| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        let inputs = [
            make_key(VK_CONTROL, 0),
            make_key(VK_V, 0),
            make_key(VK_V, KEYEVENTF_KEYUP),
            make_key(VK_CONTROL, KEYEVENTF_KEYUP),
        ];
        let sent = unsafe {
            SendInput(
                inputs.len() as u32,
                inputs.as_ptr(),
                std::mem::size_of::<INPUT>() as i32,
            )
        };
        if let Some(prev) = previous_clip {
            std::thread::sleep(std::time::Duration::from_millis(180));
            let _ = copy_text_to_clipboard(&prev);
        }
        if sent as usize != inputs.len() {
            return Err("Не удалось отправить Ctrl+V в активное окно".into());
        }
        let _ = SetForegroundWindow;
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (hwnd_raw, direct_input, protect_clipboard);
        Ok(())
    }
}

/// Copies text to clipboard, restores focus to `hwnd_raw`, and dispatches `Ctrl+V` via `SendInput`.
pub fn paste_into_window(hwnd_raw: isize, text: &str) -> Result<(), String> {
    paste_into_window_with_options(hwnd_raw, text, false, false)
}

#[cfg(target_os = "windows")]
fn focus_hwnd(hwnd_raw: isize) {
    use windows_sys::Win32::UI::WindowsAndMessaging::SetForegroundWindow;
    if hwnd_raw != 0 {
        let hwnd = hwnd_raw as *mut core::ffi::c_void;
        unsafe {
            SetForegroundWindow(hwnd);
        }
        std::thread::sleep(std::time::Duration::from_millis(45));
    }
}

/// Rich clipboard payload returning both plain text (`CF_UNICODETEXT`) and optional `CF_HTML`.
#[derive(Debug, Clone, Default)]
pub struct ClipboardRichPayload {
    pub text: Option<String>,
    pub html: Option<String>,
}

/// Reads plain text and optional `HTML Format` (`CF_HTML`) from the OS clipboard.
pub fn read_rich_clipboard_payload() -> ClipboardRichPayload {
    let table = read_table_clipboard_payload();
    ClipboardRichPayload {
        text: table.text,
        html: table.html,
    }
}

/// Rich clipboard payload for spreadsheet paste: detects whether the clipboard originated
/// from a spreadsheet application (LibreOffice Calc, Excel, Google Sheets) and extracts `CF_HTML`.
#[derive(Debug, Clone, Default)]
pub struct ClipboardTablePayload {
    pub text: Option<String>,
    pub html: Option<String>,
    pub is_spreadsheet_source: bool,
}

/// Reads plain text, optional `HTML Format`, and spreadsheet-source metadata from the OS clipboard.
pub fn read_table_clipboard_payload() -> ClipboardTablePayload {
    #[cfg(target_os = "windows")]
    {
        read_table_clipboard_windows()
    }
    #[cfg(not(target_os = "windows"))]
    {
        ClipboardTablePayload {
            text: read_text_from_clipboard(),
            html: None,
            is_spreadsheet_source: false,
        }
    }
}

#[cfg(target_os = "windows")]
fn read_table_clipboard_windows() -> ClipboardTablePayload {
    use std::ptr::null_mut;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EnumClipboardFormats, GetClipboardData, GetClipboardFormatNameW,
        OpenClipboard,
    };
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};

    const CF_UNICODETEXT_FMT: u32 = 13;
    let mut payload = ClipboardTablePayload::default();

    unsafe {
        if OpenClipboard(null_mut()) == 0 {
            return payload;
        }

        // 1. Read CF_UNICODETEXT
        let text_handle = GetClipboardData(CF_UNICODETEXT_FMT);
        if !text_handle.is_null() {
            let byte_size = GlobalSize(text_handle);
            let ptr = GlobalLock(text_handle) as *const u16;
            if !ptr.is_null() && byte_size >= 2 {
                let raw = std::slice::from_raw_parts(ptr, byte_size / 2);
                let nul_pos = raw.iter().position(|&c| c == 0).unwrap_or(raw.len());
                payload.text = Some(String::from_utf16_lossy(&raw[..nul_pos]));
            }
            if !ptr.is_null() {
                GlobalUnlock(text_handle);
            }
        }

        // 2. Enumerate registered clipboard formats to detect LibreOffice Calc / Excel / Sheets & HTML Format
        let mut html_fmt: u32 = 0;
        let mut fmt = EnumClipboardFormats(0);
        let mut name_buf = [0u16; 128];
        while fmt != 0 {
            let len = GetClipboardFormatNameW(fmt, name_buf.as_mut_ptr(), name_buf.len() as i32);
            if len > 0 {
                let name = String::from_utf16_lossy(&name_buf[..len as usize]);
                let low = name.to_ascii_lowercase();
                if low == "html format" {
                    html_fmt = fmt;
                } else if low == "biff8"
                    || low == "biff12"
                    || low == "csv"
                    || low == "sylk"
                    || low == "dif"
                    || low.contains("xml spreadsheet")
                    || low.contains("star object descriptor")
                    || low.contains("star embed source")
                    || low.contains("openoffice")
                    || low.contains("libreoffice")
                {
                    payload.is_spreadsheet_source = true;
                }
            }
            fmt = EnumClipboardFormats(fmt);
        }

        // 3. Read CF_HTML (UTF-8) if available
        if html_fmt != 0 {
            let html_handle = GetClipboardData(html_fmt);
            if !html_handle.is_null() {
                let byte_size = GlobalSize(html_handle);
                let ptr = GlobalLock(html_handle) as *const u8;
                if !ptr.is_null() && byte_size > 0 {
                    let raw = std::slice::from_raw_parts(ptr, byte_size);
                    let nul_pos = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
                    let html = String::from_utf8_lossy(&raw[..nul_pos]).into_owned();
                    let low = html.to_ascii_lowercase();
                    if low.contains("<table") && low.contains("<tr") && (low.contains("<td") || low.contains("<th")) {
                        payload.is_spreadsheet_source = true;
                    }
                    payload.html = Some(html);
                }
                if !ptr.is_null() {
                    GlobalUnlock(html_handle);
                }
            }
        }

        CloseClipboard();
    }
    payload
}

/// Reads UTF-8 text from the native system clipboard (Windows `CF_UNICODETEXT`).
pub fn read_text_from_clipboard() -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        read_clipboard_text_windows()
    }
    #[cfg(target_os = "macos")]
    {
        let out = std::process::Command::new("pbpaste").output().ok()?;
        if out.status.success() {
            Some(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            None
        }
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        None
    }
}

#[cfg(target_os = "windows")]
fn read_clipboard_text_windows() -> Option<String> {
    use std::ptr::null_mut;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, GetClipboardData, OpenClipboard,
    };
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};

    const CF_UNICODETEXT_FMT: u32 = 13;
    unsafe {
        if OpenClipboard(null_mut()) == 0 {
            return None;
        }
        let handle = GetClipboardData(CF_UNICODETEXT_FMT);
        if handle.is_null() {
            CloseClipboard();
            return None;
        }
        let byte_size = GlobalSize(handle);
        let ptr = GlobalLock(handle) as *const u16;
        let out = if ptr.is_null() || byte_size < 2 {
            None
        } else {
            let max_units = byte_size / 2;
            let raw = std::slice::from_raw_parts(ptr, max_units);
            let nul_pos = raw.iter().position(|&c| c == 0).unwrap_or(raw.len());
            Some(String::from_utf16_lossy(&raw[..nul_pos]))
        };
        if !ptr.is_null() {
            GlobalUnlock(handle);
        }
        CloseClipboard();
        out
    }
}

/// Sends `Shift + Left` `count` times on Windows to visually re-select a freshly pasted formatted span.
pub fn send_shift_left_keys(count: usize) {
    if count == 0 {
        return;
    }
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
            KEYEVENTF_KEYUP, VK_LEFT, VK_SHIFT,
        };
        let n = count.min(256);
        let make_key = |vk: u16, flags: u32| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        let mut inputs = Vec::with_capacity(n * 2 + 2);
        inputs.push(make_key(VK_SHIFT, 0));
        for _ in 0..n {
            inputs.push(make_key(VK_LEFT, KEYEVENTF_EXTENDEDKEY));
            inputs.push(make_key(VK_LEFT, KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP));
        }
        inputs.push(make_key(VK_SHIFT, KEYEVENTF_KEYUP));
        unsafe {
            let _ = SendInput(
                inputs.len() as u32,
                inputs.as_ptr(),
                std::mem::size_of::<INPUT>() as i32,
            );
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = count;
    }
}
