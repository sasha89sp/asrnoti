use crate::action_history_controller::record_notes_action;
use crate::controller::refresh;
use crate::state::AppState;
use crate::todo_scheduler::{complete_task_by_id, sync_note_alarm_to_os};
use crate::vault_controller::trigger_webdav_sync;
use chrono::Utc;
use slint::{
    CloseRequestResponse, ComponentHandle, ModelRc, PhysicalPosition, PhysicalSize, VecModel, Weak,
};
use std::cell::RefCell;
use std::fs;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use voicenote_core::{
    build_widget_snapshot_items, compute_quick_task_due_ms, filter_widget_items, Language, Note,
    ThemeMode, WidgetPendingQuickTask, WidgetPeriod, WidgetPlacement, WidgetSnapshotPayload,
    WidgetViewMode,
};
use voicenote_infra::{load_json_or_default, save_json_atomic};
use voicenote_platform::android::notify_android_tasks_widget_updated;
use voicenote_platform::{
    apply_widget_window_placement, capture_widget_window_rect, drag_widget_window_by_title,
    windows_virtual_screen_bounds, PlatformEvent,
};
use voicenote_ui::{I18nWidget, MainWindow, TaskWidgetItem, TasksWidgetWindow};

pub type TasksWidgetHandle = Rc<RefCell<Option<TasksWidgetWindow>>>;
pub const WIDGET_WINDOW_TITLE: &str = "VoiceNote — Задачи";
const WIDGET_SNAPSHOT_FILE: &str = "tasks_widget_state.json";
const WIDGET_PENDING_TOGGLES_FILE: &str = "widget_pending_toggles.json";
const WIDGET_PENDING_TASKS_FILE: &str = "widget_pending_tasks.json";

fn resolve_widget_dark(s: &AppState) -> bool {
    s.config.windows.tasks_widget.dark_theme.unwrap_or_else(|| match s.config.theme {
        ThemeMode::Dark => true,
        ThemeMode::Light => false,
        ThemeMode::System => s.platform.os_prefers_dark(),
    })
}

pub fn export_tasks_widget_snapshot(s: &AppState) {
    let notes = s.store.list_notes();
    let now_ms = Utc::now().timestamp_millis();
    let en = s.config.language == Language::En;
    let payload = WidgetSnapshotPayload {
        updated_at_ms: now_ms,
        tasks: build_widget_snapshot_items(&notes, now_ms, en),
    };
    let path = s.platform.paths().data_root.join(WIDGET_SNAPSHOT_FILE);
    let _ = save_json_atomic(&path, &payload);
    notify_android_tasks_widget_updated();
}

pub fn create_quick_task_in_state(s: &mut AppState, title: &str, due_preset: &str) {
    let clean = title.trim();
    if clean.is_empty() {
        return;
    }
    let folder_id = s.default_tasks_folder_id();
    let now_ms = Utc::now().timestamp_millis();
    let due_ms = compute_quick_task_due_ms(due_preset, now_ms);
    let mut note = Note::new_text(folder_id, clean, true);
    note.todo_due = due_ms;
    note.body_smart = format!("- [ ] {clean}");
    sync_note_alarm_to_os(&note);
    let id = note.id.clone();
    let snap = note.clone();
    let _ = s.store.upsert_note(note);
    s.selected_note_id = Some(id.clone());
    record_notes_action(s, format!("Задача из виджета «{clean}»"), vec![], vec![snap], vec![id]);
    s.mark_note_mutated();
    s.push_log(format!("Создана быстрая задача из виджета: {clean}"));
    let en = s.config.language == Language::En;
    s.set_toast(if en { "Task added from widget" } else { "Задача добавлена из виджета" }, None);
}

pub fn replay_pending_widget_actions(s: &mut AppState) -> bool {
    let root = s.platform.paths().data_root.clone();
    let toggles_path = root.join(WIDGET_PENDING_TOGGLES_FILE);
    let tasks_path = root.join(WIDGET_PENDING_TASKS_FILE);
    let mut changed = false;

    if toggles_path.exists() {
        let ids: Vec<String> = load_json_or_default(&toggles_path).unwrap_or_default();
        let _ = fs::remove_file(&toggles_path);
        for id in ids {
            if !id.is_empty() && !id.starts_with("pending_") {
                complete_task_by_id(s, &id);
                changed = true;
            }
        }
    }
    if tasks_path.exists() {
        let tasks: Vec<WidgetPendingQuickTask> = load_json_or_default(&tasks_path).unwrap_or_default();
        let _ = fs::remove_file(&tasks_path);
        for item in tasks {
            if !item.title.trim().is_empty() {
                create_quick_task_in_state(s, &item.title, &item.due_preset);
                changed = true;
            }
        }
    }
    if changed {
        export_tasks_widget_snapshot(s);
    }
    changed
}

