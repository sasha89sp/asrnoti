/// Windows desktop widget helpers: non-modal dragging & resizing, taskbar hiding
/// (`WS_EX_TOOLWINDOW`), adjustable layered opacity (`WS_EX_LAYERED` + `LWA_ALPHA`),
/// z-order pin modes, Windows 11 rounded corners, and screen geometry capture.

#[cfg(target_os = "windows")]
mod win_imp {
    use crate::windows_sys_ops::to_wide;
    use std::ffi::c_void;
    use std::sync::{Mutex, OnceLock};
    use windows_sys::Win32::Foundation::{FreeLibrary, HWND, POINT, RECT};
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowW, GetCursorPos, GetWindowLongPtrW, GetWindowRect, SetLayeredWindowAttributes,
        SetWindowLongPtrW, SetWindowPos, ShowWindow, GWL_EXSTYLE, HWND_BOTTOM, HWND_NOTOPMOST,
        HWND_TOPMOST, LWA_ALPHA, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        SWP_NOZORDER, SW_HIDE, SW_SHOWNOACTIVATE, WS_EX_APPWINDOW, WS_EX_LAYERED,
        WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
    };

    const MIN_W: i32 = 300;
    const MAX_W: i32 = 1100;
    const MIN_H: i32 = 240;
    const MAX_H: i32 = 1200;

    #[derive(Clone, Copy)]
    struct DragAnchor {
        start_cursor_x: i32,
        start_cursor_y: i32,
        start_left: i32,
        start_top: i32,
        start_right: i32,
        start_bottom: i32,
        edge: u8, // 0=move, bit0=E, bit1=W, bit2=S, bit3=N
    }

    static DRAG_STATE: OnceLock<Mutex<Option<DragAnchor>>> = OnceLock::new();

    fn drag_store() -> &'static Mutex<Option<DragAnchor>> {
        DRAG_STATE.get_or_init(|| Mutex::new(None))
    }

    fn find_hwnd(title: &str) -> HWND {
        let wide = to_wide(title);
        unsafe { FindWindowW(std::ptr::null(), wide.as_ptr()) }
    }

    fn edge_mask(edge: &str) -> u8 {
        match edge.trim().to_ascii_lowercase().as_str() {
            "e" | "right" => 1,
            "w" | "left" => 2,
            "s" | "bottom" => 4,
            "n" | "top" => 8,
            "se" | "bottom-right" => 1 | 4,
            "sw" | "bottom-left" => 2 | 4,
            "ne" | "top-right" => 1 | 8,
            "nw" | "top-left" => 2 | 8,
            _ => 0,
        }
    }

    fn opacity_to_alpha(opacity_pct: u8) -> u8 {
        let pct = opacity_pct.clamp(30, 100) as f32;
        ((pct / 100.0) * 255.0).round().clamp(76.0, 255.0) as u8
    }

    fn try_enable_win11_rounded_corners(hwnd: HWND) {
        type DwmSetAttrFn = unsafe extern "system" fn(HWND, u32, *const c_void, u32) -> i32;
        let dll = to_wide("dwmapi.dll");
        unsafe {
            let hmod = LoadLibraryW(dll.as_ptr());
            if hmod.is_null() {
                return;
            }
            if let Some(proc_ptr) = GetProcAddress(hmod, b"DwmSetWindowAttribute\0".as_ptr()) {
                let func: DwmSetAttrFn = std::mem::transmute(proc_ptr);
                let corner_pref: u32 = 2; // DWMWCP_ROUND
                let _ = func(
                    hwnd,
                    33, // DWMWA_WINDOW_CORNER_PREFERENCE
                    &corner_pref as *const u32 as *const c_void,
                    std::mem::size_of::<u32>() as u32,
                );
            }
            let _ = FreeLibrary(hmod);
        }
    }

    /// Configures the widget window to be hidden from the Windows taskbar (`WS_EX_TOOLWINDOW`,
    /// no `WS_EX_APPWINDOW`), interactive (never `WS_EX_TRANSPARENT`), layered with adjustable
    /// opacity (`WS_EX_LAYERED` + `LWA_ALPHA`), rounded on Windows 11, and placed at the chosen z-order.
    pub fn apply_widget_window_style(title: &str, mode: &str, opacity_pct: u8) {
        let hwnd = find_hwnd(title);
        if hwnd.is_null() {
            return;
        }
        let insert_after = match mode.trim().to_ascii_lowercase().as_str() {
            "topmost" => HWND_TOPMOST,
            "desktop" => HWND_BOTTOM,
            _ => HWND_NOTOPMOST,
        };
        let alpha = opacity_to_alpha(opacity_pct);
        unsafe {
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let new_ex = (ex | (WS_EX_TOOLWINDOW as isize) | (WS_EX_LAYERED as isize))
                & !(WS_EX_APPWINDOW as isize)
                & !(WS_EX_TRANSPARENT as isize);
            let taskbar_changed =
                (ex & (WS_EX_TOOLWINDOW as isize)) == 0 || (ex & (WS_EX_APPWINDOW as isize)) != 0;

            if taskbar_changed {
                // Explorer only removes an existing taskbar button when toggling hidden -> shown
                let _ = ShowWindow(hwnd, SW_HIDE);
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, new_ex);
                let _ = SetWindowPos(
                    hwnd,
                    insert_after,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
                let _ = SetLayeredWindowAttributes(hwnd, 0, alpha, LWA_ALPHA);
                try_enable_win11_rounded_corners(hwnd);
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            } else {
                if new_ex != ex {
                    SetWindowLongPtrW(hwnd, GWL_EXSTYLE, new_ex);
                }
                let _ = SetLayeredWindowAttributes(hwnd, 0, alpha, LWA_ALPHA);
                let _ = SetWindowPos(
                    hwnd,
                    insert_after,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
            }
        }
    }

    /// Fast, zero-flicker whole-window opacity update for live slider dragging (30..=100%).
    pub fn apply_widget_window_opacity(title: &str, opacity_pct: u8) {
        let hwnd = find_hwnd(title);
        if hwnd.is_null() {
            return;
        }
        let alpha = opacity_to_alpha(opacity_pct);
        unsafe {
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let need = (WS_EX_LAYERED as isize) | (WS_EX_TOOLWINDOW as isize);
            if (ex & need) != need || (ex & (WS_EX_TRANSPARENT as isize)) != 0 {
                let new_ex = (ex | need)
                    & !(WS_EX_APPWINDOW as isize)
                    & !(WS_EX_TRANSPARENT as isize);
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, new_ex);
            }
            let _ = SetLayeredWindowAttributes(hwnd, 0, alpha, LWA_ALPHA);
        }
    }

    /// Starts non-modal window drag or edge/corner resize (never freezes Slint's mouse grabber).
    pub fn begin_widget_drag_or_resize(title: &str, edge: &str) {
        let hwnd = find_hwnd(title);
        if hwnd.is_null() {
            return;
        }
        let mut pt: POINT = unsafe { std::mem::zeroed() };
        let mut rect: RECT = unsafe { std::mem::zeroed() };
        let ok = unsafe { GetCursorPos(&mut pt) != 0 && GetWindowRect(hwnd, &mut rect) != 0 };
        if !ok {
            return;
        }
        if let Ok(mut guard) = drag_store().lock() {
            *guard = Some(DragAnchor {
                start_cursor_x: pt.x,
                start_cursor_y: pt.y,
                start_left: rect.left,
                start_top: rect.top,
                start_right: rect.right,
                start_bottom: rect.bottom,
                edge: edge_mask(edge),
            });
        }
    }

    /// Updates window position or size smoothly from current screen cursor position.
    pub fn update_widget_drag_or_resize(title: &str) {
        let anchor = match drag_store().lock() {
            Ok(guard) => *guard,
            Err(_) => return,
        };
        let Some(a) = anchor else {
            return;
        };
        let hwnd = find_hwnd(title);
        if hwnd.is_null() {
            return;
        }
        let mut pt: POINT = unsafe { std::mem::zeroed() };
        if unsafe { GetCursorPos(&mut pt) } == 0 {
            return;
        }
        let dx = pt.x - a.start_cursor_x;
        let dy = pt.y - a.start_cursor_y;

        if a.edge == 0 {
            let new_x = a.start_left + dx;
            let new_y = a.start_top + dy;
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    std::ptr::null_mut(),
                    new_x,
                    new_y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            return;
        }

        let mut left = a.start_left;
        let mut right = a.start_right;
        let mut top = a.start_top;
        let mut bottom = a.start_bottom;

        if (a.edge & 1) != 0 {
            // East (right)
            right = (a.start_right + dx).clamp(left + MIN_W, left + MAX_W);
        }
        if (a.edge & 2) != 0 {
            // West (left)
            left = (a.start_left + dx).clamp(right - MAX_W, right - MIN_W);
        }
        if (a.edge & 4) != 0 {
            // South (bottom)
            bottom = (a.start_bottom + dy).clamp(top + MIN_H, top + MAX_H);
        }
        if (a.edge & 8) != 0 {
            // North (top)
            top = (a.start_top + dy).clamp(bottom - MAX_H, bottom - MIN_H);
        }

        let w = (right - left).clamp(MIN_W, MAX_W);
        let h = (bottom - top).clamp(MIN_H, MAX_H);
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                left,
                top,
                w,
                h,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    pub fn end_widget_drag_or_resize() {
        if let Ok(mut guard) = drag_store().lock() {
            *guard = None;
        }
    }

    pub fn capture_widget_window_rect(title: &str) -> Option<(i32, i32, u32, u32)> {
        let hwnd = find_hwnd(title);
        if hwnd.is_null() {
            return None;
        }
        let mut rect: RECT = unsafe { std::mem::zeroed() };
        if unsafe { GetWindowRect(hwnd, &mut rect) } != 0 {
            let w = (rect.right - rect.left).clamp(MIN_W, MAX_W) as u32;
            let h = (rect.bottom - rect.top).clamp(MIN_H, MAX_H) as u32;
            return Some((rect.left, rect.top, w, h));
        }
        None
    }
}

