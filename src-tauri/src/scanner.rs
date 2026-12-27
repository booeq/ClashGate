use std::collections::HashSet;
use std::env;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::models::{AppEntry, ExtraPattern, MatchType, ProxyMode, RunningProcess};

const CREATE_NO_WINDOW: u32 = 0x08000000;

fn first_existing_dir(candidates: &[PathBuf]) -> Option<String> {
    for p in candidates {
        if p.exists() && p.is_dir() {
            return Some(p.to_string_lossy().to_string());
        }
    }
    None
}

/// Build the initial preset app list, auto-detecting installed paths on this Windows machine.
pub fn build_default_apps() -> Vec<AppEntry> {
    let local_app = env::var("LOCALAPPDATA").unwrap_or_default();
    let program_files = env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".into());
    let program_files_x86 =
        env::var("ProgramFiles(x86)").unwrap_or_else(|_| r"C:\Program Files (x86)".into());
    let user_profile = env::var("USERPROFILE").unwrap_or_default();

    let mut apps = Vec::new();

    // 1. Antigravity (directory match so language_server & helper processes are included)
    let ag_dir = first_existing_dir(&[
        PathBuf::from(&local_app).join("Programs").join("antigravity"),
        PathBuf::from(&local_app).join("Programs").join("Antigravity"),
        PathBuf::from(&program_files).join("Antigravity"),
    ]);
    let ag_gemini_dir = PathBuf::from(&user_profile).join(".gemini").join("antigravity");
    let mut ag_extra = vec![ExtraPattern {
        match_type: MatchType::Name,
        pattern: "Antigravity.exe".to_string(),
    }];
    if ag_gemini_dir.exists() {
        ag_extra.push(ExtraPattern {
            match_type: MatchType::Dir,
            pattern: ag_gemini_dir.to_string_lossy().to_string(),
        });
    }
    apps.push(AppEntry {
        id: "antigravity".into(),
        name: "Antigravity（反重力）".into(),
        category: "AI 工具".into(),
        enabled: true,
        mode: ProxyMode::ForceProxy,
        match_type: if ag_dir.is_some() { MatchType::Dir } else { MatchType::Name },
        pattern: ag_dir.clone().unwrap_or_else(|| "Antigravity.exe".into()),
        extra_patterns: ag_extra,
        note: "包含主程序及后台语言服务进程".into(),
        detected: ag_dir.is_some(),
    });

    // 2. Codex CLI
    apps.push(AppEntry {
        id: "codex".into(),
        name: "Codex".into(),
        category: "AI 工具".into(),
        enabled: true,
        mode: ProxyMode::ForceProxy,
        match_type: MatchType::Name,
        pattern: "codex.exe".into(),
        extra_patterns: vec![ExtraPattern {
            match_type: MatchType::Name,
            pattern: "codex-windows-sandbox-service.exe".into(),
        }],
        note: "OpenAI Codex CLI 及沙箱服务".into(),
        detected: true,
    });

    // 3. Microsoft Edge (Smart Proxy: overseas via proxy, domestic direct!)
    let edge_dir = first_existing_dir(&[
        PathBuf::from(&program_files_x86)
            .join("Microsoft")
            .join("Edge")
            .join("Application"),
        PathBuf::from(&program_files)
            .join("Microsoft")
            .join("Edge")
            .join("Application"),
    ]);
    apps.push(AppEntry {
        id: "msedge".into(),
        name: "Microsoft Edge".into(),
        category: "浏览器".into(),
        enabled: true,
        mode: ProxyMode::SmartProxy,
        match_type: MatchType::Name,
        pattern: "msedge.exe".into(),
        extra_patterns: vec![],
        note: "推荐智能分流：国外走代理，国内网页和下载直连".into(),
        detected: edge_dir.is_some(),
    });

    // 4. Google Chrome (Smart Proxy)
    let chrome_dir = first_existing_dir(&[
        PathBuf::from(&program_files)
            .join("Google")
            .join("Chrome")
            .join("Application"),
        PathBuf::from(&local_app)
            .join("Google")
            .join("Chrome")
            .join("Application"),
    ]);
    apps.push(AppEntry {
        id: "chrome".into(),
        name: "Google Chrome".into(),
        category: "浏览器".into(),
        enabled: true,
        mode: ProxyMode::SmartProxy,
        match_type: MatchType::Name,
        pattern: "chrome.exe".into(),
        extra_patterns: vec![],
        note: "推荐智能分流：国外走代理，国内网页和下载直连".into(),
        detected: chrome_dir.is_some(),
    });

    // 5. Optional common dev / chat apps (unchecked by default)
    let vscode_dir = first_existing_dir(&[
        PathBuf::from(&local_app).join("Programs").join("Microsoft VS Code"),
        PathBuf::from(&program_files).join("Microsoft VS Code"),
    ]);
    apps.push(AppEntry {
        id: "vscode".into(),
        name: "VS Code".into(),
        category: "开发工具".into(),
        enabled: false,
        mode: ProxyMode::SmartProxy,
        match_type: if vscode_dir.is_some() { MatchType::Dir } else { MatchType::Name },
        pattern: vscode_dir.clone().unwrap_or_else(|| "Code.exe".into()),
        extra_patterns: vec![],
        note: "插件市场与 Copilot 联网".into(),
        detected: vscode_dir.is_some(),
    });

    let cursor_dir = first_existing_dir(&[
        PathBuf::from(&local_app).join("Programs").join("cursor"),
        PathBuf::from(&local_app).join("Programs").join("Cursor"),
    ]);
    if let Some(dir) = cursor_dir {
        apps.push(AppEntry {
            id: "cursor".into(),
            name: "Cursor".into(),
            category: "AI 工具".into(),
            enabled: false,
            mode: ProxyMode::ForceProxy,
            match_type: MatchType::Dir,
            pattern: dir,
            extra_patterns: vec![],
            note: "Cursor AI 编辑器".into(),
            detected: true,
        });
    }

    apps.push(AppEntry {
        id: "git".into(),
        name: "Git（命令行拉取/推送）".into(),
        category: "开发工具".into(),
        enabled: false,
        mode: ProxyMode::SmartProxy,
        match_type: MatchType::Name,
        pattern: "git.exe".into(),
        extra_patterns: vec![
            ExtraPattern {
                match_type: MatchType::Name,
                pattern: "git-remote-https.exe".into(),
            },
            ExtraPattern {
                match_type: MatchType::Name,
                pattern: "ssh.exe".into(),
            },
            ExtraPattern {
                match_type: MatchType::Name,
                pattern: "gh.exe".into(),
            },
        ],
        note: "GitHub 仓库 clone / push".into(),
        detected: true,
    });

    apps.push(AppEntry {
        id: "telegram".into(),
        name: "Telegram".into(),
        category: "社交通讯".into(),
        enabled: false,
        mode: ProxyMode::ForceProxy,
        match_type: MatchType::Name,
        pattern: "Telegram.exe".into(),
        extra_patterns: vec![],
        note: "Telegram 桌面客户端".into(),
        detected: false,
    });

    apps
}

/// List unique running user processes with executable paths (no console window flash).
pub fn list_running_processes() -> Vec<RunningProcess> {
    let script = r#"Get-Process | Where-Object { $_.Path -and $_.Path -notmatch '^C:\\Windows\\' } | Select-Object -Unique Path | ForEach-Object { $_.Path }"#;
    let output = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .creation_flags(CREATE_NO_WINDOW)
        .output();

    let Ok(out) = output else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let mut seen = HashSet::new();
    let mut procs = Vec::new();

    for line in text.lines() {
        let p = line.trim();
        if p.is_empty() {
            continue;
        }
        let lower = p.to_ascii_lowercase();
        if lower.contains("clash-verge") || lower.contains("verge-mihomo") || lower.contains("clash-gate") {
            continue;
        }
        if !seen.insert(lower) {
            continue;
        }
        let path = Path::new(p);
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(p)
            .to_string();
        let dir = path
            .parent()
            .map(|d| d.to_string_lossy().to_string())
            .unwrap_or_default();

        procs.push(RunningProcess {
            name,
            path: p.to_string(),
            dir,
        });
    }

    procs.sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()));
    procs
}
