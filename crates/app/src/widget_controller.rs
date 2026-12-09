use crate::action_history_controller::record_notes_action;
use crate::controller::refresh;
use crate::state::AppState;
use crate::todo_scheduler::{complete_task_by_id, sync_note_alarm_to_os};
use crate::vault_controller::trigger_webdav_sync;
use chrono::Utc;
use slint::{
    CloseRequestResponse, ComponentHandle, ModelRc, PhysicalPosition, PhysicalSize, Timer,
    VecModel, Weak,
};
use std::cell::RefCell;
use std::fs;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use voicenote_core::{
    build_widget_snapshot_items, clamp_widget_opacity, compute_quick_task_due_ms,
    filter_widget_items, Language, Note, ThemeMode, WidgetPendingQuickTask, WidgetPeriod,
    WidgetPlacement, WidgetSnapshotPayload, WidgetViewMode,
};
use voicenote_infra::{load_json_or_default, save_json_atomic};
use voicenote_platform::android::notify_android_tasks_widget_updated;
use voicenote_platform::{
    apply_widget_window_opacity, apply_widget_window_style, begin_widget_drag_or_resize,
    capture_widget_window_rect, end_widget_drag_or_resize, update_widget_drag_or_resize,
    windows_virtual_screen_bounds, PlatformEvent,
};
use voicenote_ui::{I18nWidget, MainWindow, TaskWidgetItem, TasksWidgetWindow};

pub type TasksWidgetHandle = Rc<RefCell<Option<TasksWidgetWindow>>>;
pub const WIDGET_WINDOW_TITLE: &str = "VoiceNote — Задачи";
const WIDGET_SNAPSHOT_FILE: &str = "tasks_widget_state.json";
const WIDGET_PENDING_TOGGLES_FILE: &str = "widget_pending_toggles.json";
const WIDGET_PENDING_TASKS_FILE: &str = "widget_pending_tasks.json";

fn save_cfg(s: &AppState) {
    let _ = save_json_atomic(&s.platform.paths().config_path, &s.config);
}

fn resolve_widget_dark(s: &AppState) -> bool {
    s.config.windows.tasks_widget.dark_theme.unwrap_or_else(|| match s.config.theme {
        ThemeMode::Dark => true,
        ThemeMode::Light => false,
        ThemeMode::System => s.platform.os_prefers_dark(),
    })
}

fn schedule_style_reapply(placement: String, opacity: u8) {
    apply_widget_window_style(WIDGET_WINDOW_TITLE, &placement, opacity);
    Timer::single_shot(Duration::from_millis(90), move || {
        apply_widget_window_style(WIDGET_WINDOW_TITLE, &placement, opacity);
    });
}

fn finish_drag_or_resize(state: &Arc<Mutex<AppState>>) {
    end_widget_drag_or_resize();
    if let Ok(mut s) = state.lock() {
        capture_widget_geometry(&mut s);
        save_cfg(&s);
    }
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
    let mut note = Note::new_text(folder_id, clean, true);
    note.todo_due = compute_quick_task_due_ms(due_preset, now_ms);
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
    let Some(w) = guard.as_ref() else { return };
    let en = s.config.language == Language::En;
    w.global::<I18nWidget>().set_en(en);
    let wcfg = &s.config.windows.tasks_widget;
    let period = WidgetPeriod::from_str_code(&wcfg.period);
    let view_mode = WidgetViewMode::from_str_code(&wcfg.view_mode);
    let placement = WidgetPlacement::from_str_code(&wcfg.placement);
    let opacity = clamp_widget_opacity(wcfg.opacity_pct);

    let now_ms = Utc::now().timestamp_millis();
    let notes = s.store.list_notes();
    let all_items = build_widget_snapshot_items(&notes, now_ms, en);
    let ui_items: Vec<TaskWidgetItem> = filter_widget_items(&all_items, period, now_ms)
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
    w.set_opacity_pct(i32::from(opacity));
    w.set_syncing(s.sync_in_flight);
    w.set_is_recording(s.is_recording);
}

