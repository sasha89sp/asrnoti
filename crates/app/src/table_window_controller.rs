use crate::state::AppState;
use crate::table_presenter::project_tables_to_global;
use slint::{CloseRequestResponse, ComponentHandle, Weak};
use std::cell::RefCell;
use std::sync::{Arc, Mutex};
use voicenote_core::{Language, ThemeMode};
use voicenote_ui::{DetachedTableWindow, I18nTables, MainWindow, TablesState, Theme};

thread_local! {
    static DETACHED_TABLE_WINDOW: RefCell<Option<DetachedTableWindow>> = const { RefCell::new(None) };
}

/// Opens or closes the native Windows standalone table window, synchronizing
/// TablesState, Theme, and I18nTables live with the main window.
pub fn toggle_detached_table_window(
    state: &Arc<Mutex<AppState>>,
    main_weak: &Weak<MainWindow>,
) {
    let currently_open = DETACHED_TABLE_WINDOW.with(|cell| cell.borrow().is_some());
    if currently_open {
        close_detached_table_window();
        if let Ok(mut s) = state.lock() {
            s.tables.detached_window_open = false;
        }
        return;
    }

    let Ok(win) = DetachedTableWindow::new() else {
        return;
    };

    if let Ok(mut s) = state.lock() {
        s.tables.detached_window_open = true;
        sync_detached_table_window(&s, &win);
    }

    let ts = win.global::<TablesState>();
    crate::table_controller::bind_table_callbacks_on_global(&ts, state, main_weak);

    let st_close = state.clone();
    let mw_close = main_weak.clone();
    win.window().on_close_requested(move || {
        DETACHED_TABLE_WINDOW.with(|cell| {
            *cell.borrow_mut() = None;
        });
        if let Ok(mut s) = st_close.lock() {
            s.tables.detached_window_open = false;
            if let Some(mw) = mw_close.upgrade() {
                crate::presenter::project_to_ui(&s, &mw);
            }
        }
        CloseRequestResponse::HideWindow
    });

    let _ = win.show();
    DETACHED_TABLE_WINDOW.with(|cell| {
        *cell.borrow_mut() = Some(win);
    });
}

/// Closes the detached table window (called on app quit or toggle off).
pub fn close_detached_table_window() {
    DETACHED_TABLE_WINDOW.with(|cell| {
        if let Some(win) = cell.borrow_mut().take() {
            let _ = win.hide();
        }
    });
}

/// Projects current theme, language, and spreadsheet state into the detached window if open.
pub fn sync_detached_if_open(state: &AppState) {
    DETACHED_TABLE_WINDOW.with(|cell| {
        if let Some(win) = cell.borrow().as_ref() {
            sync_detached_table_window(state, win);
        }
    });
}

pub fn sync_detached_table_window(state: &AppState, win: &DetachedTableWindow) {
    let dark = match state.config.theme {
        ThemeMode::Dark => true,
        ThemeMode::Light => false,
        ThemeMode::System => state.platform.os_prefers_dark(),
    };
    let theme = win.global::<Theme>();
    theme.set_is_dark(dark);
    theme.set_is_mobile(false);
    win.global::<I18nTables>().set_lang(if state.config.language == Language::En {
        "en".into()
    } else {
        "ru".into()
    });
    crate::display_prefs_controller::project_display_prefs_to_detached(state, win);
    project_tables_to_global(state, &win.global::<TablesState>());
}
