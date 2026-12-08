use crate::HotkeyStatus;
#[cfg(target_os = "windows")]
use crate::{push_platform_event, PlatformEvent};
#[cfg(target_os = "windows")]
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use voicenote_core::HotkeyConfig;

#[cfg(target_os = "windows")]
static HOTKEY_THREAD_ID: AtomicU32 = AtomicU32::new(0);
#[cfg(target_os = "windows")]
static PTT_ACTIVE: AtomicBool = AtomicBool::new(false);
#[cfg(target_os = "windows")]
static PTT_CLIP_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Parses a human-readable Windows hotkey string (e.g. `"Ctrl + Alt + Space"`, `"Ctrl+Shift+R"`, `"Alt+F9"`)
/// into `(modifiers_mask, virtual_key_code)`.
pub fn parse_hotkey_chord(spec: &str) -> Option<(u32, u32)> {
    const MOD_ALT_BIT: u32 = 0x0001;
    const MOD_CTRL_BIT: u32 = 0x0002;
    const MOD_SHIFT_BIT: u32 = 0x0004;
    const MOD_WIN_BIT: u32 = 0x0008;
    const MOD_NOREPEAT_BIT: u32 = 0x4000;

    let mut mods = MOD_NOREPEAT_BIT;
    let mut vk: Option<u32> = None;

    for raw in spec.split('+') {
        let tok = raw.trim().to_ascii_uppercase();
        match tok.as_str() {
            "CTRL" | "CONTROL" => mods |= MOD_CTRL_BIT,
            "ALT" => mods |= MOD_ALT_BIT,
            "SHIFT" => mods |= MOD_SHIFT_BIT,
            "WIN" | "SUPER" | "META" => mods |= MOD_WIN_BIT,
            "SPACE" => vk = Some(0x20),
            "ESC" | "ESCAPE" => vk = Some(0x1B),
            "ENTER" | "RETURN" => vk = Some(0x0D),
            "TAB" => vk = Some(0x09),
            "INSERT" | "INS" => vk = Some(0x2D),
            s if s.starts_with('F') && s.len() <= 3 => {
                if let Ok(n) = s[1..].parse::<u32>() {
                    if (1..=12).contains(&n) {
                        vk = Some(0x6F + n);
                    }
                }
            }
            s if s.len() == 1 => {
                let b = s.as_bytes()[0];
                if b.is_ascii_alphanumeric() {
                    vk = Some(u32::from(b));
                }
            }
            _ => {}
        }
    }
    vk.map(|code| (mods, code))
}