/// Applies Win32 taskbar-hiding (`WS_EX_TOOLWINDOW`), layered opacity (`30..=100%`),
/// Windows 11 rounded corners, and z-order placement (`normal` | `topmost` | `desktop`).
pub fn apply_widget_window_style(title: &str, mode: &str, opacity_pct: u8) {
    #[cfg(target_os = "windows")]
    {
        win_imp::apply_widget_window_style(title, mode, opacity_pct);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (title, mode, opacity_pct);
    }
}

/// Fast zero-flicker opacity update for live slider dragging (`30..=100%`).
pub fn apply_widget_window_opacity(title: &str, opacity_pct: u8) {
    #[cfg(target_os = "windows")]
    {
        win_imp::apply_widget_window_opacity(title, opacity_pct);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (title, opacity_pct);
    }
}

/// Starts non-modal window move (`edge = ""`) or resize (`"e"`, `"w"`, `"n"`, `"s"`, `"se"`, `"sw"`).
pub fn begin_widget_drag_or_resize(title: &str, edge: &str) {
    #[cfg(target_os = "windows")]
    {
        win_imp::begin_widget_drag_or_resize(title, edge);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (title, edge);
    }
}

/// Updates widget position/size from the current OS cursor coordinates.
pub fn update_widget_drag_or_resize(title: &str) {
    #[cfg(target_os = "windows")]
    {
        win_imp::update_widget_drag_or_resize(title);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = title;
    }
}

/// Ends an active widget drag or resize operation.
pub fn end_widget_drag_or_resize() {
    #[cfg(target_os = "windows")]
    {
        win_imp::end_widget_drag_or_resize();
    }
}

/// Backwards-compatible wrapper that starts a non-modal drag.
pub fn drag_widget_window_by_title(title: &str) {
    begin_widget_drag_or_resize(title, "");
}

/// Applies Win32 z-order placement (`normal` | `topmost` | `desktop`) preserving tool-window style.
pub fn apply_widget_window_placement(title: &str, mode: &str) {
    apply_widget_window_style(title, mode, 92);
}

/// Captures `(x, y, width, height)` in physical screen coordinates for the widget window.
pub fn capture_widget_window_rect(title: &str) -> Option<(i32, i32, u32, u32)> {
    #[cfg(target_os = "windows")]
    {
        win_imp::capture_widget_window_rect(title)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = title;
        None
    }
}