fn restore_widget_geometry(w: &TasksWidgetWindow, s: &AppState) {
    let wcfg = &s.config.windows.tasks_widget;
    let bounds = windows_virtual_screen_bounds();
    let max_w = bounds.map(|(_, _, vw, _)| (vw as u32).max(640)).unwrap_or(1920);
    let max_h = bounds.map(|(_, _, _, vh)| (vh as u32).max(480)).unwrap_or(1080);
    let width = wcfg.win_width.clamp(300, max_w.min(1100));
    let height = wcfg.win_height.clamp(240, max_h.min(1200));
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
    let Some((x, y, w, h)) = capture_widget_window_rect(WIDGET_WINDOW_TITLE) else { return };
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
    w.on_begin_drag(|| begin_widget_drag_or_resize(WIDGET_WINDOW_TITLE, ""));
    w.on_update_drag(|| update_widget_drag_or_resize(WIDGET_WINDOW_TITLE));
    let st = state.clone();
    w.on_end_drag(move || finish_drag_or_resize(&st));

    w.on_begin_resize(|edge| begin_widget_drag_or_resize(WIDGET_WINDOW_TITLE, edge.as_str()));
    w.on_update_resize(|| update_widget_drag_or_resize(WIDGET_WINDOW_TITLE));
    let st = state.clone();
    w.on_end_resize(move || finish_drag_or_resize(&st));

    let (st, mw) = (state.clone(), main_weak.clone());
    w.on_set_opacity(move |pct, save| {
        let clamped = clamp_widget_opacity(pct.clamp(30, 100) as u8);
        apply_widget_window_opacity(WIDGET_WINDOW_TITLE, clamped);
        if let Ok(mut s) = st.lock() {
            s.config.windows.tasks_widget.opacity_pct = clamped;
            if save { save_cfg(&s); }
        }
        if save { refresh(&st, &mw); }
    });

    let (st, mw, wh) = (state.clone(), main_weak.clone(), handle.clone());
    w.on_start_voice_task(move || {
        if let Ok(mut s) = st.lock() {
            if !s.is_recording {
                s.config.gemini.active_preset = "tasks".into();
            }
        }
        if let Some(m) = mw.upgrade() {
            m.set_quick_mode("tasks".into());
            m.invoke_toggle_record();
        }
        if let Ok(s) = st.lock() { sync_desktop_widget(&s, &wh); }
    });

    let (st, mw, wh) = (state.clone(), main_weak.clone(), handle.clone());
    w.on_create_quick_task(move |title, due| {
        if let Ok(mut s) = st.lock() {
            create_quick_task_in_state(&mut s, title.as_str(), due.as_str());
            sync_desktop_widget(&s, &wh);
        }
        refresh(&st, &mw);
    });

    let (st, wh) = (state.clone(), handle.clone());
    w.on_toggle_theme(move || {
        if let Ok(mut s) = st.lock() {
            let cur = resolve_widget_dark(&s);
            s.config.windows.tasks_widget.dark_theme = Some(!cur);
            save_cfg(&s);
            sync_desktop_widget(&s, &wh);
        }
    });

    let (st, mw) = (state.clone(), main_weak.clone());
    w.on_trigger_sync(move || trigger_webdav_sync(&st, &mw));

    let (st, wh) = (state.clone(), handle.clone());
    w.on_set_period(move |p| {
        if let Ok(mut s) = st.lock() {
            s.config.windows.tasks_widget.period = WidgetPeriod::from_str_code(p.as_str()).as_str().into();
            save_cfg(&s);
            sync_desktop_widget(&s, &wh);
        }
    });

    let (st, wh) = (state.clone(), handle.clone());
    w.on_toggle_view_mode(move || {
        if let Ok(mut s) = st.lock() {
            let cur = WidgetViewMode::from_str_code(&s.config.windows.tasks_widget.view_mode);
            s.config.windows.tasks_widget.view_mode = cur.toggled().as_str().into();
            save_cfg(&s);
            sync_desktop_widget(&s, &wh);
        }
    });

    let (st, mw, wh) = (state.clone(), main_weak.clone(), handle.clone());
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
        let ev = if note_id.is_empty() { PlatformEvent::FocusMainWindow } else { PlatformEvent::FocusNote(note_id) };
        voicenote_platform::push_platform_event(ev);
        if let Some(m) = mw.upgrade() { m.set_in_settings(false); }
    });

    let (st, mw, wh) = (state.clone(), main_weak.clone(), handle.clone());
    w.on_cycle_placement(move || {
        let style_args = st.lock().ok().map(|mut s| {
            let next = WidgetPlacement::from_str_code(&s.config.windows.tasks_widget.placement).next().as_str().to_string();
            let opacity = clamp_widget_opacity(s.config.windows.tasks_widget.opacity_pct);
            s.config.windows.tasks_widget.placement = next.clone();
            save_cfg(&s);
            sync_desktop_widget(&s, &wh);
            (next, opacity)
        });
        if let Some((next, opacity)) = style_args { schedule_style_reapply(next, opacity); }
        refresh(&st, &mw);
    });

    let (st, mw, wh) = (state.clone(), main_weak.clone(), handle.clone());
    w.on_close_widget(move || {
        if let Ok(mut s) = st.lock() {
            close_desktop_widget(&mut s, mw.upgrade().as_ref(), &wh);
        }
    });

    let (st, mw, wh) = (state.clone(), main_weak.clone(), handle.clone());
    w.window().on_close_requested(move || {
        if let Ok(mut s) = st.lock() {
            capture_widget_geometry(&mut s);
            s.config.windows.tasks_widget.open = false;
            save_cfg(&s);
        }
        *wh.borrow_mut() = None;
        if let Some(m) = mw.upgrade() { m.set_tasks_widget_open(false); }
        CloseRequestResponse::HideWindow
    });
}

