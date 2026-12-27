mod clash_ipc;
mod models;
mod rules_engine;
mod scanner;
mod traffic;
mod updater;

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
#[cfg(target_os = "windows")]
const REG_RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(target_os = "windows")]
const REG_RUN_VALUE: &str = "ClashGate";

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
    clash_dir_override: Arc<Mutex<Option<String>>>,
}

fn app_data_dir() -> PathBuf {
    let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
    base.join("ClashGate")
}

fn gate_config_path() -> PathBuf {
    app_data_dir().join("config.json")
}

#[cfg(target_os = "windows")]
fn is_auto_start_enabled() -> bool {
    Command::new("reg")
        .args(["query", REG_RUN_KEY, "/v", REG_RUN_VALUE])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[cfg(not(target_os = "windows"))]
fn is_auto_start_enabled() -> bool {
    false
}

#[cfg(target_os = "windows")]
fn apply_auto_start_registry(enabled: bool) -> Result<(), String> {
    if enabled {
        let exe = std::env::current_exe().map_err(|e| format!("无法获取当前程序路径: {}", e))?;
        let cmd_val = format!("\"{}\" --silent", exe.to_string_lossy());
        let status = Command::new("reg")
            .args([
                "add",
                REG_RUN_KEY,
                "/v",
                REG_RUN_VALUE,
                "/t",
                "REG_SZ",
                "/d",
                &cmd_val,
                "/f",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .status()
            .map_err(|e| format!("写入注册表失败: {}", e))?;
        if !status.success() {
            return Err("写入 Windows 开机启动项失败".to_string());
        }
    } else {
        let _ = Command::new("reg")
            .args(["delete", REG_RUN_KEY, "/v", REG_RUN_VALUE, "/f"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn apply_auto_start_registry(_enabled: bool) -> Result<(), String> {
    Ok(())
}

fn load_or_init_config() -> GateConfig {
    let path = gate_config_path();
    if let Ok(text) = fs::read_to_string(&path) {
        match serde_json::from_str::<GateConfig>(&text) {
            Ok(cfg) => return cfg,
            Err(_) => {
                // Preserve corrupted or incompatible config before falling back to defaults.
                let ts = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let backup = app_data_dir().join(format!("config.corrupt-{ts}.bak"));
                let _ = fs::copy(&path, &backup);
            }
        }
    }
    GateConfig {
        whitelist_enabled: true,
        proxy_group: "auto".to_string(),
        clash_dir_override: None,
        theme: "system".to_string(),
        minimize_to_tray: true,
        auto_start: is_auto_start_enabled(),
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
    if path.exists() {
        let bak = app_data_dir().join("config.json.bak");
        let _ = fs::copy(&path, &bak);
    }
    let json = serde_json::to_string_pretty(cfg).map_err(|e| format!("序列化失败: {}", e))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, json).map_err(|e| format!("写入临时配置失败: {}", e))?;
    fs::rename(&tmp, &path).map_err(|e| format!("保存配置失败: {}", e))
}

#[tauri::command]
fn get_config() -> GateConfig {
    let mut cfg = load_or_init_config();
    cfg.auto_start = is_auto_start_enabled();
    cfg
}

#[tauri::command]
fn save_config(state: State<'_, AppState>, config: GateConfig) -> Result<GateConfig, String> {
    save_config_to_disk(&config)?;
    if let Ok(mut guard) = state.clash_dir_override.lock() {
        *guard = config.clash_dir_override.clone();
    }
    Ok(config)
}

#[tauri::command]
fn set_auto_start(enabled: bool) -> Result<GateConfig, String> {
    apply_auto_start_registry(enabled)?;
    let mut cfg = load_or_init_config();
    cfg.auto_start = enabled;
    save_config_to_disk(&cfg)?;
    Ok(cfg)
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
fn apply_whitelist(
    state: State<'_, AppState>,
    mut config: GateConfig,
) -> Result<ApplyResult, String> {
    let result = apply_to_clash(&config);
    if result.success {
        config.last_applied = Some(Local::now().format("%Y-%m-%d %H:%M:%S").to_string());
        save_config_to_disk(&config)?;
        if let Ok(mut guard) = state.clash_dir_override.lock() {
            *guard = config.clash_dir_override.clone();
        }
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
    let initial_override = load_or_init_config().clash_dir_override;
    let clash_dir_override = Arc::new(Mutex::new(initial_override));
    spawn_traffic_sampler(Arc::clone(&recorder), Arc::clone(&clash_dir_override));

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState {
            recorder: Arc::clone(&recorder),
            clash_dir_override,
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

            // Keep registry path fresh if user enabled auto-start and moved/upgraded the portable exe.
            if is_auto_start_enabled() {
                let _ = apply_auto_start_registry(true);
            }

            let start_silent = std::env::args().any(|a| a == "--silent");
            if !start_silent {
                if let Some(win) = app.get_webview_window("main") {
                    let _ = win.show();
                    let _ = win.set_focus();
                }
            }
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
            set_auto_start,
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
