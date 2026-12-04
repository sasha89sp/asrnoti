use crate::{push_platform_event, HotkeyStatus, PlatformEvent};

/// Starts the Windows global hotkey listener thread for:
/// - `Ctrl+Alt+Space`: Toggle voice capture
/// - `Ctrl+Alt+H`: Focus main window / history
/// - `Ctrl+Alt+V`: Re-paste last transcribed text into active window
/// Returns registration status including explicit conflict diagnostics (BUGS.md [WIN-001]).
pub fn start_windows_hotkeys() -> HotkeyStatus {
    #[cfg(target_os = "windows")]
    {
        use std::sync::mpsc;
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, VK_H, VK_SPACE,
            VK_V,
        };
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetMessageW, MSG, WM_HOTKEY};

        const HK_TOGGLE_REC: i32 = 1;
        const HK_FOCUS_HISTORY: i32 = 2;
        const HK_REPASTE: i32 = 3;

        let (tx, rx) = mpsc::channel();
        let _ = std::thread::Builder::new()
            .name("voicenote-win-hotkeys".into())
            .spawn(move || {
                let mods = MOD_CONTROL | MOD_ALT | MOD_NOREPEAT;
                let ok_rec = unsafe {
                    RegisterHotKey(std::ptr::null_mut(), HK_TOGGLE_REC, mods, VK_SPACE as u32) != 0
                };
                let ok_hist = unsafe {
                    RegisterHotKey(std::ptr::null_mut(), HK_FOCUS_HISTORY, mods, VK_H as u32) != 0
                };
                let ok_paste = unsafe {
                    RegisterHotKey(std::ptr::null_mut(), HK_REPASTE, mods, VK_V as u32) != 0
                };

                let mut conflicts = Vec::new();
                if !ok_rec {
                    conflicts.push("Ctrl+Alt+Space");
                }
                if !ok_hist {
                    conflicts.push("Ctrl+Alt+H");
                }
                if !ok_paste {
                    conflicts.push("Ctrl+Alt+V");
                }

                let status = if conflicts.is_empty() {
                    HotkeyStatus {
                        registered: true,
                        summary: "Ctrl+Alt+Space · Ctrl+Alt+H · Ctrl+Alt+V активны".into(),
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
                            HK_TOGGLE_REC => push_platform_event(PlatformEvent::ToggleRecording),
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
        HotkeyStatus {
            registered: false,
            summary: "Глобальные хоткеи доступны только на Windows".into(),
        }
    }
}
