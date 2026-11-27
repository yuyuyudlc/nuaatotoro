#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod auth;
mod core;
mod morning_sign;
mod storage;
mod sunrun;

use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::Utc;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use tokio::sync::mpsc;

use auth::token_extract::extract_token;
use auth::token_login::{login_with_token, StudentProfile};
use core::client::MiniProgramClient;
use morning_sign::service::{get_morning_task, submit_morning_sign, MorningSignTask};
use storage::{AppState, AppStorage};
use sunrun::device::{
    format_device_profile, resolve_device_profile, CUSTOM_DEVICE_ID, REAL_DEVICE_PROFILES,
};
use sunrun::metrics::{parse_used_time, sanitize_mileage_input, summarize_metrics};
use sunrun::models::{JobState, PendingRunJob, RunPlan, RunRoute, RunTask};
use sunrun::scheduler::{format_remaining_seconds, LocalRunScheduler, SchedulerEvent};
use sunrun::service::get_sunrun_tasks;
use sunrun::track::{create_run_plan, parse_plan_overrides, summarize_run_plan, PlanOverrides};

slint::include_modules!();

#[derive(Default)]
struct UiControllerState {
    app_state: AppState,
    tasks: Vec<RunTask>,
    selected_task_idx: usize,
    selected_route_idx: usize,
    current_plan: Option<RunPlan>,
    applied_km: String,
    applied_used_time: String,
    morning_task: Option<MorningSignTask>,
    active_job: Option<PendingRunJob>,
}

fn device_combo_labels() -> ModelRc<SharedString> {
    let mut items = vec![SharedString::from("默认（按账号固定）")];
    for raw in REAL_DEVICE_PROFILES {
        items.push(SharedString::from(format_device_profile(raw).device_model));
    }
    items.push(SharedString::from("自定义机型"));
    ModelRc::new(VecModel::from(items))
}

fn device_index_for_id(device_id: &str) -> i32 {
    if device_id.is_empty() {
        return 0;
    }
    if device_id == CUSTOM_DEVICE_ID {
        return (REAL_DEVICE_PROFILES.len() + 1) as i32;
    }
    REAL_DEVICE_PROFILES
        .iter()
        .position(|p| p.id == device_id)
        .map(|i| (i + 1) as i32)
        .unwrap_or(0)
}

fn device_id_for_index(idx: i32) -> String {
    if idx <= 0 {
        return String::new();
    }
    if idx as usize == REAL_DEVICE_PROFILES.len() + 1 {
        return CUSTOM_DEVICE_ID.to_string();
    }
    REAL_DEVICE_PROFILES
        .get((idx - 1) as usize)
        .map(|p| p.id.to_string())
        .unwrap_or_default()
}

fn sync_task_selection(win: &AppWindow, state: &mut UiControllerState) {
    let task_names: Vec<SharedString> = state
        .tasks
        .iter()
        .map(|t| SharedString::from(t.name.as_str()))
        .collect();
    win.set_task_names(ModelRc::new(VecModel::from(task_names)));

    if state.tasks.is_empty() {
        win.set_selected_task_index(0);
        win.set_task_info_text(SharedString::from("当前没有可用跑步任务"));
        win.set_route_names(ModelRc::default());
        return;
    }

    if state.selected_task_idx >= state.tasks.len() {
        state.selected_task_idx = 0;
    }
    win.set_selected_task_index(state.selected_task_idx as i32);

    let task = &state.tasks[state.selected_task_idx];
    let rules = task
        .run_time_rule_list
        .iter()
        .map(|r| format!("{}-{}", r.start_time, r.end_time))
        .collect::<Vec<_>>()
        .join(" / ");
    let info = format!(
        "{} 公里 · {}–{} 分钟 · {} 条路线 · {} 至 {}{}",
        task.mileage,
        task.min_time,
        task.max_time,
        task.run_point_list.len(),
        task.start_date,
        task.end_date,
        if rules.is_empty() {
            String::new()
        } else {
            format!(" ({rules})")
        }
    );
    win.set_task_info_text(SharedString::from(info));

    let routes: Vec<SharedString> = task
        .run_point_list
        .iter()
        .map(|r| SharedString::from(r.point_name.as_str()))
        .collect();
    win.set_route_names(ModelRc::new(VecModel::from(routes)));
    if state.selected_route_idx >= task.run_point_list.len() {
        state.selected_route_idx = 0;
    }
    win.set_selected_route_index(state.selected_route_idx as i32);
}