/// Starts or reloads the Windows global hotkey listener using user-configured `HotkeyConfig`.
pub fn start_windows_hotkeys(cfg: &HotkeyConfig) -> HotkeyStatus {
    #[cfg(target_os = "windows")]
    {
        use std::sync::mpsc;
        use windows_sys::Win32::System::Threading::GetCurrentThreadId;
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            GetAsyncKeyState, RegisterHotKey, UnregisterHotKey,
        };
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetMessageW, PostThreadMessageW, MSG, WM_HOTKEY, WM_QUIT,
        };

        const HK_TOGGLE_REC: i32 = 1;
        const HK_FOCUS_HISTORY: i32 = 2;
        const HK_REPASTE: i32 = 3;
        const HK_DICTATE_CLIPBOARD: i32 = 4;

        // Cleanly stop any previous hotkey listener thread before re-registering.
        let prev_tid = HOTKEY_THREAD_ID.swap(0, Ordering::SeqCst);
        if prev_tid != 0 {
            unsafe {
                PostThreadMessageW(prev_tid, WM_QUIT, 0, 0);
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }

        let primary = parse_hotkey_chord(&cfg.primary).unwrap_or((0x4003, 0x20));
        let dictate_clip = parse_hotkey_chord(&cfg.dictate_clipboard).unwrap_or((0x4003, 0x44));
        let secondary = parse_hotkey_chord(&cfg.secondary_history).unwrap_or((0x4003, 0x48));
        let paste = parse_hotkey_chord(&cfg.paste_last).unwrap_or((0x4003, 0x56));
        let push_to_talk = cfg.primary_push_to_talk;
        let clip_push_to_talk = cfg.dictate_clipboard_push_to_talk;
        let labels = (
            cfg.primary.clone(),
            cfg.dictate_clipboard.clone(),
            cfg.secondary_history.clone(),
            cfg.paste_last.clone(),
        );

        let (tx, rx) = mpsc::channel();
        let _ = std::thread::Builder::new()
            .name("voicenote-win-hotkeys".into())
            .spawn(move || {
                let tid = unsafe { GetCurrentThreadId() };
                HOTKEY_THREAD_ID.store(tid, Ordering::SeqCst);

                let ok_rec = unsafe {
                    RegisterHotKey(std::ptr::null_mut(), HK_TOGGLE_REC, primary.0, primary.1) != 0
                };
                let ok_clip = unsafe {
                    RegisterHotKey(
                        std::ptr::null_mut(),
                        HK_DICTATE_CLIPBOARD,
                        dictate_clip.0,
                        dictate_clip.1,
                    ) != 0
                };
                let ok_hist = unsafe {
                    RegisterHotKey(
                        std::ptr::null_mut(),
                        HK_FOCUS_HISTORY,
                        secondary.0,
                        secondary.1,
                    ) != 0
                };
                let ok_paste = unsafe {
                    RegisterHotKey(std::ptr::null_mut(), HK_REPASTE, paste.0, paste.1) != 0
                };

                let mut conflicts = Vec::new();
                if !ok_rec {
                    conflicts.push(labels.0.as_str());
                }
                if !ok_clip {
                    conflicts.push(labels.1.as_str());
                }
                if !ok_hist {
                    conflicts.push(labels.2.as_str());
                }
                if !ok_paste {
                    conflicts.push(labels.3.as_str());
                }

                let status = if conflicts.is_empty() {
                    HotkeyStatus {
                        registered: true,
                        summary: format!(
                            "{} · {} · {} · {} активны",
                            labels.0, labels.1, labels.2, labels.3
                        ),
                    }
                } else {
                    HotkeyStatus {
                        registered: false,
                        summary: format!(
                            "Конфликт хоткея ОС ({}) — занят другой программой",
                            conflicts.join(", ")
                        ),
                    }
                };
                let _ = tx.send(status);

                let mut msg: MSG = unsafe { std::mem::zeroed() };
                while unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) } > 0 {
                    if msg.message == WM_HOTKEY {
                        match msg.wParam as i32 {
                            HK_TOGGLE_REC => {
                                if push_to_talk {
                                    if !PTT_ACTIVE.swap(true, Ordering::SeqCst) {
                                        push_platform_event(PlatformEvent::StartRecording);
                                        let vk = primary.1 as i32;
                                        std::thread::spawn(move || {
                                            std::thread::sleep(std::time::Duration::from_millis(120));
                                            while unsafe { GetAsyncKeyState(vk) } < 0 {
                                                std::thread::sleep(std::time::Duration::from_millis(30));
                                            }
                                            PTT_ACTIVE.store(false, Ordering::SeqCst);
                                            push_platform_event(PlatformEvent::StopRecording);
                                        });
                                    }
                                } else {
                                    push_platform_event(PlatformEvent::ToggleRecording);
                                }
                            }
                            HK_DICTATE_CLIPBOARD => {
                                if clip_push_to_talk {
                                    if !PTT_CLIP_ACTIVE.swap(true, Ordering::SeqCst) {
                                        push_platform_event(PlatformEvent::StartClipboardDictation);
                                        let vk = dictate_clip.1 as i32;
                                        std::thread::spawn(move || {
                                            std::thread::sleep(std::time::Duration::from_millis(120));
                                            while unsafe { GetAsyncKeyState(vk) } < 0 {
                                                std::thread::sleep(std::time::Duration::from_millis(30));
                                            }
                                            PTT_CLIP_ACTIVE.store(false, Ordering::SeqCst);
                                            push_platform_event(PlatformEvent::StopClipboardDictation);
                                        });
                                    }
                                } else {
                                    push_platform_event(PlatformEvent::ToggleClipboardDictation);
                                }
                            }
                            HK_FOCUS_HISTORY => {
                                push_platform_event(PlatformEvent::FocusMainWindow)
                            }
                            HK_REPASTE => {
                                push_platform_event(PlatformEvent::RepasteLastTranscript)
                            }
                            _ => {}
                        }
                    }
                }

                unsafe {
                    if ok_rec {
                        UnregisterHotKey(std::ptr::null_mut(), HK_TOGGLE_REC);
                    }
                    if ok_clip {
                        UnregisterHotKey(std::ptr::null_mut(), HK_DICTATE_CLIPBOARD);
                    }
                    if ok_hist {
                        UnregisterHotKey(std::ptr::null_mut(), HK_FOCUS_HISTORY);
                    }
                    if ok_paste {
                        UnregisterHotKey(std::ptr::null_mut(), HK_REPASTE);
                    }
                }
            });

        rx.recv().unwrap_or_else(|_| HotkeyStatus {
            registered: false,
            summary: "Не удалось запустить поток хоткеев".into(),
        })
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = cfg;
        HotkeyStatus {
            registered: false,
            summary: "Глобальные хоткеи доступны только на Windows".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_custom_hotkey_chords() {
        let (mods, vk) = parse_hotkey_chord("Ctrl + Shift + R").unwrap();
        assert_eq!(vk, u32::from(b'R'));
        assert_ne!(mods & 0x0002, 0);
        assert_ne!(mods & 0x0004, 0);
        assert_eq!(parse_hotkey_chord("Alt + F9").unwrap().1, 0x78);
    }
}
