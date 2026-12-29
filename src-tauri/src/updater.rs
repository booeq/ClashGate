use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use reqwest::blocking::Client;
use reqwest::header::{ACCEPT, LOCATION, USER_AGENT};
use reqwest::redirect::Policy;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::Emitter;

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub const APP_NAME: &str = "ClashGate";
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const REPO_URL: &str = "https://github.com/booeq/ClashGate";
pub const CHANGELOG_URL: &str = "https://github.com/booeq/ClashGate/blob/main/CHANGELOG.md";
pub const SELF_HOSTED_LATEST_URL: &str = "https://update.booeq.xyz/ClashGate/latest.json";
const UPDATE_PROGRESS_EVENT: &str = "update-progress";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppMeta {
    pub name: String,
    pub version: String,
    pub repo_url: String,
    pub releases_url: String,
    pub data_dir: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateCheckResult {
    pub current_version: String,
    pub latest_version: String,
    pub has_update: bool,
    pub release_notes: String,
    pub release_url: String,
    pub published_at: Option<String>,
    pub exe_asset_name: Option<String>,
    #[serde(default)]
    pub exe_asset_url: Option<String>,
    pub exe_download_url: Option<String>,
    pub exe_size: Option<u64>,
    #[serde(default)]
    pub exe_sha256: Option<String>,
    #[serde(default)]
    pub checksum_asset_url: Option<String>,
    pub checksum_download_url: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct SelfHostedAsset {
    #[serde(default)]
    filename: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    sha256: Option<String>,
    #[serde(default)]
    size: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
struct SelfHostedAssets {
    #[serde(default)]
    windows: Option<SelfHostedAsset>,
    #[serde(default)]
    checksum: Option<SelfHostedAsset>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SelfHostedManifest {
    #[serde(default)]
    version: String,
    #[serde(default)]
    tag: String,
    #[serde(default)]
    notes: String,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    assets: Option<SelfHostedAssets>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateProgressEvent {
    pub stage: String,
    pub downloaded: u64,
    pub total: u64,
    pub percent: f64,
    pub message: String,
}

fn user_agent() -> String {
    format!("{}/{}", APP_NAME, APP_VERSION)
}

fn normalize_sha256(raw: Option<&str>) -> Option<String> {
    let s = raw?.trim();
    if s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(s.to_ascii_lowercase())
    } else {
        None
    }
}

fn checked_self_hosted_url(raw: &str) -> Result<reqwest::Url, String> {
    let parsed = reqwest::Url::parse(raw.trim()).map_err(|_| "无效的更新源地址".to_string())?;
    if parsed.scheme() != "https"
        || !parsed
            .host_str()
            .is_some_and(|h| h.eq_ignore_ascii_case("update.booeq.xyz"))
        || parsed.port().is_some()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err("仅支持从自建更新源 (https://update.booeq.xyz) 下载".to_string());
    }
    Ok(parsed)
}

fn parse_self_hosted_manifest(body: &str, current_version: &str) -> Result<UpdateCheckResult, String> {
    let manifest: SelfHostedManifest =
        serde_json::from_str(body).map_err(|e| format!("解析自建更新清单失败: {}", e))?;
    let raw_ver = if !manifest.version.trim().is_empty() {
        manifest.version.trim()
    } else {
        manifest.tag.trim()
    };
    let latest_clean = raw_ver.trim_start_matches(['v', 'V']).to_string();
    if latest_clean.is_empty() {
        return Err("自建更新清单缺少版本号".to_string());
    }
    let assets = manifest
        .assets
        .ok_or_else(|| "自建更新清单缺少 assets".to_string())?;
    let win = assets
        .windows
        .ok_or_else(|| "自建更新清单缺少 windows 资产".to_string())?;
    let filename = win.filename.trim();
    let url = win.url.trim();
    if filename.is_empty() || url.is_empty() {
        return Err("windows 资产信息不完整".to_string());
    }
    checked_self_hosted_url(url)?;
    let checksum_dl = assets
        .checksum
        .map(|c| c.url.trim().to_string())
        .filter(|u| !u.is_empty() && checked_self_hosted_url(u).is_ok());

    Ok(UpdateCheckResult {
        current_version: current_version.to_string(),
        has_update: is_newer_version(current_version, &latest_clean),
        latest_version: latest_clean,
        release_notes: manifest.notes.trim().to_string(),
        release_url: CHANGELOG_URL.to_string(),
        published_at: manifest.published_at.filter(|s| !s.trim().is_empty()),
        exe_asset_name: Some(filename.to_string()),
        exe_asset_url: None,
        exe_download_url: Some(url.to_string()),
        exe_size: win.size,
        exe_sha256: normalize_sha256(win.sha256.as_deref()),
        checksum_asset_url: None,
        checksum_download_url: checksum_dl,
    })
}

fn run_hidden_command(program: &str, args: &[&str]) -> Command {
    let mut cmd = Command::new(program);
    cmd.args(args);
    #[cfg(target_os = "windows")]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

pub fn build_app_meta(data_dir: &Path) -> AppMeta {
    AppMeta {
        name: APP_NAME.to_string(),
        version: APP_VERSION.to_string(),
        repo_url: REPO_URL.to_string(),
        releases_url: CHANGELOG_URL.to_string(),
        data_dir: data_dir.to_string_lossy().to_string(),
    }
}

pub fn parse_semver(version: &str) -> Option<(u64, u64, u64)> {
    let cleaned = version.trim().trim_start_matches(['v', 'V']);
    if cleaned.is_empty() {
        return None;
    }
    let core = cleaned.split(['-', '+']).next().unwrap_or("").trim();
    let parts: Vec<&str> = core.split('.').collect();
    if parts.is_empty() || parts.len() > 3 {
        return None;
    }
    let major = parts[0].parse::<u64>().ok()?;
    let minor = parts
        .get(1)
        .map(|s| s.parse::<u64>())
        .transpose()
        .ok()?
        .unwrap_or(0);
    let patch = parts
        .get(2)
        .map(|s| s.parse::<u64>())
        .transpose()
        .ok()?
        .unwrap_or(0);
    Some((major, minor, patch))
}

pub fn is_newer_version(current: &str, latest: &str) -> bool {
    match (parse_semver(current), parse_semver(latest)) {
        (Some(cur), Some(lat)) => lat > cur,
        _ => false,
    }
}

pub fn parse_sha256sums(content: &str, target_filename: &str) -> Option<String> {
    let target_lower = target_filename.trim().to_ascii_lowercase();
    if target_lower.is_empty() {
        return None;
    }
    for raw_line in content.lines() {
        let line = raw_line.trim().trim_start_matches('\u{feff}');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut iter = line.split_whitespace();
        let hash = match iter.next() {
            Some(h) if h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit()) => h,
            _ => continue,
        };
        let rest = line[hash.len()..].trim().trim_start_matches('*').trim();
        if rest.is_empty() {
            continue;
        }
        let rest_lower = rest.to_ascii_lowercase();
        let basename_lower = Path::new(rest)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(rest)
            .to_ascii_lowercase();
        if rest_lower == target_lower || basename_lower == target_lower {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

fn to_hex_lower(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut s, "{:02x}", b);
    }
    s
}

fn fetch_self_hosted_stream(download_url: &str) -> Result<reqwest::blocking::Response, String> {
    let client = Client::builder()
        .redirect(Policy::none())
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(180))
        .build()
        .map_err(|e| format!("初始化 HTTP 客户端失败: {}", e))?;

    let mut url = checked_self_hosted_url(download_url)?;
    let mut resp = client
        .get(url.clone())
        .header(USER_AGENT, user_agent())
        .send()
        .map_err(|e| format!("下载资产失败: {}", e))?;

    for _ in 0..5 {
        if !resp.status().is_redirection() {
            break;
        }
        let loc = resp
            .headers()
            .get(LOCATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| url.join(s).ok())
            .ok_or_else(|| "下载重定向缺少有效的 Location".to_string())?;
        url = checked_self_hosted_url(loc.as_str())?;
        resp = client
            .get(url.clone())
            .header(USER_AGENT, user_agent())
            .send()
            .map_err(|e| format!("跟随下载重定向失败: {}", e))?;
    }

    if !resp.status().is_success() {
        return Err(format!("下载资产失败（HTTP {}）", resp.status().as_u16()));
    }
    Ok(resp)
}

pub fn check_latest_release() -> Result<UpdateCheckResult, String> {
    let client = Client::builder()
        .redirect(Policy::limited(5))
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(12))
        .build()
        .map_err(|e| format!("初始化 HTTP 客户端失败: {}", e))?;
    let resp = client
        .get(SELF_HOSTED_LATEST_URL)
        .header(ACCEPT, "application/json")
        .header(USER_AGENT, user_agent())
        .send()
        .map_err(|e| format!("连接自建更新源失败: {}", e))?;
    if !resp.status().is_success() {
        return Err(format!("自建更新源返回 HTTP {}", resp.status().as_u16()));
    }
    let body = resp
        .text()
        .map_err(|e| format!("读取自建更新清单失败: {}", e))?;
    parse_self_hosted_manifest(&body, APP_VERSION)
}

fn emit_progress(app: &tauri::AppHandle, stage: &str, downloaded: u64, total: u64, message: &str) {
    let percent = if total > 0 {
        ((downloaded as f64 / total as f64) * 100.0).clamp(0.0, 100.0)
    } else {
        0.0
    };
    let _ = app.emit(
        UPDATE_PROGRESS_EVENT,
        UpdateProgressEvent {
            stage: stage.to_string(),
            downloaded,
            total,
            percent,
            message: message.to_string(),
        },
    );
}

pub fn download_and_install(
    app: &tauri::AppHandle,
    update: &UpdateCheckResult,
) -> Result<(), String> {
    let exe_name = update
        .exe_asset_name
        .as_deref()
        .ok_or_else(|| "更新清单未包含 Windows 便携版 .exe 资产".to_string())?;
    let exe_url = update
        .exe_download_url
        .as_deref()
        .ok_or_else(|| "更新清单缺少 Windows 下载地址".to_string())?;
    checked_self_hosted_url(exe_url)?;

    let inline_sha = normalize_sha256(update.exe_sha256.as_deref());
    let checksum_url = update
        .checksum_download_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if inline_sha.is_none() && checksum_url.is_none() {
        return Err("更新清单缺少 SHA256SUMS.txt 或内联 SHA-256 校验值，已取消更新".to_string());
    }

    let temp_dir = std::env::temp_dir();
    let temp_exe = temp_dir.join("ClashGate-update.exe");

    emit_progress(
        app,
        "downloading",
        0,
        update.exe_size.unwrap_or(0),
        "正在连接自建更新源下载...",
    );

    let mut resp = fetch_self_hosted_stream(exe_url)?;

    let total = resp.content_length().or(update.exe_size).unwrap_or(0);
    let mut file = File::create(&temp_exe).map_err(|e| format!("创建临时更新文件失败: {}", e))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65536];
    let mut downloaded: u64 = 0;
    let mut last_emit = Instant::now();

    loop {
        let n = resp.read(&mut buf).map_err(|e| {
            let _ = fs::remove_file(&temp_exe);
            format!("读取下载流失败: {}", e)
        })?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n]).map_err(|e| {
            let _ = fs::remove_file(&temp_exe);
            format!("写入临时更新文件失败: {}", e)
        })?;
        hasher.update(&buf[..n]);
        downloaded += n as u64;

        if last_emit.elapsed() >= Duration::from_millis(120) {
            emit_progress(app, "downloading", downloaded, total, "正在下载新版本...");
            last_emit = Instant::now();
        }
    }
    file.flush()
        .map_err(|e| format!("刷新临时更新文件失败: {}", e))?;
    drop(file);

    let actual_sha = to_hex_lower(&hasher.finalize());
    emit_progress(
        app,
        "verifying",
        downloaded,
        total.max(downloaded),
        "正在校验 SHA-256...",
    );

    let expected_sha = if let Some(hash) = inline_sha {
        hash
    } else {
        let checksum_resp = fetch_self_hosted_stream(checksum_url.unwrap_or(""))?;
        let checksum_text = checksum_resp.text().map_err(|e| {
            let _ = fs::remove_file(&temp_exe);
            format!("读取 SHA256SUMS.txt 失败: {}", e)
        })?;

        parse_sha256sums(&checksum_text, exe_name).ok_or_else(|| {
            let _ = fs::remove_file(&temp_exe);
            format!("SHA256SUMS.txt 中未找到 {} 的校验记录", exe_name)
        })?
    };

    if actual_sha != expected_sha {
        let _ = fs::remove_file(&temp_exe);
        return Err(format!(
            "SHA-256 校验失败（期望 {}，实际 {}），已删除临时文件",
            &expected_sha[..12],
            &actual_sha[..12]
        ));
    }

    emit_progress(
        app,
        "installing",
        total.max(downloaded),
        total.max(downloaded),
        "校验通过，正在准备替换并重启...",
    );

    let current_exe =
        std::env::current_exe().map_err(|e| format!("无法获取当前程序路径: {}", e))?;
    let script_path = temp_dir.join("ClashGate-apply-update.ps1");
    let script_body = "\u{feff}$ErrorActionPreference = 'SilentlyContinue'\r\n\
$pidToWait = [int]$env:CG_PID\r\n\
$src = $env:CG_SRC\r\n\
$dst = $env:CG_DST\r\n\
$self = $env:CG_SCRIPT\r\n\
for ($i = 0; $i -lt 80; $i++) {\r\n\
    if (-not (Get-Process -Id $pidToWait -ErrorAction SilentlyContinue)) { break }\r\n\
    Start-Sleep -Milliseconds 250\r\n\
}\r\n\
Start-Sleep -Milliseconds 300\r\n\
$moved = $false\r\n\
for ($i = 0; $i -lt 25; $i++) {\r\n\
    try {\r\n\
        Move-Item -LiteralPath $src -Destination $dst -Force -ErrorAction Stop\r\n\
        $moved = $true\r\n\
        break\r\n\
    } catch {\r\n\
        Start-Sleep -Milliseconds 400\r\n\
    }\r\n\
}\r\n\
if ($moved -and (Test-Path -LiteralPath $dst)) {\r\n\
    Start-Process -FilePath $dst\r\n\
}\r\n\
Remove-Item -LiteralPath $self -Force -ErrorAction SilentlyContinue\r\n";
    fs::write(&script_path, script_body).map_err(|e| format!("写入更新脚本失败: {}", e))?;

    let mut cmd = run_hidden_command(
        "powershell.exe",
        &[
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-WindowStyle",
            "Hidden",
            "-File",
            &script_path.to_string_lossy(),
        ],
    );
    cmd.env("CG_PID", std::process::id().to_string())
        .env("CG_SRC", temp_exe.to_string_lossy().to_string())
        .env("CG_DST", current_exe.to_string_lossy().to_string())
        .env("CG_SCRIPT", script_path.to_string_lossy().to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    cmd.spawn()
        .map_err(|e| format!("启动更新替换脚本失败: {}", e))?;
    Ok(())
}