pub fn sync_desktop_widget(s: &AppState, handle: &TasksWidgetHandle) {
    let guard = handle.borrow();
    let Some(w) = guard.as_ref() else {
        return;
    };
    let en = s.config.language == Language::En;
    w.global::<I18nWidget>().set_en(en);
    let wcfg = &s.config.windows.tasks_widget;
    let period = WidgetPeriod::from_str_code(&wcfg.period);
    let view_mode = WidgetViewMode::from_str_code(&wcfg.view_mode);
    let placement = WidgetPlacement::from_str_code(&wcfg.placement);

    let now_ms = Utc::now().timestamp_millis();
    let notes = s.store.list_notes();
    let all_items = build_widget_snapshot_items(&notes, now_ms, en);
    let filtered = filter_widget_items(&all_items, period, now_ms);
    let ui_items: Vec<TaskWidgetItem> = filtered
        .into_iter()
        .map(|it| TaskWidgetItem {
            id: it.id.into(),
            title: it.title.into(),
            due_label: it.due_label.into(),
            is_done: it.is_done,
            is_overdue: it.is_overdue,
            priority: it.priority,
            tone: it.tone,
        })
        .collect();

    w.set_tasks(ModelRc::from(Rc::new(VecModel::from(ui_items))));
    w.set_period(period.as_str().into());
    w.set_view_mode(view_mode.as_str().into());
    w.set_dark_theme(resolve_widget_dark(s));
    w.set_placement_mode(placement.as_str().into());
    w.set_syncing(s.sync_in_flight);
}

fn restore_widget_geometry(w: &TasksWidgetWindow, s: &AppState) {
    let wcfg = &s.config.windows.tasks_widget;
    let bounds = windows_virtual_screen_bounds();
    let max_w = bounds.map(|(_, _, vw, _)| (vw as u32).max(640)).unwrap_or(1920);
    let max_h = bounds.map(|(_, _, _, vh)| (vh as u32).max(480)).unwrap_or(1080);
    let width = wcfg.win_width.clamp(310, max_w.min(680));
    let height = wcfg.win_height.clamp(260, max_h.min(920));
    w.window().set_size(PhysicalSize::new(width, height));

    if let (Some(sx), Some(sy)) = (wcfg.win_x, wcfg.win_y) {
        let ok = match bounds {
            Some((vx, vy, vw, vh)) => {
                sx >= vx - 20 && sx <= vx + vw - 120 && sy >= vy - 20 && sy <= vy + vh - 100
            }
            None => (0..=3840).contains(&sx) && (0..=2160).contains(&sy),
        };
        if ok {
            w.window().set_position(PhysicalPosition::new(sx, sy));
        }
    } else if let Some((vx, vy, vw, vh)) = bounds {
        let dx = vx + vw - width as i32 - 36;
        let dy = vy + vh - height as i32 - 64;
        w.window().set_position(PhysicalPosition::new(dx.max(vx), dy.max(vy)));
    }
}

pub fn capture_widget_geometry(s: &mut AppState) {
    let Some((x, y, w, h)) = capture_widget_window_rect(WIDGET_WINDOW_TITLE) else {
        return;
    };
    if x <= -10_000 || y <= -10_000 || x >= 20_000 || y >= 20_000 {
        return;
    }
    let wcfg = &mut s.config.windows.tasks_widget;
    if wcfg.win_x != Some(x) || wcfg.win_y != Some(y) || wcfg.win_width != w || wcfg.win_height != h {
        wcfg.win_x = Some(x);
        wcfg.win_y = Some(y);
        wcfg.win_width = w;
        wcfg.win_height = h;
    }
}

