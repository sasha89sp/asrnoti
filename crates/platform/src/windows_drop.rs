//! Native Win32 Drag & Drop (`WM_DROPFILES`) target across all visible AsrQ windows.

/// Enables Windows Explorer drag-and-drop on visible top-level windows belonging to the
/// current AsrQ process. Revokes any default OLE `IDropTarget` registered by winit so
/// `WM_DROPFILES` works reliably for both files and folders, including AI Studio drops.
pub fn install_windows_drop_target() {
    #[cfg(target_os = "windows")]
    {
        win_impl::install_drop_targets();
    }
}

#[cfg(target_os = "windows")]
mod win_impl {
    use crate::{push_platform_event, PlatformEvent};
    use std::collections::HashMap;
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::path::PathBuf;
    use std::sync::{Mutex, OnceLock};
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::Ole::RevokeDragDrop;
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallWindowProcW, ChangeWindowMessageFilterEx, DefWindowProcW, EnumWindows,
        GetWindowLongPtrW, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
        SetWindowLongPtrW, CHANGEFILTERSTRUCT, GWLP_WNDPROC, GWL_EXSTYLE, MSGFLT_ALLOW,
        WM_DROPFILES, WNDPROC, WS_EX_TOOLWINDOW,
    };

    const WM_COPYGLOBALDATA: u32 = 0x0049;
    const WM_COPYDATA_MSG: u32 = 0x004A;

    static SUBCLASSED_PROCS: OnceLock<Mutex<HashMap<isize, isize>>> = OnceLock::new();

    fn procs_map() -> &'static Mutex<HashMap<isize, isize>> {
        SUBCLASSED_PROCS.get_or_init(|| Mutex::new(HashMap::new()))
    }

    pub(super) fn install_drop_targets() {
        let hwnds = find_own_drop_hwnds();
        if hwnds.is_empty() {
            return;
        }
        let target_fn = drop_subclass_proc as *const () as isize;
        let Ok(mut map) = procs_map().lock() else {
            return;
        };
        for hwnd in hwnds {
            let hwnd_val = hwnd as isize;
            if map.contains_key(&hwnd_val) {
                continue;
            }
            unsafe {
                // Winit registers an OLE IDropTarget on its windows, which blocks Explorer's
                // WM_DROPFILES fallback unless explicitly revoked first.
                let _ = RevokeDragDrop(hwnd);
                let mut cfs = CHANGEFILTERSTRUCT {
                    cbSize: std::mem::size_of::<CHANGEFILTERSTRUCT>() as u32,
                    ExtStatus: 0,
                };
                let _ = ChangeWindowMessageFilterEx(hwnd, WM_DROPFILES, MSGFLT_ALLOW, &mut cfs);
                let _ = ChangeWindowMessageFilterEx(hwnd, WM_COPYGLOBALDATA, MSGFLT_ALLOW, &mut cfs);
                let _ = ChangeWindowMessageFilterEx(hwnd, WM_COPYDATA_MSG, MSGFLT_ALLOW, &mut cfs);
                DragAcceptFiles(hwnd, 1);

                let prev = SetWindowLongPtrW(hwnd, GWLP_WNDPROC, target_fn);
                if prev != 0 && prev != target_fn {
                    map.insert(hwnd_val, prev);
                }
            }
        }
    }

    fn find_own_drop_hwnds() -> Vec<HWND> {
        struct SearchCtx {
            pid: u32,
            found: Vec<HWND>,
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
                if title.contains("Задачи") && !title.contains("AsrQ") {
                    return 1;
                }
                ctx.found.push(hwnd);
            }
            1
        }

        let mut ctx = SearchCtx {
            pid: unsafe { GetCurrentProcessId() },
            found: Vec::new(),
        };
        unsafe {
            EnumWindows(Some(enum_cb), (&mut ctx as *mut SearchCtx) as LPARAM);
        }
        ctx.found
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
        let orig = procs_map()
            .lock()
            .ok()
            .and_then(|m| m.get(&(hwnd as isize)).copied())
            .unwrap_or(0);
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
            if path.is_dir() {
                push_platform_event(PlatformEvent::DroppedFolder(path));
                continue;
            }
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
                "md" | "markdown" => {
                    push_platform_event(PlatformEvent::IncomingMarkdownFile(path));
                }
                _ => {
                    push_platform_event(PlatformEvent::AttachDroppedFile(path));
                }
            }
        }
        DragFinish(hdrop);
    }
}
