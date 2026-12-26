mod clash_ipc;
mod models;
mod rules_engine;
mod scanner;
mod traffic;
mod updater;

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use chrono::Local;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Manager, State, WindowEvent};

use crate::clash_ipc::{detect_clash_dir, inspect_clash_status};
use crate::models::{ApplyResult, ClashStatus, GateConfig, RunningProcess};
use crate::rules_engine::{apply_to_clash, preview_rules};
use crate::scanner::{build_default_apps, list_running_processes};
use crate::traffic::{build_report, spawn_traffic_sampler, TrafficRecorder, TrafficReport};
use crate::updater::{
    build_app_meta, check_latest_release, download_and_install, open_directory_in_explorer,
    open_url_in_browser, save_token_override, AppMeta, UpdateCheckResult,
};

struct AppState {
    recorder: Arc<Mutex<TrafficRecorder>>,
}

fn app_data_dir() -> PathBuf {
    let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
    base.join("ClashGate")
}

fn gate_config_path() -> PathBuf {
    app_data_dir().join("config.json")
}

fn load_or_init_config() -> GateConfig {
    let path = gate_config_path();
    if let Ok(text) = fs::read_to_string(&path) {
        if let Ok(cfg) = serde_json::from_str::<GateConfig>(&text) {
            return cfg;
        }
    }
    GateConfig {
        whitelist_enabled: true,
        proxy_group: "auto".to_string(),
        clash_dir_override: None,
        theme: "system".to_string(),
        minimize_to_tray: true,
        silent_update_check: true,
        apps: build_default_apps(),
        last_applied: None,
    }
}

fn save_config_to_disk(cfg: &GateConfig) -> Result<(), String> {
    let path = gate_config_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建配置目录失败: {}", e))?;
    }
    let json = serde_json::to_string_pretty(cfg).map_err(|e| format!("序列化失败: {}", e))?;
    fs::write(&path, json).map_err(|e| format!("保存配置失败: {}", e))
}

#[tauri::command]
fn get_config() -> GateConfig {
    load_or_init_config()
}

#[tauri::command]
fn save_config(config: GateConfig) -> Result<GateConfig, String> {
    save_config_to_disk(&config)?;
    Ok(config)
}

#[tauri::command]
fn reset_default_apps(mut config: GateConfig) -> Result<GateConfig, String> {
    config.apps = build_default_apps();
    save_config_to_disk(&config)?;
    Ok(config)
}

#[tauri::command]
fn get_clash_status(override_dir: Option<String>) -> ClashStatus {
    inspect_clash_status(override_dir.as_deref())
}

#[tauri::command]
fn get_running_processes() -> Vec<RunningProcess> {
    list_running_processes()
}

#[tauri::command]
fn get_preview_rules(config: GateConfig) -> Vec<String> {
    let dir = detect_clash_dir(config.clash_dir_override.as_deref());
    preview_rules(&config, dir.as_deref())
}

#[tauri::command]
fn apply_whitelist(mut config: GateConfig) -> Result<ApplyResult, String> {
    let result = apply_to_clash(&config);
    if result.success {
        config.last_applied = Some(Local::now().format("%Y-%m-%d %H:%M:%S").to_string());
        save_config_to_disk(&config)?;
    }
    Ok(result)
}

#[tauri::command]
fn get_traffic_stats(
    state: State<'_, AppState>,
    range: String,
    app_filter: Option<String>,
) -> TrafficReport {
    let today = Local::now().date_naive();
    if let Ok(rec) = state.recorder.lock() {
        build_report(&rec.store, &range, app_filter.as_deref(), today, rec.recording)
    } else {
        TrafficReport {
            range,
            app_filter,
            proxy_bytes: 0,
            direct_bytes: 0,
            total_bytes: 0,
            proxy_ratio: 0.0,
            buckets: Vec::new(),
            apps: Vec::new(),
            recording: false,
        }
    }
}