fn bind_widget_window_callbacks(
    w: &TasksWidgetWindow,
    state: &Arc<Mutex<AppState>>,
    main_weak: &Weak<MainWindow>,
    handle: &TasksWidgetHandle,
) {
    w.on_drag_window(move || drag_widget_window_by_title(WIDGET_WINDOW_TITLE));

    let st = state.clone();
    let mw = main_weak.clone();
    let wh = handle.clone();
    w.on_start_voice_task(move || {
        let already_rec = st.lock().map(|s| s.is_recording).unwrap_or(false);
        if let Ok(mut s) = st.lock() {
            s.config.gemini.active_preset = "tasks".into();
        }
        if !already_rec {
            if let Some(m) = mw.upgrade() {
                m.set_quick_mode("tasks".into());
                m.invoke_toggle_record();
            }
        }
        if let Ok(s) = st.lock() {
            sync_desktop_widget(&s, &wh);
        }
    });

    let st = state.clone();
    let mw = main_weak.clone();
    let wh = handle.clone();
    w.on_create_quick_task(move |title, due| {
        if let Ok(mut s) = st.lock() {
            create_quick_task_in_state(&mut s, title.as_str(), due.as_str());
            sync_desktop_widget(&s, &wh);
        }
        refresh(&st, &mw);
    });

    let st = state.clone();
    let wh = handle.clone();
    w.on_toggle_theme(move || {
        if let Ok(mut s) = st.lock() {
            let cur = resolve_widget_dark(&s);
            s.config.windows.tasks_widget.dark_theme = Some(!cur);
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
            sync_desktop_widget(&s, &wh);
        }
    });

    let st = state.clone();
    let mw = main_weak.clone();
    w.on_trigger_sync(move || trigger_webdav_sync(&st, &mw));

    let st = state.clone();
    let wh = handle.clone();
    w.on_set_period(move |p| {
        if let Ok(mut s) = st.lock() {
            s.config.windows.tasks_widget.period = WidgetPeriod::from_str_code(p.as_str()).as_str().into();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
            sync_desktop_widget(&s, &wh);
        }
    });

    let st = state.clone();
    let wh = handle.clone();
    w.on_toggle_view_mode(move || {
        if let Ok(mut s) = st.lock() {
            let cur = WidgetViewMode::from_str_code(&s.config.windows.tasks_widget.view_mode);
            s.config.windows.tasks_widget.view_mode = cur.toggled().as_str().into();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
            sync_desktop_widget(&s, &wh);
        }
    });

    let st = state.clone();
    let mw = main_weak.clone();
    let wh = handle.clone();
    w.on_toggle_task(move |id| {
        if let Ok(mut s) = st.lock() {
            complete_task_by_id(&mut s, id.as_str());
            sync_desktop_widget(&s, &wh);
        }
        refresh(&st, &mw);
    });

    let mw = main_weak.clone();
    w.on_open_task(move |id| {
        let note_id = id.to_string();
        if note_id.is_empty() {
            voicenote_platform::push_platform_event(PlatformEvent::FocusMainWindow);
        } else {
            voicenote_platform::push_platform_event(PlatformEvent::FocusNote(note_id));
        }
        if let Some(m) = mw.upgrade() {
            m.set_in_settings(false);
        }
    });

    let st = state.clone();
    let mw = main_weak.clone();
    let wh = handle.clone();
    w.on_cycle_placement(move || {
        if let Ok(mut s) = st.lock() {
            let cur = WidgetPlacement::from_str_code(&s.config.windows.tasks_widget.placement);
            let next = cur.next().as_str().to_string();
            s.config.windows.tasks_widget.placement = next.clone();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
            sync_desktop_widget(&s, &wh);
            apply_widget_window_placement(WIDGET_WINDOW_TITLE, &next);
        }
        refresh(&st, &mw);
    });

    let st = state.clone();
    let mw = main_weak.clone();
    let wh = handle.clone();
    w.on_close_widget(move || {
        if let Ok(mut s) = st.lock() {
            close_desktop_widget(&mut s, mw.upgrade().as_ref(), &wh);
        }
    });

    let st = state.clone();
    let mw = main_weak.clone();
    let wh = handle.clone();
    w.window().on_close_requested(move || {
        if let Ok(mut s) = st.lock() {
            capture_widget_geometry(&mut s);
            s.config.windows.tasks_widget.open = false;
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
        }
        *wh.borrow_mut() = None;
        if let Some(m) = mw.upgrade() {
            m.set_tasks_widget_open(false);
        }
        CloseRequestResponse::HideWindow
    });
}