pub fn open_url_in_browser(url: &str) -> Result<(), String> {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return Err("无效的链接格式".to_string());
    }
    let parsed = reqwest::Url::parse(trimmed).map_err(|_| "无效的链接格式".to_string())?;
    if !matches!(parsed.scheme(), "https" | "http") {
        return Err("仅支持打开 http/https 链接".to_string());
    }
    Command::new("explorer.exe")
        .arg(parsed.as_str())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("打开链接失败: {}", e))?;
    Ok(())
}

pub fn open_directory_in_explorer(dir: &Path) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("创建数据目录失败: {}", e))?;
    Command::new("explorer.exe")
        .arg(dir)
        .spawn()
        .map_err(|e| format!("打开资源管理器失败: {}", e))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_semver_comparison() {
        assert_eq!(parse_semver("v0.2.0"), Some((0, 2, 0)));
        assert_eq!(parse_semver("V1.10.3-beta.1"), Some((1, 10, 3)));
        assert_eq!(parse_semver("2.4"), Some((2, 4, 0)));
        assert_eq!(parse_semver("invalid"), None);

        assert!(is_newer_version("0.2.0", "0.2.1"));
        assert!(is_newer_version("v0.2.0", "v0.10.0"));
        assert!(is_newer_version("0.9.9", "1.0.0"));
        assert!(!is_newer_version("0.2.0", "v0.2.0"));
        assert!(!is_newer_version("0.3.0", "0.2.9"));
        assert!(!is_newer_version("0.2.0", "not-a-version"));
    }

    #[test]
    fn test_parse_sha256sums() {
        let sample = "\u{feff}aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa  ClashGate-Windows-v0.3.0.exe\n\
                      BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB *dist/ClashGate-Windows-v0.3.0-setup.exe\n\
                      # comment line\n\
                      short_invalid  ClashGate-Windows-v0.3.0.exe\n";

        assert_eq!(
            parse_sha256sums(sample, "ClashGate-Windows-v0.3.0.exe"),
            Some("a".repeat(64))
        );
        assert_eq!(
            parse_sha256sums(sample, "clashgate-windows-v0.3.0-setup.exe"),
            Some("b".repeat(64))
        );
        assert_eq!(parse_sha256sums(sample, "missing.exe"), None);
    }

    #[test]
    fn test_self_hosted_url_guard() {
        assert!(checked_self_hosted_url("https://update.booeq.xyz/ClashGate/ClashGate-Windows-v0.3.3.exe").is_ok());
        assert!(checked_self_hosted_url("http://update.booeq.xyz/ClashGate/a.exe").is_err());
        assert!(checked_self_hosted_url("https://api.github.com/repos/booeq/ClashGate/releases/latest").is_err());
        assert!(checked_self_hosted_url("https://update.booeq.xyz.evil.test/a.exe").is_err());
    }

    #[test]
    fn test_self_hosted_manifest_without_checksum_uses_inline_sha256() {
        let win_hash = "1a4519c4b7fc7f72c8b4ba2853a26411ff81fe806d3463b30863b9fa67761ca4";
        let json = format!(
            r#"{{
                "project": "ClashGate",
                "version": "0.3.3",
                "tag": "v0.3.3",
                "publishedAt": "2026-12-28T07:55:00Z",
                "notes": "Self-hosted only",
                "assets": {{
                    "windows": {{
                        "filename": "ClashGate-Windows-v0.3.3.exe",
                        "url": "https://update.booeq.xyz/ClashGate/ClashGate-Windows-v0.3.3.exe",
                        "sha256": "{win_hash}",
                        "size": 3651072
                    }}
                }}
            }}"#
        );
        let parsed = parse_self_hosted_manifest(&json, "0.3.2").expect("should parse");
        assert!(parsed.has_update);
        assert_eq!(parsed.latest_version, "0.3.3");
        assert!(parsed.exe_asset_url.is_none());
        assert_eq!(
            parsed.exe_download_url.as_deref(),
            Some("https://update.booeq.xyz/ClashGate/ClashGate-Windows-v0.3.3.exe")
        );
        assert_eq!(parsed.exe_sha256.as_deref(), Some(win_hash));
        assert_eq!(parsed.release_url, CHANGELOG_URL);
        assert!(parsed.checksum_asset_url.is_none());
        assert!(parsed.checksum_download_url.is_none());
    }
}
