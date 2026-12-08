/// Native Win32 always-on-top floating notification popup (`HWND_TOPMOST` + `WS_EX_NOACTIVATE`)
/// rendered directly via GDI so alerts appear reliably over all Windows applications without stealing focus.
#[cfg(target_os = "windows")]
mod imp {
    use crate::windows_sys_ops::to_wide;
    use crate::{push_platform_event, NotificationOptions, PlatformEvent};
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::OnceLock;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint, FillRect,
        FrameRect, InvalidateRect, SelectObject, SetBkMode, SetTextColor, CLIP_DEFAULT_PRECIS,
        CLEARTYPE_QUALITY, DEFAULT_CHARSET, DEFAULT_PITCH, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT,
        DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FF_DONTCARE, FW_NORMAL, FW_SEMIBOLD,
        OUT_DEFAULT_PRECIS, PAINTSTRUCT, TRANSPARENT,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect,
        GetMessageW, GetWindowLongPtrW, KillTimer, LoadCursorW, PostQuitMessage, RegisterClassW,
        SetTimer, SetWindowLongPtrW, ShowWindow, SystemParametersInfoW, TranslateMessage,
        CS_DROPSHADOW, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, IDC_ARROW, MSG, SPI_GETWORKAREA,
        SW_SHOWNOACTIVATE, WM_DESTROY, WM_ERASEBKGND, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCDESTROY,
        WM_PAINT, WM_TIMER, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
        WS_POPUP,
    };

    #[link(name = "user32")]
    extern "system" {
        fn MessageBeep(u_type: u32) -> i32;
    }

    const TOAST_W: i32 = 368;
    const TOAST_H: i32 = 136;
    const MARGIN_PX: i32 = 16;
    const TIMER_AUTO_CLOSE: usize = 1;
    const MAX_STACK_SLOTS: usize = 4;

    static SLOT_COUNTER: AtomicUsize = AtomicUsize::new(0);
    static CLASS_REGISTERED: OnceLock<()> = OnceLock::new();

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum ButtonAction {
        Close,
        Complete,
        Snooze,
        Open,
    }

    struct ToastButton {
        rect: RECT,
        label: String,
        action: ButtonAction,
        primary: bool,
    }

    struct ToastState {
        title: String,
        body: String,
        note_id: String,
        dark: bool,
        accent_rgb: u32,
        buttons: Vec<ToastButton>,
        hover_idx: Option<usize>,
    }

    fn rgb(r: u8, g: u8, b: u8) -> u32 {
        (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
    }

    fn parse_hex_colorref(hex: &str) -> u32 {
        let clean = hex.trim().trim_start_matches('#');
        if clean.len() == 6 {
            if let (Ok(r), Ok(g), Ok(b)) = (
                u8::from_str_radix(&clean[0..2], 16),
                u8::from_str_radix(&clean[2..4], 16),
                u8::from_str_radix(&clean[4..6], 16),
            ) {
                return rgb(r, g, b);
            }
        }
        rgb(0x25, 0x63, 0xeb)
    }

    fn mk_btn(l: i32, t: i32, r: i32, b: i32, label: &str, action: ButtonAction, primary: bool) -> ToastButton {
        ToastButton {
            rect: RECT { left: l, top: t, right: r, bottom: b },
            label: label.into(),
            action,
            primary,
        }
    }

    fn build_buttons(note_id: &str, is_todo: bool) -> Vec<ToastButton> {
        let mut out = vec![mk_btn(TOAST_W - 34, 8, TOAST_W - 10, 30, "×", ButtonAction::Close, false)];
        let (bt, bb) = (TOAST_H - 38, TOAST_H - 12);
        if is_todo && !note_id.is_empty() {
            out.push(mk_btn(16, bt, 122, bb, "Выполнить", ButtonAction::Complete, true));
            out.push(mk_btn(130, bt, 212, bb, "+15 мин", ButtonAction::Snooze, false));
            out.push(mk_btn(220, bt, 306, bb, "Открыть", ButtonAction::Open, false));
        } else if !note_id.is_empty() {
            out.push(mk_btn(16, bt, 118, bb, "Открыть", ButtonAction::Open, true));
            out.push(mk_btn(126, bt, 214, bb, "Закрыть", ButtonAction::Close, false));
        } else {
            out.push(mk_btn(16, bt, 110, bb, "Понятно", ButtonAction::Close, true));
        }
        out
    }

    fn pt_in_rect(r: &RECT, x: i32, y: i32) -> bool {
        x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
    }

    unsafe fn make_ui_font(height: i32, weight: i32, face: &[u16]) -> *mut core::ffi::c_void {
        CreateFontW(
            height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            (DEFAULT_PITCH as u32) | (FF_DONTCARE as u32),
            face.as_ptr(),
        )
    }

    unsafe fn paint_toast(hwnd: HWND, st: &ToastState) {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let hdc = BeginPaint(hwnd, &mut ps);
        if hdc.is_null() {
            return;
        }
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut rc);

        let bg = if st.dark { rgb(24, 24, 27) } else { rgb(252, 252, 253) };
        let border = if st.dark { rgb(63, 63, 70) } else { rgb(212, 212, 216) };
        let fg_title = if st.dark { rgb(244, 244, 245) } else { rgb(24, 24, 27) };
        let fg_body = if st.dark { rgb(180, 184, 194) } else { rgb(82, 82, 91) };
        let btn_bg = if st.dark { rgb(39, 39, 44) } else { rgb(238, 240, 244) };
        let btn_hover = if st.dark { rgb(56, 56, 64) } else { rgb(224, 228, 236) };

        let br_bg = CreateSolidBrush(bg);
        FillRect(hdc, &rc, br_bg);
        DeleteObject(br_bg);

        let br_border = CreateSolidBrush(border);
        FrameRect(hdc, &rc, br_border);
        DeleteObject(br_border);

        let accent_bar = RECT { left: 0, top: 0, right: 5, bottom: rc.bottom };
        let br_accent = CreateSolidBrush(st.accent_rgb);
        FillRect(hdc, &accent_bar, br_accent);
        DeleteObject(br_accent);

        SetBkMode(hdc, TRANSPARENT as i32);
        let font_face = to_wide("Segoe UI");
        let title_font = make_ui_font(-15, FW_SEMIBOLD as i32, &font_face);
        let body_font = make_ui_font(-13, FW_NORMAL as i32, &font_face);

        let prev_font = SelectObject(hdc, title_font);
        SetTextColor(hdc, fg_title);
        let mut title_rc = RECT { left: 16, top: 10, right: TOAST_W - 40, bottom: 34 };
        let title_w = to_wide(&st.title);
        DrawTextW(hdc, title_w.as_ptr(), -1, &mut title_rc, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);

        SelectObject(hdc, body_font);
        SetTextColor(hdc, fg_body);
        let mut body_rc = RECT { left: 16, top: 36, right: TOAST_W - 16, bottom: TOAST_H - 44 };
        let body_w = to_wide(&st.body);
        DrawTextW(hdc, body_w.as_ptr(), -1, &mut body_rc, DT_LEFT | DT_WORDBREAK | DT_END_ELLIPSIS);

        for (idx, b) in st.buttons.iter().enumerate() {
            let hovered = st.hover_idx == Some(idx);
            let fill_col = if b.primary { st.accent_rgb } else if hovered { btn_hover } else { btn_bg };
            let br = CreateSolidBrush(fill_col);
            FillRect(hdc, &b.rect, br);
            DeleteObject(br);
            if !b.primary {
                let br_b = CreateSolidBrush(border);
                FrameRect(hdc, &b.rect, br_b);
                DeleteObject(br_b);
            }
            SetTextColor(hdc, if b.primary { rgb(255, 255, 255) } else { fg_title });
            let mut trc = b.rect;
            let lbl_w = to_wide(&b.label);
            DrawTextW(hdc, lbl_w.as_ptr(), -1, &mut trc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        }

        SelectObject(hdc, prev_font);
        DeleteObject(title_font);
        DeleteObject(body_font);
        EndPaint(hwnd, &ps);
    }

    unsafe extern "system" fn toast_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut ToastState;
        match msg {
            WM_ERASEBKGND => 1,
            WM_PAINT => {
                if !ptr.is_null() {
                    paint_toast(hwnd, &*ptr);
                }
                0
            }
            WM_MOUSEMOVE => {
                if !ptr.is_null() {
                    let st = &mut *ptr;
                    let x = (lparam & 0xFFFF) as i16 as i32;
                    let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                    let next = st.buttons.iter().position(|b| pt_in_rect(&b.rect, x, y));
                    if next != st.hover_idx {
                        st.hover_idx = next;
                        InvalidateRect(hwnd, null(), 0);
                    }
                }
                0
            }
            WM_LBUTTONUP => {
                if !ptr.is_null() {
                    let st = &*ptr;
                    let x = (lparam & 0xFFFF) as i16 as i32;
                    let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                    if let Some(btn) = st.buttons.iter().find(|b| pt_in_rect(&b.rect, x, y)) {
                        match btn.action {
                            ButtonAction::Close => {}
                            ButtonAction::Complete if !st.note_id.is_empty() => {
                                push_platform_event(PlatformEvent::CompleteTask(st.note_id.clone()));
                            }
                            ButtonAction::Snooze if !st.note_id.is_empty() => {
                                push_platform_event(PlatformEvent::SnoozeTask(st.note_id.clone(), 15));
                            }
                            ButtonAction::Open if !st.note_id.is_empty() => {
                                push_platform_event(PlatformEvent::FocusNote(st.note_id.clone()));
                            }
                            ButtonAction::Open => {
                                push_platform_event(PlatformEvent::FocusMainWindow);
                            }
                            _ => {}
                        }
                        DestroyWindow(hwnd);
                    }
                }
                0
            }
            WM_TIMER => {
                if wparam == TIMER_AUTO_CLOSE {
                    KillTimer(hwnd, TIMER_AUTO_CLOSE);
                    DestroyWindow(hwnd);
                }
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            WM_NCDESTROY => {
                if !ptr.is_null() {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                    drop(Box::from_raw(ptr));
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    pub fn spawn_windows_overlay_toast(
        title: &str,
        body: &str,
        note_id: &str,
        is_todo: bool,
        opts: &NotificationOptions,
    ) {
        let title_owned = if title.trim().is_empty() { "VoiceNote".into() } else { title.trim().to_string() };
        let body_owned = body.trim().to_string();
        let note_id_owned = note_id.trim().to_string();
        let dark = opts.dark_theme;
        let accent_rgb = parse_hex_colorref(&opts.accent_hex);
        let sound = opts.sound_enabled;
        let sticky = opts.sticky && is_todo;
        let duration_ms = u32::from(opts.duration_secs.clamp(3, 60)) * 1000;
        let slot = SLOT_COUNTER.fetch_add(1, Ordering::Relaxed) % MAX_STACK_SLOTS;

        let _ = std::thread::Builder::new()
            .name("voicenote-topmost-toast".into())
            .spawn(move || unsafe {
                let hinstance = GetModuleHandleW(null());
                let class_w = to_wide("VoiceNoteTopToastClass");
                CLASS_REGISTERED.get_or_init(|| {
                    let wc = WNDCLASSW {
                        style: CS_HREDRAW | CS_VREDRAW | CS_DROPSHADOW,
                        lpfnWndProc: Some(toast_wnd_proc),
                        cbClsExtra: 0,
                        cbWndExtra: 0,
                        hInstance: hinstance,
                        hIcon: null_mut(),
                        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                        hbrBackground: null_mut(),
                        lpszMenuName: null(),
                        lpszClassName: class_w.as_ptr(),
                    };
                    RegisterClassW(&wc);
                });

                let mut work = RECT { left: 0, top: 0, right: 1280, bottom: 720 };
                SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut work as *mut RECT).cast(), 0);
                let x = work.right - TOAST_W - MARGIN_PX;
                let y = (work.bottom - TOAST_H - MARGIN_PX) - (slot as i32 * (TOAST_H + 10));

                let title_w = to_wide(&title_owned);
                let hwnd = CreateWindowExW(
                    WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    class_w.as_ptr(),
                    title_w.as_ptr(),
                    WS_POPUP,
                    x.max(work.left + 8),
                    y.max(work.top + 8),
                    TOAST_W,
                    TOAST_H,
                    null_mut(),
                    null_mut(),
                    hinstance,
                    null(),
                );
                if hwnd.is_null() {
                    return;
                }

                let state = Box::new(ToastState {
                    title: title_owned,
                    body: body_owned,
                    buttons: build_buttons(&note_id_owned, is_todo),
                    note_id: note_id_owned,
                    dark,
                    accent_rgb,
                    hover_idx: None,
                });
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as isize);

                if sound {
                    let _ = MessageBeep(0x0000_0040);
                }
                if !sticky {
                    SetTimer(hwnd, TIMER_AUTO_CLOSE, duration_ms, None);
                }
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                InvalidateRect(hwnd, null(), 1);

                let mut msg: MSG = std::mem::zeroed();
                while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            });
    }
}

pub fn show_windows_overlay_toast(
    title: &str,
    body: &str,
    note_id: &str,
    is_todo: bool,
    opts: &crate::NotificationOptions,
) {
    #[cfg(target_os = "windows")]
    imp::spawn_windows_overlay_toast(title, body, note_id, is_todo, opts);
    #[cfg(not(target_os = "windows"))]
    let _ = (title, body, note_id, is_todo, opts);
}
