#[cfg(target_os = "windows")]
use crate::{push_platform_event, PlatformEvent};
#[cfg(target_os = "windows")]
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

#[cfg(target_os = "windows")]
static TRAY_HWND: AtomicIsize = AtomicIsize::new(0);
#[cfg(target_os = "windows")]
static TRAY_ALIVE: AtomicBool = AtomicBool::new(false);

#[cfg(target_os = "windows")]
const WM_TRAY_SHUTDOWN_OFFSET: u32 = 102;

#[cfg(target_os = "windows")]
pub const VOICENOTE_COPYDATA_TAG: usize = 0x564E_4F54;

/// Cleanly removes the tray icon and exits the Win32 tray thread before self-update or shutdown.
pub fn shutdown_windows_tray() {
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::Foundation::HWND;
        use windows_sys::Win32::UI::Shell::{Shell_NotifyIconW, NIM_DELETE, NOTIFYICONDATAW};
        use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_USER};

        let raw_hwnd = TRAY_HWND.swap(0, Ordering::SeqCst);
        if raw_hwnd != 0 {
            let hwnd = raw_hwnd as HWND;
            unsafe {
                PostMessageW(hwnd, WM_USER + WM_TRAY_SHUTDOWN_OFFSET, 0, 0);
            }
            for _ in 0..25 {
                if !TRAY_ALIVE.load(Ordering::SeqCst) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            if TRAY_ALIVE.load(Ordering::SeqCst) {
                unsafe {
                    let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
                    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
                    nid.hWnd = hwnd;
                    nid.uID = 1;
                    Shell_NotifyIconW(NIM_DELETE, &nid);
                }
            }
        }
    }
}

