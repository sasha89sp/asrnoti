/// Windows desktop widget helpers: frameless dragging, z-order pin modes, and screen clamping.

/// Initiates native Win32 caption dragging on the given top-level window title.
pub fn drag_widget_window_by_title(title: &str) {
    #[cfg(target_os = "windows")]
    {
        use crate::windows_sys_ops::to_wide;
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            FindWindowW, SendMessageW, HTCAPTION, WM_NCLBUTTONDOWN,
        };
        let wide = to_wide(title);
        let hwnd = unsafe { FindWindowW(std::ptr::null(), wide.as_ptr()) };
        if !hwnd.is_null() {
            unsafe {
                let _ = ReleaseCapture();
                let _ = SendMessageW(hwnd, WM_NCLBUTTONDOWN, HTCAPTION as usize, 0);
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = title;
    }
}

/// Applies Win32 z-order placement (`normal` | `topmost` | `desktop`) to the widget window.
pub fn apply_widget_window_placement(title: &str, mode: &str) {
    #[cfg(target_os = "windows")]
    {
        use crate::windows_sys_ops::to_wide;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            FindWindowW, SetWindowPos, HWND_BOTTOM, HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE,
            SWP_NOMOVE, SWP_NOSIZE,
        };
        let wide = to_wide(title);
        let hwnd = unsafe { FindWindowW(std::ptr::null(), wide.as_ptr()) };
        if hwnd.is_null() {
            return;
        }
        let insert_after = match mode.trim().to_ascii_lowercase().as_str() {
            "topmost" => HWND_TOPMOST,
            "desktop" => HWND_BOTTOM,
            _ => HWND_NOTOPMOST,
        };
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                insert_after,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (title, mode);
    }
}

/// Captures `(x, y, width, height)` in physical screen coordinates for the widget window.
pub fn capture_widget_window_rect(title: &str) -> Option<(i32, i32, u32, u32)> {
    #[cfg(target_os = "windows")]
    {
        use crate::windows_sys_ops::to_wide;
        use windows_sys::Win32::Foundation::RECT;
        use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, GetWindowRect};
        let wide = to_wide(title);
        let hwnd = unsafe { FindWindowW(std::ptr::null(), wide.as_ptr()) };
        if hwnd.is_null() {
            return None;
        }
        let mut rect: RECT = unsafe { std::mem::zeroed() };
        if unsafe { GetWindowRect(hwnd, &mut rect) } != 0 {
            let w = (rect.right - rect.left).max(280) as u32;
            let h = (rect.bottom - rect.top).max(240) as u32;
            return Some((rect.left, rect.top, w, h));
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = title;
    }
    None
}
