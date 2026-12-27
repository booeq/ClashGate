use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use reqwest::blocking::Client;
use reqwest::header::{ACCEPT, AUTHORIZATION, LOCATION, USER_AGENT};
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
pub const REPO_NAME: &str = "ClashGate";
pub const REPO_URL: &str = "https://github.com/booeq/ClashGate";
pub const RELEASES_URL: &str = "https://github.com/booeq/ClashGate/releases";
const LATEST_RELEASE_API: &str = "https://api.github.com/repos/booeq/ClashGate/releases/latest";
const UPDATE_PROGRESS_EVENT: &str = "update-progress";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppMeta {
    pub name: String,
    pub version: String,
    pub repo_url: String,
    pub releases_url: String,
    pub data_dir: String,
    pub has_saved_token: bool,
    pub token_source: String,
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
    pub exe_asset_url: Option<String>,
    pub exe_download_url: Option<String>,
    pub exe_size: Option<u64>,
    pub checksum_asset_url: Option<String>,
    pub checksum_download_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateProgressEvent {
    pub stage: String,
    pub downloaded: u64,
    pub total: u64,
    pub percent: f64,
    pub message: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct GitHubRelease {
    pub tag_name: String,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub html_url: Option<String>,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub assets: Vec<GitHubAsset>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct GitHubAsset {
    pub name: String,
    pub url: String,
    pub browser_download_url: String,
    #[serde(default)]
    pub size: u64,
}

fn user_agent() -> String {
    format!("{}/{}", APP_NAME, APP_VERSION)
}

pub fn token_override_path(data_dir: &Path) -> PathBuf {
    data_dir.join("updater_token.txt")
}

pub fn save_token_override(data_dir: &Path, raw_token: &str) -> Result<(), String> {
    let path = token_override_path(data_dir);
    let trimmed = raw_token.trim();
    if trimmed.is_empty() {
        if path.exists() {
            fs::remove_file(&path).map_err(|e| format!("清除本地凭据失败: {}", e))?;
        }
        return Ok(());
    }
    fs::create_dir_all(data_dir).map_err(|e| format!("创建数据目录失败: {}", e))?;
    fs::write(&path, trimmed).map_err(|e| format!("保存本地凭据失败: {}", e))
}

fn read_non_empty_file(path: &Path) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn read_non_empty_env(key: &str) -> Option<String> {
    let val = std::env::var(key).ok()?;
    let trimmed = val.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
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

fn read_gh_cli_token() -> Option<String> {
    let out = run_hidden_command("gh", &["auth", "token"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn read_git_credential_token() -> Option<String> {
    let mut child = run_hidden_command("git", &["credential", "fill"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;

    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(b"protocol=https\nhost=github.com\n\n");
    }

    let out = child.wait_with_output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        if let Some(pwd) = line.strip_prefix("password=") {
            let trimmed = pwd.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn read_workspace_secret_token() -> Option<String> {
    let rel = Path::new("_workspace")
        .join("secrets")
        .join("github-updater-pat.txt");
    let mut candidates: Vec<PathBuf> = vec![rel.clone()];

    if let Ok(cwd) = std::env::current_dir() {
        let mut cur = Some(cwd.as_path());
        for _ in 0..4 {
            if let Some(dir) = cur {
                candidates.push(dir.join(&rel));
                cur = dir.parent();
            }
        }
    }

    if let Ok(exe) = std::env::current_exe() {
        let mut cur = exe.parent();
        for _ in 0..6 {
            if let Some(dir) = cur {
                candidates.push(dir.join(&rel));
                cur = dir.parent();
            }
        }
    }

    for path in candidates {
        if let Some(tok) = read_non_empty_file(&path) {
            return Some(tok);
        }
    }
    None
}

/// Resolve GitHub token strictly following Strategy A order:
/// saved local override -> GH_TOKEN -> GITHUB_TOKEN -> gh auth token -> git credential fill
/// -> AI_TOOLS_UPDATER_PAT -> workspace secret file.
pub fn resolve_github_token(data_dir: &Path) -> (Option<String>, &'static str) {
    if let Some(tok) = read_non_empty_file(&token_override_path(data_dir)) {
        return (Some(tok), "local_override");
    }
    if let Some(tok) = read_non_empty_env("GH_TOKEN") {
        return (Some(tok), "env_gh_token");
    }
    if let Some(tok) = read_non_empty_env("GITHUB_TOKEN") {
        return (Some(tok), "env_github_token");
    }
    if let Some(tok) = read_gh_cli_token() {
        return (Some(tok), "gh_cli");
    }
    if let Some(tok) = read_git_credential_token() {
        return (Some(tok), "git_credential");
    }
    if let Some(tok) = read_non_empty_env("AI_TOOLS_UPDATER_PAT") {
        return (Some(tok), "env_ai_tools_pat");
    }
    if let Some(tok) = read_workspace_secret_token() {
        return (Some(tok), "workspace_secret");
    }
    (None, "none")
}

pub fn build_app_meta(data_dir: &Path) -> AppMeta {
    let has_saved_token = read_non_empty_file(&token_override_path(data_dir)).is_some();
    let (_, source) = resolve_github_token(data_dir);
    AppMeta {
        name: APP_NAME.to_string(),
        version: APP_VERSION.to_string(),
        repo_url: REPO_URL.to_string(),
        releases_url: RELEASES_URL.to_string(),
        data_dir: data_dir.to_string_lossy().to_string(),
        has_saved_token,
        token_source: source.to_string(),
    }
}

pub fn parse_semver(version: &str) -> Option<(u64, u64, u64)> {
    let cleaned = version.trim().trim_start_matches(['v', 'V']);
    if cleaned.is_empty() {
        return None;
    }
    let core = cleaned
        .split(['-', '+'])
        .next()
        .unwrap_or("")
        .trim();
    let parts: Vec<&str> = core.split('.').collect();
    if parts.is_empty() || parts.len() > 3 {
        return None;
    }
    let major = parts[0].parse::<u64>().ok()?;
    let minor = parts.get(1).map(|s| s.parse::<u64>()).transpose().ok()?.unwrap_or(0);
    let patch = parts.get(2).map(|s| s.parse::<u64>()).transpose().ok()?.unwrap_or(0);
    Some((major, minor, patch))
}

pub fn is_newer_version(current: &str, latest: &str) -> bool {
    match (parse_semver(current), parse_semver(latest)) {
        (Some(cur), Some(lat)) => lat > cur,
        _ => false,
    }
}

pub fn select_release_assets(assets: &[GitHubAsset]) -> (Option<&GitHubAsset>, Option<&GitHubAsset>) {
    let is_portable_exe = |a: &GitHubAsset| {
        let lower = a.name.to_ascii_lowercase();
        lower.ends_with(".exe") && !lower.contains("setup")
    };

    let preferred_prefix = format!("{}-windows-", REPO_NAME.to_ascii_lowercase());
    let exe = assets
        .iter()
        .find(|a| {
            let lower = a.name.to_ascii_lowercase();
            is_portable_exe(a) && lower.starts_with(&preferred_prefix)
        })
        .or_else(|| assets.iter().find(|a| is_portable_exe(a)));

    let checksum = assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case("SHA256SUMS.txt"));

    (exe, checksum)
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

fn build_http_client(follow_redirects: bool) -> Result<Client, String> {
    let policy = if follow_redirects {
        Policy::limited(5)
    } else {
        Policy::none()
    };
    Client::builder()
        .redirect(policy)
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(180))
        .build()
        .map_err(|e| format!("初始化 HTTP 客户端失败: {}", e))
}

pub fn check_latest_release(data_dir: &Path) -> Result<UpdateCheckResult, String> {
    let (token, _) = resolve_github_token(data_dir);
    let client = build_http_client(true)?;

    let mut req = client
        .get(LATEST_RELEASE_API)
        .header(ACCEPT, "application/vnd.github+json")
        .header(USER_AGENT, user_agent());

    if let Some(tok) = &token {
        req = req.header(AUTHORIZATION, format!("Bearer {}", tok));
    }

    let resp = req
        .send()
        .map_err(|e| format!("无法连接 GitHub 检查更新: {}", e))?;

    let status = resp.status();
    if status.as_u16() == 404 {
        return Err(if token.is_none() {
            "未找到可用 Release（若为私有仓库，请在下方配置更新凭据）".to_string()
        } else {
            "尚未发布任何 GitHub Release".to_string()
        });
    }
    if status.as_u16() == 401 || status.as_u16() == 403 {
        return Err(format!("GitHub 鉴权失败或触发限流（HTTP {}），请检查更新凭据", status.as_u16()));
    }
    if !status.is_success() {
        return Err(format!("检查更新失败（HTTP {}）", status.as_u16()));
    }

    let release: GitHubRelease = resp
        .json()
        .map_err(|e| format!("解析 Release 数据失败: {}", e))?;

    let latest_clean = release.tag_name.trim().trim_start_matches(['v', 'V']).to_string();
    let has_update = is_newer_version(APP_VERSION, &latest_clean);
    let (exe_asset, checksum_asset) = select_release_assets(&release.assets);

    Ok(UpdateCheckResult {
        current_version: APP_VERSION.to_string(),
        latest_version: latest_clean,
        has_update,
        release_notes: release.body.unwrap_or_default().trim().to_string(),
        release_url: release.html_url.unwrap_or_else(|| RELEASES_URL.to_string()),
        published_at: release.published_at,
        exe_asset_name: exe_asset.map(|a| a.name.clone()),
        exe_asset_url: exe_asset.map(|a| a.url.clone()),
        exe_download_url: exe_asset.map(|a| a.browser_download_url.clone()),
        exe_size: exe_asset.map(|a| a.size),
        checksum_asset_url: checksum_asset.map(|a| a.url.clone()),
        checksum_download_url: checksum_asset.map(|a| a.browser_download_url.clone()),
    })
}

fn fetch_asset_stream(
    api_url: Option<&str>,
    browser_url: Option<&str>,
    token: Option<&str>,
) -> Result<reqwest::blocking::Response, String> {
    let clean_client = build_http_client(true)?;

    if let (Some(tok), Some(url)) = (token, api_url) {
        // Explicit no-redirect request to GitHub API so Authorization is never leaked to S3.
        let no_redirect = build_http_client(false)?;
        let resp = no_redirect
            .get(url)
            .header(ACCEPT, "application/octet-stream")
            .header(USER_AGENT, user_agent())
            .header(AUTHORIZATION, format!("Bearer {}", tok))
            .send()
            .map_err(|e| format!("请求资产下载链接失败: {}", e))?;

        let status = resp.status();
        if status.is_redirection() {
            let loc = resp
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| "下载重定向缺少 Location 头".to_string())?;
            let final_resp = clean_client
                .get(loc)
                .header(USER_AGENT, user_agent())
                .send()
                .map_err(|e| format!("下载重定向资产失败: {}", e))?;
            if !final_resp.status().is_success() {
                return Err(format!("下载资产失败（HTTP {}）", final_resp.status().as_u16()));
            }
            return Ok(final_resp);
        }
        if status.is_success() {
            return Ok(resp);
        }
        return Err(format!("下载私有资产失败（HTTP {}）", status.as_u16()));
    }

    let url = browser_url
        .or(api_url)
        .ok_or_else(|| "Release 缺少可用的下载地址".to_string())?;
    let resp = clean_client
        .get(url)
        .header(USER_AGENT, user_agent())
        .send()
        .map_err(|e| format!("下载资产失败: {}", e))?;
    if !resp.status().is_success() {
        return Err(format!("下载资产失败（HTTP {}）", resp.status().as_u16()));
    }
    Ok(resp)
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
    data_dir: &Path,
    update: &UpdateCheckResult,
) -> Result<(), String> {
    let exe_name = update
        .exe_asset_name
        .as_deref()
        .ok_or_else(|| "该 Release 未包含 Windows 便携版 .exe 资产".to_string())?;
    if update.checksum_asset_url.is_none() && update.checksum_download_url.is_none() {
        return Err("该 Release 缺少 SHA256SUMS.txt 校验文件，已取消更新".to_string());
    }

    let (token, _) = resolve_github_token(data_dir);
    let temp_dir = std::env::temp_dir();
    let temp_exe = temp_dir.join("ClashGate-update.exe");

    emit_progress(app, "downloading", 0, update.exe_size.unwrap_or(0), "正在连接下载服务器...");

    let mut resp = fetch_asset_stream(
        update.exe_asset_url.as_deref(),
        update.exe_download_url.as_deref(),
        token.as_deref(),
    )?;

    let total = resp.content_length().or(update.exe_size).unwrap_or(0);
    let mut file = File::create(&temp_exe).map_err(|e| format!("创建临时更新文件失败: {}", e))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65536];
    let mut downloaded: u64 = 0;
    let mut last_emit = Instant::now();

    loop {
        let n = resp
            .read(&mut buf)
            .map_err(|e| {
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
    file.flush().map_err(|e| format!("刷新临时更新文件失败: {}", e))?;
    drop(file);

    let actual_sha = to_hex_lower(&hasher.finalize());
    emit_progress(app, "verifying", downloaded, total.max(downloaded), "正在校验 SHA-256...");

    let checksum_resp = fetch_asset_stream(
        update.checksum_asset_url.as_deref(),
        update.checksum_download_url.as_deref(),
        token.as_deref(),
    )?;
    let checksum_text = checksum_resp
        .text()
        .map_err(|e| {
            let _ = fs::remove_file(&temp_exe);
            format!("读取 SHA256SUMS.txt 失败: {}", e)
        })?;

    let expected_sha = parse_sha256sums(&checksum_text, exe_name).ok_or_else(|| {
        let _ = fs::remove_file(&temp_exe);
        format!("SHA256SUMS.txt 中未找到 {} 的校验记录", exe_name)
    })?;

    if actual_sha != expected_sha {
        let _ = fs::remove_file(&temp_exe);
        return Err(format!(
            "SHA-256 校验失败（期望 {}，实际 {}），已删除临时文件",
            &expected_sha[..12],
            &actual_sha[..12]
        ));
    }

    emit_progress(app, "installing", total.max(downloaded), total.max(downloaded), "校验通过，正在准备替换并重启...");

    let current_exe = std::env::current_exe().map_err(|e| format!("无法获取当前程序路径: {}", e))?;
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

    cmd.spawn().map_err(|e| format!("启动更新替换脚本失败: {}", e))?;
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
    fn test_select_release_assets() {
        let assets = vec![
            GitHubAsset {
                name: "ClashGate-Windows-v0.3.0-setup.exe".to_string(),
                url: "https://api.github.com/repos/booeq/ClashGate/releases/assets/1".to_string(),
                browser_download_url: "https://github.com/booeq/ClashGate/releases/download/v0.3.0/ClashGate-Windows-v0.3.0-setup.exe".to_string(),
                size: 5000,
            },
            GitHubAsset {
                name: "ClashGate-Windows-v0.3.0.exe".to_string(),
                url: "https://api.github.com/repos/booeq/ClashGate/releases/assets/2".to_string(),
                browser_download_url: "https://github.com/booeq/ClashGate/releases/download/v0.3.0/ClashGate-Windows-v0.3.0.exe".to_string(),
                size: 4000,
            },
            GitHubAsset {
                name: "SHA256SUMS.txt".to_string(),
                url: "https://api.github.com/repos/booeq/ClashGate/releases/assets/3".to_string(),
                browser_download_url: "https://github.com/booeq/ClashGate/releases/download/v0.3.0/SHA256SUMS.txt".to_string(),
                size: 200,
            },
        ];

        let (exe, sums) = select_release_assets(&assets);
        assert_eq!(exe.map(|a| a.name.as_str()), Some("ClashGate-Windows-v0.3.0.exe"));
        assert_eq!(sums.map(|a| a.name.as_str()), Some("SHA256SUMS.txt"));
    }

    #[test]
    fn test_select_release_assets_ignores_setup_only() {
        let assets = vec![GitHubAsset {
            name: "ClashGate-Windows-v0.3.0-setup.exe".to_string(),
            url: "https://api.github.com/assets/1".to_string(),
            browser_download_url: "https://example.com/setup.exe".to_string(),
            size: 5000,
        }];
        let (exe, sums) = select_release_assets(&assets);
        assert!(exe.is_none());
        assert!(sums.is_none());
    }
}