fn selected_task_and_route(state: &UiControllerState) -> Option<(RunTask, Option<RunRoute>)> {
    let task = state.tasks.get(state.selected_task_idx)?.clone();
    let route = task.run_point_list.get(state.selected_route_idx).cloned();
    Some((task, route))
}

fn clear_preview_ui(win: &AppWindow, state: &mut UiControllerState) {
    state.current_plan = None;
    state.applied_km.clear();
    state.applied_used_time.clear();
    win.set_has_preview(false);
    win.set_preview_dirty(false);
}

fn apply_active_job_ui(win: &AppWindow, job: Option<&PendingRunJob>) {
    match job {
        Some(j) => {
            win.set_has_active_job(true);
            win.set_active_job_title(SharedString::from(match j.state {
                JobState::Active => "正在提交跑步数据…",
                JobState::Delayed => "跑步已加入本地定时队列",
            }));
            win.set_active_job_detail(SharedString::from(format!(
                "{} · {} km · {} · {}",
                j.track.route_name, j.track.km, j.track.used_time, j.track.device_model
            )));
            win.set_active_job_countdown(SharedString::from(format!(
                "剩余 {}",
                format_remaining_seconds(j.scheduled_at, Utc::now())
            )));
        }
        None => {
            win.set_has_active_job(false);
            win.set_active_job_countdown(SharedString::default());
        }
    }
}

fn load_tasks_async(
    rt: &tokio::runtime::Runtime,
    client: MiniProgramClient,
    win_weak: slint::Weak<AppWindow>,
    ctrl: Arc<Mutex<UiControllerState>>,
    profile: StudentProfile,
) {
    if let Some(win) = win_weak.upgrade() {
        win.set_tasks_loading(true);
        win.set_run_error(SharedString::default());
    }
    rt.spawn(async move {
        let res = get_sunrun_tasks(&client, &profile.token, &profile.stu_number, &profile.campus_id).await;
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(win) = win_weak.upgrade() {
                win.set_tasks_loading(false);
                match res {
                    Ok(tasks) => {
                        let mut guard = ctrl.lock().unwrap();
                        guard.tasks = tasks;
                        guard.selected_task_idx = 0;
                        guard.selected_route_idx = 0;
                        clear_preview_ui(&win, &mut guard);
                        sync_task_selection(&win, &mut guard);
                    }
                    Err(err) => {
                        win.set_run_error(SharedString::from(err));
                    }
                }
            }
        });
    });
}

fn load_morning_async(
    rt: &tokio::runtime::Runtime,
    client: MiniProgramClient,
    win_weak: slint::Weak<AppWindow>,
    ctrl: Arc<Mutex<UiControllerState>>,
    profile: StudentProfile,
) {
    if let Some(win) = win_weak.upgrade() {
        win.set_morning_loading(true);
        win.set_morning_error(SharedString::default());
    }
    rt.spawn(async move {
        let res = get_morning_task(&client, &profile.token, &profile.stu_number).await;
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(win) = win_weak.upgrade() {
                win.set_morning_loading(false);
                match res {
                    Ok(task) => {
                        let names: Vec<SharedString> = task
                            .sign_point_list
                            .iter()
                            .map(|p| SharedString::from(format!("{}（{}）", p.point_name, p.point_id)))
                            .collect();
                        win.set_morning_summary(SharedString::from(format!(
                            "日期：{} 至 {} · 时段：{}-{} · 今日进度：{}/{} · 范围：{} 米",
                            task.start_date,
                            task.end_date,
                            task.start_time,
                            task.end_time,
                            task.day_comp_sign_count,
                            task.day_need_sign_count,
                            task.offset_range
                        )));
                        win.set_morning_point_names(ModelRc::new(VecModel::from(names)));
                        win.set_selected_morning_point(0);
                        win.set_morning_has_task(true);
                        ctrl.lock().unwrap().morning_task = Some(task);
                    }
                    Err(err) => {
                        win.set_morning_has_task(false);
                        win.set_morning_error(SharedString::from(err));
                    }
                }
            }
        });
    });
}