pub fn open_desktop_widget(
    state: &Arc<Mutex<AppState>>,
    main_ui: &MainWindow,
    handle: &TasksWidgetHandle,
) {
    if handle.borrow().is_some() {
        if let Ok(s) = state.lock() {
            sync_desktop_widget(&s, handle);
            apply_widget_window_placement(WIDGET_WINDOW_TITLE, &s.config.windows.tasks_widget.placement);
        }
        main_ui.set_tasks_widget_open(true);
        return;
    }
    let Ok(w) = TasksWidgetWindow::new() else {
        return;
    };
    let main_weak = main_ui.as_weak();
    bind_widget_window_callbacks(&w, state, &main_weak, handle);
    let placement = if let Ok(mut s) = state.lock() {
        restore_widget_geometry(&w, &s);
        s.config.windows.tasks_widget.open = true;
        let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
        s.config.windows.tasks_widget.placement.clone()
    } else {
        "normal".into()
    };
    *handle.borrow_mut() = Some(w);
    if let Ok(s) = state.lock() {
        sync_desktop_widget(&s, handle);
    }
    if let Some(win) = handle.borrow().as_ref() {
        let _ = win.show();
    }
    apply_widget_window_placement(WIDGET_WINDOW_TITLE, &placement);
    main_ui.set_tasks_widget_open(true);
}

pub fn close_desktop_widget(
    s: &mut AppState,
    main_ui: Option<&MainWindow>,
    handle: &TasksWidgetHandle,
) {
    capture_widget_geometry(s);
    s.config.windows.tasks_widget.open = false;
    let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
    if let Some(win) = handle.borrow_mut().take() {
        let _ = win.hide();
    }
    if let Some(m) = main_ui {
        m.set_tasks_widget_open(false);
    }
}

pub fn toggle_desktop_widget(
    state: &Arc<Mutex<AppState>>,
    main_ui: &MainWindow,
    handle: &TasksWidgetHandle,
) {
    if handle.borrow().is_some() {
        if let Ok(mut s) = state.lock() {
            close_desktop_widget(&mut s, Some(main_ui), handle);
        }
    } else {
        open_desktop_widget(state, main_ui, handle);
    }
}

pub fn bind_widget_main_callbacks(
    ui: &MainWindow,
    state: &Arc<Mutex<AppState>>,
    handle: &TasksWidgetHandle,
) {
    let st = state.clone();
    let mw = ui.as_weak();
    let wh = handle.clone();
    ui.on_toggle_tasks_widget(move || {
        if let Some(m) = mw.upgrade() {
            toggle_desktop_widget(&st, &m, &wh);
        }
    });

    let st = state.clone();
    let mw = ui.as_weak();
    ui.on_set_widget_open_on_startup(move |val| {
        if let Ok(mut s) = st.lock() {
            s.config.windows.tasks_widget.open_on_startup = val;
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
        }
        refresh(&st, &mw);
    });

    let st = state.clone();
    let mw = ui.as_weak();
    let wh = handle.clone();
    ui.on_set_widget_placement(move |mode| {
        let code = WidgetPlacement::from_str_code(mode.as_str()).as_str().to_string();
        if let Ok(mut s) = st.lock() {
            s.config.windows.tasks_widget.placement = code.clone();
            let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
            sync_desktop_widget(&s, &wh);
        }
        apply_widget_window_placement(WIDGET_WINDOW_TITLE, &code);
        refresh(&st, &mw);
    });
}

pub fn handle_widget_platform_event(
    ev: &PlatformEvent,
    window: &MainWindow,
    state: &Arc<Mutex<AppState>>,
    handle: &TasksWidgetHandle,
) -> bool {
    match ev {
        PlatformEvent::ToggleTasksWidget => {
            if state.lock().map(|s| !s.platform.is_mobile()).unwrap_or(false) {
                toggle_desktop_widget(state, window, handle);
            }
            true
        }
        PlatformEvent::StartVoiceTaskFromWidget => {
            let already_rec = state.lock().map(|s| s.is_recording).unwrap_or(false);
            if let Ok(mut s) = state.lock() {
                s.config.gemini.active_preset = "tasks".into();
            }
            window.set_quick_mode("tasks".into());
            if !already_rec {
                window.invoke_toggle_record();
            }
            true
        }
        PlatformEvent::CreateQuickTask { title, due_preset } => {
            if let Ok(mut s) = state.lock() {
                create_quick_task_in_state(&mut s, title, due_preset);
                sync_desktop_widget(&s, handle);
            }
            if let Ok(s) = state.lock() {
                crate::presenter::project_to_ui(&s, window);
            }
            true
        }
        _ => false,
    }
}