#[tauri::command]
fn clear_traffic_stats(state: State<'_, AppState>) -> Result<(), String> {
    if let Ok(mut rec) = state.recorder.lock() {
        rec.clear();
        Ok(())
    } else {
        Err("流量记录器正忙".to_string())
    }
}

#[tauri::command]
fn get_app_meta() -> AppMeta {
    build_app_meta(&app_data_dir())
}

#[tauri::command]
async fn check_for_updates() -> Result<UpdateCheckResult, String> {
    let dir = app_data_dir();
    tauri::async_runtime::spawn_blocking(move || check_latest_release(&dir))
        .await
        .map_err(|e| format!("检查更新任务异常: {}", e))?
}

#[tauri::command]
async fn download_and_install_update(
    app: tauri::AppHandle,
    update: UpdateCheckResult,
) -> Result<(), String> {
    let dir = app_data_dir();
    let app_for_dl = app.clone();
    tauri::async_runtime::spawn_blocking(move || download_and_install(&app_for_dl, &dir, &update))
        .await
        .map_err(|e| format!("更新任务异常: {}", e))??;

    if let Some(st) = app.try_state::<AppState>() {
        if let Ok(mut rec) = st.recorder.lock() {
            rec.flush_if_needed(true);
        }
    }

    let app_for_exit = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(250));
        app_for_exit.exit(0);
    });
    Ok(())
}

#[tauri::command]
fn save_updater_token(token: String) -> Result<AppMeta, String> {
    let dir = app_data_dir();
    save_token_override(&dir, &token)?;
    Ok(build_app_meta(&dir))
}

#[tauri::command]
fn open_external_url(url: String) -> Result<(), String> {
    open_url_in_browser(&url)
}

#[tauri::command]
fn open_data_dir() -> Result<(), String> {
    open_directory_in_explorer(&app_data_dir())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let traffic_path = app_data_dir().join("traffic.json");
    let recorder = Arc::new(Mutex::new(TrafficRecorder::new(traffic_path)));
    spawn_traffic_sampler(Arc::clone(&recorder));

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState {
            recorder: Arc::clone(&recorder),
        })
        .setup(|app| {
            let show_i = MenuItem::with_id(app, "show", "打开 ClashGate", true, None::<&str>)?;
            let quit_i = MenuItem::with_id(app, "quit", "退出", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show_i, &quit_i])?;

            let mut builder = TrayIconBuilder::new()
                .menu(&menu)
                .tooltip("ClashGate - 白名单与流量统计")
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "show" => {
                        if let Some(win) = app.get_webview_window("main") {
                            let _ = win.show();
                            let _ = win.unminimize();
                            let _ = win.set_focus();
                        }
                    }
                    "quit" => {
                        if let Some(st) = app.try_state::<AppState>() {
                            if let Ok(mut rec) = st.recorder.lock() {
                                rec.flush_if_needed(true);
                            }
                        }
                        app.exit(0);
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        let app = tray.app_handle();
                        if let Some(win) = app.get_webview_window("main") {
                            let _ = win.show();
                            let _ = win.unminimize();
                            let _ = win.set_focus();
                        }
                    }
                });

            if let Some(icon) = app.default_window_icon() {
                builder = builder.icon(icon.clone());
            }
            let _ = builder.build(app)?;
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let cfg = load_or_init_config();
                if cfg.minimize_to_tray {
                    api.prevent_close();
                    let _ = window.hide();
                } else if let Some(st) = window.app_handle().try_state::<AppState>() {
                    if let Ok(mut rec) = st.recorder.lock() {
                        rec.flush_if_needed(true);
                    }
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_config,
            save_config,
            reset_default_apps,
            get_clash_status,
            get_running_processes,
            get_preview_rules,
            apply_whitelist,
            get_traffic_stats,
            clear_traffic_stats,
            get_app_meta,
            check_for_updates,
            download_and_install_update,
            save_updater_token,
            open_external_url,
            open_data_dir
        ])
        .run(tauri::generate_context!())
        .expect("error while running ClashGate");
}