fn sync_window_size(win: &AppWindow) {
    let (w, h) = if !win.get_logged_in() {
        let mut h = 230.0_f32;
        if win.get_help_open() {
            h += 125.0;
        }
        if !win.get_login_error().is_empty() {
            h += 52.0;
        }
        (480.0, h)
    } else if win.get_active_tab() == 1 {
        let mut h = 390.0_f32;
        if win.get_morning_has_result() {
            h += 52.0;
        }
        if !win.get_morning_error().is_empty() {
            h += 52.0;
        }
        (640.0, h)
    } else {
        let mut h = 425.0_f32;
        if win.get_is_custom_device() {
            h += 84.0;
        }
        if win.get_has_preview() {
            h += 165.0;
        } else if win.get_has_active_job() || win.get_has_run_result() {
            h += 95.0;
        }
        if !win.get_run_error().is_empty() {
            h += 52.0;
        }
        (640.0, h)
    };
    win.window().set_size(slint::LogicalSize::new(w, h));
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let rt = Arc::new(tokio::runtime::Runtime::new()?);
    let _rt_guard = rt.enter();

    let storage = AppStorage::new(AppStorage::default_dir());
    let client = MiniProgramClient::new(None)?;
    let (events_tx, mut events_rx) = mpsc::unbounded_channel::<SchedulerEvent>();
    let scheduler = LocalRunScheduler::new(client.clone(), storage.clone(), events_tx);
    scheduler.restore_pending_jobs();

    let initial_state = storage.load_state();
    let ctrl = Arc::new(Mutex::new(UiControllerState {
        app_state: initial_state.clone(),
        ..Default::default()
    }));

    let win = AppWindow::new()?;
    win.set_device_names(device_combo_labels());
    win.set_selected_device_index(device_index_for_id(&initial_state.device_id));
    win.set_is_custom_device(initial_state.device_id == CUSTOM_DEVICE_ID);
    win.set_custom_device_brand(SharedString::from(initial_state.custom_device.brand.as_str()));
    win.set_custom_device_model(SharedString::from(initial_state.custom_device.model.as_str()));
    win.set_custom_device_system(SharedString::from(initial_state.custom_device.system.as_str()));
    win.set_custom_device_version(SharedString::from(initial_state.custom_device.version.as_str()));
    if initial_state.profile.is_some() {
        win.set_logged_in(true);
    }
    sync_window_size(&win);

    // Custom frameless window controls
    {
        let win_weak = win.as_weak();
        win.on_drag_window(move |dx, dy| {
            if let Some(win) = win_weak.upgrade() {
                let scale = win.window().scale_factor();
                let pos = win.window().position();
                let new_x = pos.x + (dx * scale).round() as i32;
                let new_y = pos.y + (dy * scale).round() as i32;
                win.window().set_position(slint::PhysicalPosition::new(new_x, new_y));
            }
        });
    }
    {
        let win_weak = win.as_weak();
        win.on_minimize_window(move || {
            if let Some(win) = win_weak.upgrade() {
                win.window().set_minimized(true);
            }
        });
    }
    {
        let win_weak = win.as_weak();
        win.on_close_window(move || {
            if let Some(win) = win_weak.upgrade() {
                let _ = win.hide();
            }
        });
    }

    if let Some(ref profile) = initial_state.profile {
        win.set_logged_in(true);
        win.set_stu_name(SharedString::from(profile.stu_name.as_str()));
        win.set_stu_meta(SharedString::from(format!(
            "{} / {}",
            profile.stu_number, profile.school_name
        )));
        let active = scheduler
            .current_jobs(&profile.school_code, &profile.stu_number)
            .into_iter()
            .next();
        ctrl.lock().unwrap().active_job = active.clone();
        apply_active_job_ui(&win, active.as_ref());
        load_tasks_async(
            &rt,
            client.clone(),
            win.as_weak(),
            ctrl.clone(),
            profile.clone(),
        );
    }

    // Bridge scheduler events to Slint UI
    {
        let win_weak = win.as_weak();
        let ctrl_ev = ctrl.clone();
        rt.spawn(async move {
            while let Some(ev) = events_rx.recv().await {
                let win_weak2 = win_weak.clone();
                let ctrl_ev2 = ctrl_ev.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    let Some(win) = win_weak2.upgrade() else { return };
                    let mut guard = ctrl_ev2.lock().unwrap();
                    match ev {
                        SchedulerEvent::JobsUpdated(jobs) => {
                            let active = guard
                                .app_state
                                .profile
                                .as_ref()
                                .and_then(|p| {
                                    jobs.into_iter()
                                        .find(|j| j.stu_number == p.stu_number && j.school_code == p.school_code)
                                });
                            guard.active_job = active.clone();
                            apply_active_job_ui(&win, active.as_ref());
                            sync_window_size(&win);
                        }
                        SchedulerEvent::Completed(res) => {
                            guard.active_job = None;
                            apply_active_job_ui(&win, None);
                            win.set_has_run_result(true);
                            win.set_run_result_detail(SharedString::from(format!(
                                "{} · {} km · {} · 配速 {} · {} 步",
                                res.track.route_name,
                                res.track.km,
                                res.track.used_time,
                                res.track.avg_speed,
                                res.track.steps
                            )));
                            win.set_run_result_session(SharedString::from(format!(
                                "场次 {}",
                                res.scantron_id
                            )));
                            sync_window_size(&win);
                            let summary = format!("{} · {} km 跑步已完成", res.track.route_name, res.track.km);
                            let body = format!(
                                "用时 {} · 配速 {} · 场次 {}",
                                res.track.used_time, res.track.avg_speed, res.scantron_id
                            );
                            std::thread::spawn(move || {
                                let _ = notify_rust::Notification::new()
                                    .appname("Totoro Sunrun")
                                    .summary(&summary)
                                    .body(&body)
                                    .show();
                            });
                        }
                        SchedulerEvent::Failed { reason, .. } => {
                            guard.active_job = None;
                            apply_active_job_ui(&win, None);
                            win.set_run_error(SharedString::from(reason.as_str()));
                            sync_window_size(&win);
                            let body = reason;
                            std::thread::spawn(move || {
                                let _ = notify_rust::Notification::new()
                                    .appname("Totoro Sunrun")
                                    .summary("跑步任务提交失败")
                                    .body(&body)
                                    .show();
                            });
                        }
                    }
                });
            }
        });
    }

    // 1-second UI countdown timer
    let countdown_timer = slint::Timer::default();
    {
        let win_weak = win.as_weak();
        let ctrl_t = ctrl.clone();
        countdown_timer.start(slint::TimerMode::Repeated, Duration::from_secs(1), move || {
            let Some(win) = win_weak.upgrade() else { return };
            let guard = ctrl_t.lock().unwrap();
            if let Some(ref job) = guard.active_job {
                win.set_active_job_countdown(SharedString::from(format!(
                    "剩余 {}",
                    format_remaining_seconds(job.scheduled_at, Utc::now())
                )));
            }
        });
    }

    // Login callback
    {
        let rt_c = rt.clone();
        let client_c = client.clone();
        let storage_c = storage.clone();
        let scheduler_c = scheduler.clone();
        let ctrl_c = ctrl.clone();
        let win_weak = win.as_weak();
        win.on_login_clicked(move |token_str| {
            let Some(win) = win_weak.upgrade() else { return };
            win.set_login_busy(true);
            win.set_login_error(SharedString::default());
            let rt_inner = rt_c.clone();
            let client_inner = client_c.clone();
            let storage_inner = storage_c.clone();
            let scheduler_inner = scheduler_c.clone();
            let ctrl_inner = ctrl_c.clone();
            let win_weak2 = win_weak.clone();
            let raw = token_str.to_string();
            rt_c.spawn(async move {
                let res = login_with_token(&client_inner, &raw).await;
                let _ = slint::invoke_from_event_loop(move || {
                    let Some(win) = win_weak2.upgrade() else { return };
                    win.set_login_busy(false);
                    match res {
                        Ok(profile) => {
                            {
                                let mut guard = ctrl_inner.lock().unwrap();
                                guard.app_state.profile = Some(profile.clone());
                                let _ = storage_inner.save_state(&guard.app_state);
                                let active = scheduler_inner
                                    .current_jobs(&profile.school_code, &profile.stu_number)
                                    .into_iter()
                                    .next();
                                guard.active_job = active.clone();
                                apply_active_job_ui(&win, active.as_ref());
                            }
                            win.set_token_input(SharedString::default());
                            win.set_logged_in(true);
                            sync_window_size(&win);
                            win.set_stu_name(SharedString::from(profile.stu_name.as_str()));
                            win.set_stu_meta(SharedString::from(format!(
                                "{} / {}",
                                profile.stu_number, profile.school_name
                            )));
                            load_tasks_async(
                                &rt_inner,
                                client_inner,
                                win_weak2,
                                ctrl_inner,
                                profile,
                            );
                        }
                        Err(err) => {
                            win.set_login_error(SharedString::from(err.to_string()));
                            sync_window_size(&win);
                        }
                    }
                });
            });
        });
    }

    // Extract token from WeChatAppEx.exe memory and auto-login
    {
        let win_weak = win.as_weak();
        win.on_extract_token_clicked(move || {
            let Some(win) = win_weak.upgrade() else { return };
            win.set_login_busy(true);
            win.set_login_error(SharedString::default());
            let win_weak2 = win_weak.clone();
            tokio::task::spawn_blocking(move || {
                let res = extract_token();
                let _ = slint::invoke_from_event_loop(move || {
                    let Some(win) = win_weak2.upgrade() else { return };
                    match res {
                        Ok(token) => {
                            win.set_token_input(SharedString::from(token.as_str()));
                            win.invoke_login_clicked(SharedString::from(token));
                        }
                        Err(err) => {
                            win.set_login_busy(false);
                            win.set_login_error(SharedString::from(err));
                            sync_window_size(&win);
                        }
                    }
                });
            });
        });
    }

    // Toggle help callback (dynamically resize login window)
    {
        let win_weak = win.as_weak();
        win.on_toggle_help_clicked(move || {
            let Some(win) = win_weak.upgrade() else { return };
            win.set_help_open(!win.get_help_open());
            sync_window_size(&win);
        });
    }

    // Tab change callback
    {
        let rt_c = rt.clone();
        let client_c = client.clone();
        let ctrl_c = ctrl.clone();
        let win_weak = win.as_weak();
        win.on_tab_changed(move |tab| {
            let Some(win) = win_weak.upgrade() else { return };
            win.set_active_tab(tab);
            if tab == 1 && !win.get_morning_has_task() && !win.get_morning_loading() {
                let profile = ctrl_c.lock().unwrap().app_state.profile.clone();
                if let Some(p) = profile {
                    load_morning_async(&rt_c, client_c.clone(), win_weak.clone(), ctrl_c.clone(), p);
                }
            }
            sync_window_size(&win);
        });
    }

    // Logout callback
    {
        let storage_c = storage.clone();
        let ctrl_c = ctrl.clone();
        let win_weak = win.as_weak();
        win.on_logout_clicked(move || {
            let Some(win) = win_weak.upgrade() else { return };
            let mut guard = ctrl_c.lock().unwrap();
            guard.app_state.profile = None;
            guard.tasks.clear();
            guard.morning_task = None;
            clear_preview_ui(&win, &mut guard);
            let _ = storage_c.save_state(&guard.app_state);
            win.set_logged_in(false);
            win.set_has_run_result(false);
            win.set_morning_has_task(false);
            win.set_morning_has_result(false);
            sync_window_size(&win);
        });
    }

    // Refresh tasks callback
    {
        let rt_c = rt.clone();
        let client_c = client.clone();
        let ctrl_c = ctrl.clone();
        let win_weak = win.as_weak();
        win.on_refresh_tasks_clicked(move || {
            let profile = ctrl_c.lock().unwrap().app_state.profile.clone();
            if let Some(p) = profile {
                load_tasks_async(&rt_c, client_c.clone(), win_weak.clone(), ctrl_c.clone(), p);
            }
        });
    }

    // Task / route / device selection callbacks
    {
        let ctrl_c = ctrl.clone();
        let win_weak = win.as_weak();
        win.on_task_changed(move |idx| {
            let Some(win) = win_weak.upgrade() else { return };
            let mut guard = ctrl_c.lock().unwrap();
            guard.selected_task_idx = idx.max(0) as usize;
            guard.selected_route_idx = 0;
            clear_preview_ui(&win, &mut guard);
            sync_task_selection(&win, &mut guard);
            sync_window_size(&win);
        });
    }
    {
        let ctrl_c = ctrl.clone();
        let win_weak = win.as_weak();
        win.on_route_changed(move |idx| {
            let Some(win) = win_weak.upgrade() else { return };
            let mut guard = ctrl_c.lock().unwrap();
            guard.selected_route_idx = idx.max(0) as usize;
            clear_preview_ui(&win, &mut guard);
            sync_window_size(&win);
        });
    }
    {
        let storage_c = storage.clone();
        let ctrl_c = ctrl.clone();
        let win_weak = win.as_weak();
        win.on_device_changed(move |idx| {
            let Some(win) = win_weak.upgrade() else { return };
            let mut guard = ctrl_c.lock().unwrap();
            let id = device_id_for_index(idx);
            let is_custom = id == CUSTOM_DEVICE_ID;
            guard.app_state.device_id = id;
            let _ = storage_c.save_state(&guard.app_state);
            win.set_is_custom_device(is_custom);
            clear_preview_ui(&win, &mut guard);
            sync_window_size(&win);
        });
    }
    {
        let storage_c = storage.clone();
        let ctrl_c = ctrl.clone();
        let win_weak = win.as_weak();
        win.on_custom_device_edited(move || {
            let Some(win) = win_weak.upgrade() else { return };
            let mut guard = ctrl_c.lock().unwrap();
            guard.app_state.custom_device.brand = win.get_custom_device_brand().to_string();
            guard.app_state.custom_device.model = win.get_custom_device_model().to_string();
            guard.app_state.custom_device.system = win.get_custom_device_system().to_string();
            guard.app_state.custom_device.version = win.get_custom_device_version().to_string();
            let _ = storage_c.save_state(&guard.app_state);
            clear_preview_ui(&win, &mut guard);
            sync_window_size(&win);
        });
    }

    // Generate preview helper
    let generate_preview = Rc::new({
        let ctrl_c = ctrl.clone();
        let win_weak = win.as_weak();
        move |overrides: Option<PlanOverrides>| {
            let Some(win) = win_weak.upgrade() else { return };
            win.set_run_error(SharedString::default());
            win.set_has_run_result(false);
            let mut guard = ctrl_c.lock().unwrap();
            let Some(profile) = guard.app_state.profile.clone() else { return };
            let Some((task, route)) = selected_task_and_route(&guard) else {
                win.set_run_error(SharedString::from("当前没有可用跑步任务"));
                return;
            };
            let device = resolve_device_profile(
                Some(&guard.app_state.device_id),
                Some(&guard.app_state.custom_device),
                Some(&profile.school_code),
                Some(&profile.stu_number),
            );
            let plan = create_run_plan(&task, device, overrides);
            match summarize_run_plan(route.as_ref(), &plan) {
                Ok(summary) => {
                    guard.current_plan = Some(plan);
                    guard.applied_km = summary.km.clone();
                    guard.applied_used_time = summary.used_time.clone();
                    win.set_preview_route_name(SharedString::from(summary.route_name));
                    win.set_preview_km(SharedString::from(summary.km));
                    win.set_preview_used_time(SharedString::from(summary.used_time));
                    win.set_preview_avg_speed(SharedString::from(summary.avg_speed));
                    win.set_preview_steps(SharedString::from(summary.steps));
                    win.set_preview_fit_degree(SharedString::from(summary.fit_degree));
                    win.set_preview_device_model(SharedString::from(summary.device_model));
                    win.set_preview_dirty(false);
                    win.set_has_preview(true);
                    sync_window_size(&win);
                }
                Err(err) => {
                    win.set_run_error(SharedString::from(err));
                    sync_window_size(&win);
                }
            }
        }
    });

    {
        let gen_c = generate_preview.clone();
        win.on_generate_preview_clicked(move || gen_c(None));
    }

    // Live km / usedTime edit handlers
    {
        let ctrl_c = ctrl.clone();
        let win_weak = win.as_weak();
        let recalc = move |win: &AppWindow, guard: &UiControllerState| {
            let km_val = win.get_preview_km().to_string();
            let time_val = win.get_preview_used_time().to_string();
            let dirty = km_val != guard.applied_km || time_val != guard.applied_used_time;
            win.set_preview_dirty(dirty);
            if let (Ok(km), Some(secs)) = (km_val.parse::<f64>(), parse_used_time(&time_val)) {
                let meters = (km * 1000.0).round();
                if meters >= 200.0 && meters <= 50_000.0 && secs >= 60 {
                    let m = summarize_metrics(meters, secs);
                    win.set_preview_avg_speed(SharedString::from(m.avg_speed));
                    win.set_preview_steps(SharedString::from(m.steps));
                }
            }
        };

        let ctrl_km = ctrl_c.clone();
        let win_km = win_weak.clone();
        let recalc_km = recalc.clone();
        win.on_km_edited(move |val| {
            let Some(win) = win_km.upgrade() else { return };
            let sanitized = sanitize_mileage_input(&val);
            if sanitized != val.as_str() {
                win.set_preview_km(SharedString::from(sanitized));
            }
            let guard = ctrl_km.lock().unwrap();
            recalc_km(&win, &guard);
        });

        let ctrl_t = ctrl_c;
        let win_t = win_weak;
        win.on_used_time_edited(move |_| {
            let Some(win) = win_t.upgrade() else { return };
            let guard = ctrl_t.lock().unwrap();
            recalc(&win, &guard);
        });
    }

    {
        let gen_c = generate_preview;
        let win_weak = win.as_weak();
        win.on_regenerate_preview_clicked(move || {
            let Some(win) = win_weak.upgrade() else { return };
            let km = win.get_preview_km().to_string();
            let used_time = win.get_preview_used_time().to_string();
            match parse_plan_overrides(&km, &used_time) {
                Ok(ov) => gen_c(Some(ov)),
                Err(err) => win.set_run_error(SharedString::from(err)),
            }
        });
    }

    // Start run callback
    {
        let rt_c = rt.clone();
        let scheduler_c = scheduler.clone();
        let ctrl_c = ctrl.clone();
        let win_weak = win.as_weak();
        win.on_start_run_clicked(move || {
            let Some(win) = win_weak.upgrade() else { return };
            let (profile, task, route, plan) = {
                let guard = ctrl_c.lock().unwrap();
                let Some(profile) = guard.app_state.profile.clone() else { return };
                let Some((task, route)) = selected_task_and_route(&guard) else { return };
                let Some(plan) = guard.current_plan.clone() else { return };
                (profile, task, route, plan)
            };
            win.set_preview_busy(true);
            win.set_run_error(SharedString::default());
            let scheduler_inner = scheduler_c.clone();
            let ctrl_inner = ctrl_c.clone();
            let win_weak2 = win_weak.clone();
            rt_c.spawn(async move {
                let res = scheduler_inner
                    .start_and_schedule(
                        &profile.token,
                        &profile.stu_number,
                        &profile.school_code,
                        task,
                        route,
                        plan,
                    )
                    .await;
                let _ = slint::invoke_from_event_loop(move || {
                    let Some(win) = win_weak2.upgrade() else { return };
                    win.set_preview_busy(false);
                    match res {
                        Ok(job) => {
                            let mut guard = ctrl_inner.lock().unwrap();
                            clear_preview_ui(&win, &mut guard);
                            guard.active_job = Some(job.clone());
                            apply_active_job_ui(&win, Some(&job));
                            sync_window_size(&win);
                        }
                        Err(err) => {
                            win.set_run_error(SharedString::from(err));
                            sync_window_size(&win);
                        }
                    }
                });
            });
        });
    }

    // Morning sign callbacks
    {
        let rt_c = rt.clone();
        let client_c = client.clone();
        let ctrl_c = ctrl.clone();
        let win_weak = win.as_weak();
        win.on_refresh_morning_clicked(move || {
            let profile = ctrl_c.lock().unwrap().app_state.profile.clone();
            if let Some(p) = profile {
                load_morning_async(&rt_c, client_c.clone(), win_weak.clone(), ctrl_c.clone(), p);
            }
        });
    }
    {
        let rt_c = rt.clone();
        let client_c = client.clone();
        let ctrl_c = ctrl.clone();
        let win_weak = win.as_weak();
        win.on_submit_morning_clicked(move |idx| {
            let Some(win) = win_weak.upgrade() else { return };
            let (profile, point_id, phone_info) = {
                let guard = ctrl_c.lock().unwrap();
                let Some(profile) = guard.app_state.profile.clone() else { return };
                let Some(ref task) = guard.morning_task else { return };
                let Some(point) = task.sign_point_list.get(idx.max(0) as usize) else { return };
                let dev = resolve_device_profile(
                    Some(&guard.app_state.device_id),
                    Some(&guard.app_state.custom_device),
                    Some(&profile.school_code),
                    Some(&profile.stu_number),
                );
                (profile, point.point_id.clone(), dev.phone_info)
            };
            win.set_morning_loading(true);
            win.set_morning_error(SharedString::default());
            win.set_morning_has_result(false);
            let rt_inner = rt_c.clone();
            let client_inner = client_c.clone();
            let ctrl_inner = ctrl_c.clone();
            let win_weak2 = win_weak.clone();
            rt_c.spawn(async move {
                let res = submit_morning_sign(
                    &client_inner,
                    &profile.token,
                    &profile.stu_number,
                    &point_id,
                    &phone_info,
                )
                .await;
                let _ = slint::invoke_from_event_loop(move || {
                    let Some(win) = win_weak2.upgrade() else { return };
                    win.set_morning_loading(false);
                    match res {
                        Ok(r) => {
                            win.set_morning_has_result(true);
                            win.set_morning_result_ok(r.accepted);
                            win.set_morning_result_text(SharedString::from(format!(
                                "{}（{}）",
                                r.message, r.submitted_at
                            )));
                            sync_window_size(&win);
                            load_morning_async(
                                &rt_inner,
                                client_inner,
                                win_weak2,
                                ctrl_inner,
                                profile,
                            );
                        }
                        Err(err) => {
                            win.set_morning_error(SharedString::from(err));
                            sync_window_size(&win);
                        }
                    }
                });
            });
        });
    }

    win.show()?;
    slint::Timer::single_shot(Duration::from_millis(50), apply_win11_rounded_corners);
    win.run()?;
    Ok(())
}

#[cfg(windows)]
fn apply_win11_rounded_corners() {
    use std::ffi::c_void;
    use std::mem::size_of;
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows_sys::Win32::Graphics::Dwm::{
        DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE,
        DWMWCP_ROUND,
    };
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::Controls::MARGINS;
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumThreadWindows, IsWindowVisible};

    unsafe extern "system" fn cb(hwnd: HWND, _lparam: LPARAM) -> BOOL {
        if IsWindowVisible(hwnd) != 0 {
            let preference = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE as u32,
                &preference as *const _ as *const c_void,
                size_of::<i32>() as u32,
            );
            let margins = MARGINS {
                cxLeftWidth: 1,
                cxRightWidth: 1,
                cyTopHeight: 1,
                cyBottomHeight: 1,
            };
            let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
        }
        1
    }

    unsafe {
        EnumThreadWindows(GetCurrentThreadId(), Some(cb), 0);
    }
}

#[cfg(not(windows))]
fn apply_win11_rounded_corners() {}
