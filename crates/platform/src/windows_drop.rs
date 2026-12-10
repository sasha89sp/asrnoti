//! Native Win32 Drag & Drop (`WM_DROPFILES`) target for the main VoiceNote window.

/// Enables Windows Explorer drag-and-drop on the current process's VoiceNote window.
/// Audio files trigger transcription, `.jex` archives trigger Joplin import, and other files
/// attach as resources to the currently selected note.
pub fn install_windows_drop_target() {
    #[cfg(target_os = "windows")]
    {
        win_impl::install_drop_target();
    }
}

#[cfg(target_os = "windows")]
mod win_impl {
    use crate::{push_platform_event, PlatformEvent};
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicIsize, Ordering};
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallWindowProcW, DefWindowProcW, EnumWindows, GetWindowLongPtrW, GetWindowTextW,
        GetWindowThreadProcessId, IsWindowVisible, SetWindowLongPtrW, GWLP_WNDPROC, GWL_EXSTYLE,
        WM_DROPFILES, WNDPROC, WS_EX_TOOLWINDOW,
    };

    static SUBCLASSED_HWND: AtomicIsize = AtomicIsize::new(0);
    static ORIG_WNDPROC: AtomicIsize = AtomicIsize::new(0);

    pub(super) fn install_drop_target() {
        let Some(hwnd) = find_own_main_hwnd() else {
            return;
        };
        let hwnd_val = hwnd as isize;
        if SUBCLASSED_HWND.load(Ordering::SeqCst) == hwnd_val {
            return;
        }
        unsafe {
            DragAcceptFiles(hwnd, 1);
            let prev = SetWindowLongPtrW(
                hwnd,
                GWLP_WNDPROC,
                drop_subclass_proc as *const () as isize,
            );
            if prev != 0 && prev != drop_subclass_proc as *const () as isize {
                ORIG_WNDPROC.store(prev, Ordering::SeqCst);
                SUBCLASSED_HWND.store(hwnd_val, Ordering::SeqCst);
            }
        }
    }

    fn find_own_main_hwnd() -> Option<HWND> {
        struct SearchCtx {
            pid: u32,
            found: HWND,
        }
        unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let ctx = &mut *(lparam as *mut SearchCtx);
            let mut wpid: u32 = 0;
            GetWindowThreadProcessId(hwnd, &mut wpid);
            if wpid != ctx.pid || IsWindowVisible(hwnd) == 0 {
                return 1;
            }
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            if (ex & (WS_EX_TOOLWINDOW as isize)) != 0 {
                return 1;
            }
            let mut buf = [0u16; 128];
            let len = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
            if len > 0 {
                let title = String::from_utf16_lossy(&buf[..len as usize]);
                if title == "VoiceNote"
                    || (title.contains("VoiceNote")
                        && !title.contains("Задачи")
                        && !title.contains("Tasks")
                        && !title.contains("Таблица")
                        && !title.contains("Table"))
                {
                    ctx.found = hwnd;
                    return 0;
                }
            }
            1
        }

        let mut ctx = SearchCtx {
            pid: unsafe { GetCurrentProcessId() },
            found: std::ptr::null_mut(),
        };
        unsafe {
            EnumWindows(Some(enum_cb), (&mut ctx as *mut SearchCtx) as LPARAM);
        }
        if ctx.found.is_null() {
            None
        } else {
            Some(ctx.found)
        }
    }

    unsafe extern "system" fn drop_subclass_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_DROPFILES {
            handle_drop(wparam as HDROP);
            return 0;
        }
        let orig = ORIG_WNDPROC.load(Ordering::SeqCst);
        if orig != 0 && orig != drop_subclass_proc as *const () as isize {
            let prev: WNDPROC = std::mem::transmute(orig);
            return CallWindowProcW(prev, hwnd, msg, wparam, lparam);
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    unsafe fn handle_drop(hdrop: HDROP) {
        let count = DragQueryFileW(hdrop, u32::MAX, std::ptr::null_mut(), 0);
        for i in 0..count {
            let needed = DragQueryFileW(hdrop, i, std::ptr::null_mut(), 0);
            if needed == 0 {
                continue;
            }
            let mut buf = vec![0u16; (needed as usize) + 1];
            let written = DragQueryFileW(hdrop, i, buf.as_mut_ptr(), buf.len() as u32);
            if written == 0 {
                continue;
            }
            let path = PathBuf::from(OsString::from_wide(&buf[..written as usize]));
            if !path.is_file() {
                continue;
            }
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            match ext.as_str() {
                "wav" | "ogg" | "mp3" | "m4a" | "flac" | "audio" => {
                    push_platform_event(PlatformEvent::IncomingAudioFile(path));
                }
                "jex" => {
                    push_platform_event(PlatformEvent::IncomingJexFile(path));
                }
                _ => {
                    push_platform_event(PlatformEvent::AttachDroppedFile(path));
                }
            }
        }
        DragFinish(hdrop);
    }
}