pub fn open_desktop_widget(
    state: &Arc<Mutex<AppState>>,
    main_ui: &MainWindow,
    handle: &TasksWidgetHandle,
) {
    if handle.borrow().is_some() {
        let style_args = state.lock().ok().map(|s| {
            sync_desktop_widget(&s, handle);
            (
                s.config.windows.tasks_widget.placement.clone(),
                clamp_widget_opacity(s.config.windows.tasks_widget.opacity_pct),
            )
        });
        if let Some((placement, opacity)) = style_args { schedule_style_reapply(placement, opacity); }
        main_ui.set_tasks_widget_open(true);
        return;
    }
    let Ok(w) = TasksWidgetWindow::new() else { return };
    let main_weak = main_ui.as_weak();
    bind_widget_window_callbacks(&w, state, &main_weak, handle);
    let (placement, opacity) = state
        .lock()
        .ok()
        .map(|mut s| {
            restore_widget_geometry(&w, &s);
            s.config.windows.tasks_widget.open = true;
            save_cfg(&s);
            (
                s.config.windows.tasks_widget.placement.clone(),
                clamp_widget_opacity(s.config.windows.tasks_widget.opacity_pct),
            )
        })
        .unwrap_or_else(|| ("normal".into(), 92));
    *handle.borrow_mut() = Some(w);
    if let Ok(s) = state.lock() { sync_desktop_widget(&s, handle); }
    if let Some(win) = handle.borrow().as_ref() { let _ = win.show(); }
    schedule_style_reapply(placement, opacity);
    main_ui.set_tasks_widget_open(true);
}

pub fn close_desktop_widget(
    s: &mut AppState,
    main_ui: Option<&MainWindow>,
    handle: &TasksWidgetHandle,
) {
    capture_widget_geometry(s);
    s.config.windows.tasks_widget.open = false;
    save_cfg(s);
    if let Some(win) = handle.borrow_mut().take() { let _ = win.hide(); }
    if let Some(m) = main_ui { m.set_tasks_widget_open(false); }
}

pub fn toggle_desktop_widget(
    state: &Arc<Mutex<AppState>>,
    main_ui: &MainWindow,
    handle: &TasksWidgetHandle,
) {
    if handle.borrow().is_some() {
        if let Ok(mut s) = state.lock() { close_desktop_widget(&mut s, Some(main_ui), handle); }
    } else {
        open_desktop_widget(state, main_ui, handle);
    }
}

pub fn bind_widget_main_callbacks(
    ui: &MainWindow,
    state: &Arc<Mutex<AppState>>,
    handle: &TasksWidgetHandle,
) {
    let (st, mw, wh) = (state.clone(), ui.as_weak(), handle.clone());
    ui.on_toggle_tasks_widget(move || {
        if let Some(m) = mw.upgrade() { toggle_desktop_widget(&st, &m, &wh); }
    });

    let (st, mw) = (state.clone(), ui.as_weak());
    ui.on_set_widget_open_on_startup(move |val| {
        if let Ok(mut s) = st.lock() {
            s.config.windows.tasks_widget.open_on_startup = val;
            save_cfg(&s);
        }
        refresh(&st, &mw);
    });

    let (st, mw, wh) = (state.clone(), ui.as_weak(), handle.clone());
    ui.on_set_widget_placement(move |mode| {
        let code = WidgetPlacement::from_str_code(mode.as_str()).as_str().to_string();
        let opacity = st
            .lock()
            .ok()
            .map(|mut s| {
                s.config.windows.tasks_widget.placement = code.clone();
                save_cfg(&s);
                sync_desktop_widget(&s, &wh);
                clamp_widget_opacity(s.config.windows.tasks_widget.opacity_pct)
            })
            .unwrap_or(92);
        schedule_style_reapply(code, opacity);
        refresh(&st, &mw);
    });

    let (st, mw, wh) = (state.clone(), ui.as_weak(), handle.clone());
    ui.on_set_widget_opacity(move |pct| {
        let clamped = clamp_widget_opacity(pct.clamp(30, 100) as u8);
        if let Ok(mut s) = st.lock() {
            s.config.windows.tasks_widget.opacity_pct = clamped;
            save_cfg(&s);
            sync_desktop_widget(&s, &wh);
        }
        apply_widget_window_opacity(WIDGET_WINDOW_TITLE, clamped);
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
            if let Ok(mut s) = state.lock() { s.config.gemini.active_preset = "tasks".into(); }
            window.set_quick_mode("tasks".into());
            if !already_rec { window.invoke_toggle_record(); }
            true
        }
        PlatformEvent::CreateQuickTask { title, due_preset } => {
            if let Ok(mut s) = state.lock() {
                create_quick_task_in_state(&mut s, title, due_preset);
                sync_desktop_widget(&s, handle);
            }
            if let Ok(s) = state.lock() { crate::presenter::project_to_ui(&s, window); }
            true
        }
        _ => false,
    }
}