/// Displays a native Win32 system-tray balloon notification (`NIF_INFO`).
pub fn show_tray_balloon(title: &str, body: &str) {
    #[cfg(target_os = "windows")]
    {
        use crate::windows_sys_ops::to_wide;
        use windows_sys::Win32::Foundation::HWND;
        use windows_sys::Win32::UI::Shell::{
            Shell_NotifyIconW, NIIF_INFO, NIF_INFO, NIM_MODIFY, NOTIFYICONDATAW,
        };

        let raw_hwnd = TRAY_HWND.load(Ordering::SeqCst);
        if raw_hwnd == 0 {
            return;
        }
        let hwnd = raw_hwnd as HWND;
        let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = 1;
        nid.uFlags = NIF_INFO;
        nid.dwInfoFlags = NIIF_INFO;
        for (dst, src) in nid.szInfoTitle.iter_mut().zip(to_wide(title).iter()) {
            *dst = *src;
        }
        for (dst, src) in nid.szInfo.iter_mut().zip(to_wide(body).iter()) {
            *dst = *src;
        }
        unsafe {
            Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (title, body);
    }
}

/// Spawns a native Win32 system tray icon (`Shell_NotifyIconW`) with left-click restore,
/// right-click popup menu, and `WM_COPYDATA` IPC receiver for single-instance deep links.
pub fn start_windows_tray() -> bool {
    #[cfg(target_os = "windows")]
    {
        use crate::windows_sys_ops::to_wide;
        use std::ptr::{null, null_mut};
        use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
        use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
        use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows_sys::Win32::UI::Shell::{
            Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE,
            NOTIFYICONDATAW,
        };
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu,
            DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, LoadIconW,
            PostQuitMessage, RegisterClassW, SetForegroundWindow, TrackPopupMenu,
            TranslateMessage, HWND_MESSAGE, IDI_APPLICATION, MF_SEPARATOR, MF_STRING, MSG,
            TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD, WM_CLOSE, WM_COPYDATA, WM_DESTROY,
            WM_LBUTTONUP, WM_RBUTTONUP, WM_USER, WNDCLASSW,
        };

        const WM_TRAY_CALLBACK: u32 = WM_USER + 101;
        const WM_TRAY_SHUTDOWN: u32 = WM_USER + WM_TRAY_SHUTDOWN_OFFSET;
        const CMD_OPEN: usize = 1001;
        const CMD_RECORD: usize = 1002;
        const CMD_SYNC: usize = 1003;
        const CMD_EXIT: usize = 1004;
        const CMD_WIDGET: usize = 1005;

        unsafe extern "system" fn tray_wnd_proc(
            hwnd: HWND,
            msg: u32,
            wparam: WPARAM,
            lparam: LPARAM,
        ) -> LRESULT {
            if msg == WM_TRAY_SHUTDOWN || msg == WM_CLOSE {
                DestroyWindow(hwnd);
                return 0;
            }
            if msg == WM_DESTROY {
                PostQuitMessage(0);
                return 0;
            }
            if msg == WM_COPYDATA && lparam != 0 {
                let cds = &*(lparam as *const COPYDATASTRUCT);
                if cds.dwData == VOICENOTE_COPYDATA_TAG && !cds.lpData.is_null() && cds.cbData > 0 {
                    let slice = std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize);
                    if let Ok(cmd) = std::str::from_utf8(slice) {
                        dispatch_tray_ipc_command(cmd);
                    }
                }
                return 1;
            }
            if msg == WM_TRAY_CALLBACK {
                let mouse_msg = lparam as u32;
                if mouse_msg == WM_LBUTTONUP {
                    push_platform_event(PlatformEvent::FocusMainWindow);
                    return 0;
                }
                if mouse_msg == WM_RBUTTONUP {
                    let menu = CreatePopupMenu();
                    if !menu.is_null() {
                        let open_txt = to_wide("Открыть AsrQ");
                        let widget_txt = to_wide("Виджет задач");
                        let rec_txt = to_wide("Начать / остановить запись");
                        let sync_txt = to_wide("Синхронизировать WebDAV");
                        let exit_txt = to_wide("Выход");
                        AppendMenuW(menu, MF_STRING, CMD_OPEN, open_txt.as_ptr());
                        AppendMenuW(menu, MF_STRING, CMD_WIDGET, widget_txt.as_ptr());
                        AppendMenuW(menu, MF_STRING, CMD_RECORD, rec_txt.as_ptr());
                        AppendMenuW(menu, MF_STRING, CMD_SYNC, sync_txt.as_ptr());
                        AppendMenuW(menu, MF_SEPARATOR, 0, null());
                        AppendMenuW(menu, MF_STRING, CMD_EXIT, exit_txt.as_ptr());

                        let mut pt: POINT = std::mem::zeroed();
                        GetCursorPos(&mut pt);
                        SetForegroundWindow(hwnd);
                        let cmd = TrackPopupMenu(
                            menu,
                            TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RETURNCMD,
                            pt.x,
                            pt.y,
                            0,
                            hwnd,
                            null(),
                        ) as usize;
                        DestroyMenu(menu);

                        match cmd {
                            CMD_OPEN => push_platform_event(PlatformEvent::FocusMainWindow),
                            CMD_WIDGET => push_platform_event(PlatformEvent::ToggleTasksWidget),
                            CMD_RECORD => push_platform_event(PlatformEvent::ToggleRecording),
                            CMD_SYNC => push_platform_event(PlatformEvent::TriggerSync),
                            CMD_EXIT => push_platform_event(PlatformEvent::RequestExit),
                            _ => {}
                        }
                    }
                    return 0;
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }

        let spawned = std::thread::Builder::new()
            .name("asrq-win-tray".into())
            .spawn(|| unsafe {
                let hinstance = GetModuleHandleW(null());
                let class_name = to_wide("AsrQTrayClass");
                let mut wc: WNDCLASSW = std::mem::zeroed();
                wc.lpfnWndProc = Some(tray_wnd_proc);
                wc.hInstance = hinstance;
                wc.lpszClassName = class_name.as_ptr();
                RegisterClassW(&wc);

                let hwnd = CreateWindowExW(
                    0,
                    class_name.as_ptr(),
                    class_name.as_ptr(),
                    0,
                    0,
                    0,
                    0,
                    0,
                    HWND_MESSAGE,
                    null_mut(),
                    hinstance,
                    null(),
                );
                if hwnd.is_null() {
                    return;
                }
                TRAY_HWND.store(hwnd as isize, Ordering::SeqCst);
                TRAY_ALIVE.store(true, Ordering::SeqCst);

                let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
                nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
                nid.hWnd = hwnd;
                nid.uID = 1;
                nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
                nid.uCallbackMessage = WM_TRAY_CALLBACK;
                let custom_icon = LoadIconW(hinstance, 1usize as *const u16);
                nid.hIcon = if !custom_icon.is_null() {
                    custom_icon
                } else {
                    LoadIconW(null_mut(), IDI_APPLICATION)
                };
                let tip = to_wide("AsrQ — голосовой блокнот");
                for (dst, src) in nid.szTip.iter_mut().zip(tip.iter()) {
                    *dst = *src;
                }
                Shell_NotifyIconW(NIM_ADD, &nid);

                let mut msg: MSG = std::mem::zeroed();
                while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                TRAY_HWND.store(0, Ordering::SeqCst);
                Shell_NotifyIconW(NIM_DELETE, &nid);
                TRAY_ALIVE.store(false, Ordering::SeqCst);
            });
        spawned.is_ok()
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

#[cfg(target_os = "windows")]
fn dispatch_tray_ipc_command(cmd: &str) {
    let trimmed = cmd.trim();
    if let Some(id) = trimmed
        .strip_prefix("asrq://complete/")
        .or_else(|| trimmed.strip_prefix("voicenote://complete/"))
    {
        if !id.is_empty() {
            push_platform_event(PlatformEvent::CompleteTask(id.trim_end_matches('/').to_string()));
        }
    } else if let Some(id) = trimmed
        .strip_prefix("asrq://snooze/")
        .or_else(|| trimmed.strip_prefix("voicenote://snooze/"))
    {
        if !id.is_empty() {
            push_platform_event(PlatformEvent::SnoozeTask(
                id.trim_end_matches('/').to_string(),
                15,
            ));
        }
    } else {
        push_platform_event(PlatformEvent::FocusMainWindow);
    }
}
