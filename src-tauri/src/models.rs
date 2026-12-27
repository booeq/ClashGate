use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MatchType {
    /// Match all executables inside a directory (best for Electron/IDE apps with sub-processes)
    #[default]
    Dir,
    /// Match an exact executable full path
    Exe,
    /// Match by process executable filename (e.g., msedge.exe)
    Name,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProxyMode {
    /// All traffic from this app goes through proxy (LAN/localhost still DIRECT)
    #[default]
    ForceProxy,
    /// Only overseas traffic goes through proxy; domestic sites & downloads stay DIRECT
    SmartProxy,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AppEntry {
    pub id: String,
    pub name: String,
    pub category: String,
    pub enabled: bool,
    pub mode: ProxyMode,
    pub match_type: MatchType,
    pub pattern: String,
    pub extra_patterns: Vec<ExtraPattern>,
    pub note: String,
    pub detected: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ExtraPattern {
    pub match_type: MatchType,
    pub pattern: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GateConfig {
    pub whitelist_enabled: bool,
    /// "auto" or a specific proxy group name (e.g. "MESL", "PROXY")
    pub proxy_group: String,
    #[serde(default)]
    pub clash_dir_override: Option<String>,
    /// "system" | "light" | "dark"
    #[serde(default = "default_theme")]
    pub theme: String,
    #[serde(default = "default_true")]
    pub minimize_to_tray: bool,
    #[serde(default)]
    pub auto_start: bool,
    #[serde(default = "default_true")]
    pub silent_update_check: bool,
    pub apps: Vec<AppEntry>,
    #[serde(default)]
    pub last_applied: Option<String>,
}

impl Default for GateConfig {
    fn default() -> Self {
        Self {
            whitelist_enabled: true,
            proxy_group: "auto".to_string(),
            clash_dir_override: None,
            theme: default_theme(),
            minimize_to_tray: true,
            auto_start: false,
            silent_update_check: true,
            apps: Vec::new(),
            last_applied: None,
        }
    }
}

fn default_theme() -> String {
    "system".to_string()
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClashStatus {
    pub detected_dir: Option<String>,
    pub clash_running: bool,
    pub mihomo_running: bool,
    pub mihomo_version: Option<String>,
    pub tun_enabled: bool,
    pub system_proxy_enabled: bool,
    pub proxy_mode: Option<String>,
    pub pipe_name: Option<String>,
    pub proxy_groups: Vec<String>,
    pub whitelist_active_in_script: bool,
    pub has_backup: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunningProcess {
    pub name: String,
    pub path: String,
    pub dir: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApplyResult {
    pub success: bool,
    pub script_written: bool,
    pub hot_reloaded: bool,
    pub message: String,
    pub preview_rules: Vec<String>,
}
