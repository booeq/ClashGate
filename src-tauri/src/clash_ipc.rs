use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::models::ClashStatus;

pub const SCRIPT_MARKER: &str = "// === ClashGate Managed Script ===";

/// Auto-detect the Clash Verge Rev data directory.
pub fn detect_clash_dir(override_dir: Option<&str>) -> Option<PathBuf> {
    if let Some(custom) = override_dir {
        let p = PathBuf::from(custom);
        if !custom.trim().is_empty() && p.exists() {
            return Some(p);
        }
    }

    if let Some(roaming) = dirs::config_dir() {
        let candidates = [
            roaming.join("io.github.clash-verge-rev.clash-verge-rev"),
            roaming.join("clash-verge"),
        ];
        for c in candidates {
            if c.exists() {
                return Some(c);
            }
        }
    }
    None
}

/// Find the active `verge-mihomo-*` Windows named pipe.
pub fn find_mihomo_pipe(clash_dir: Option<&Path>) -> Option<String> {
    // 1. Scan \\.\pipe\ directly on Windows
    if let Ok(entries) = fs::read_dir(r"\\.\pipe\") {
        let mut candidates: Vec<String> = entries
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|name| {
                let lower = name.to_ascii_lowercase();
                lower.contains("verge-mihomo")
            })
            .collect();

        // Prefer production pipe over sidecar if both exist
        candidates.sort_by_key(|n| if n.contains("production") { 0 } else { 1 });
        if let Some(first) = candidates.into_iter().next() {
            return Some(first);
        }
    }

    // 2. Fallback: read external-controller-pipe from config.yaml
    if let Some(dir) = clash_dir {
        if let Ok(content) = fs::read_to_string(dir.join("config.yaml")) {
            for line in content.lines() {
                if let Some(rest) = line.trim().strip_prefix("external-controller-pipe:") {
                    let raw = rest.trim().trim_matches('"').trim_matches('\'');
                    let name = raw.trim_start_matches(r"\\.\pipe\");
                    if !name.is_empty() {
                        // Try production variant first if sidecar
                        let prod = name.replace("-sidecar-release-", "-production-");
                        if OpenOptions::new()
                            .read(true)
                            .write(true)
                            .open(format!(r"\\.\pipe\{}", prod))
                            .is_ok()
                        {
                            return Some(prod);
                        }
                        return Some(name.to_string());
                    }
                }
            }
        }
    }

    None
}

/// Perform an HTTP/1.1 request over a Windows Named Pipe.
pub fn pipe_http_request(
    pipe_name: &str,
    method: &str,
    path: &str,
    body: Option<&str>,
) -> Result<(u16, String), String> {
    let full_pipe = format!(r"\\.\pipe\{}", pipe_name);
    let mut pipe = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&full_pipe)
        .map_err(|e| format!("无法连接 Mihomo 管道 ({}): {}", pipe_name, e))?;

    let req = if let Some(b) = body {
        format!(
            "{} {} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            method,
            path,
            b.len(),
            b
        )
    } else {
        // Use HTTP/1.0 for GET so Mihomo returns raw JSON without chunked transfer framing
        format!(
            "{} {} HTTP/1.0\r\nHost: localhost\r\n\r\n",
            method, path
        )
    };

    pipe.write_all(req.as_bytes())
        .map_err(|e| format!("管道写入失败: {}", e))?;
    pipe.flush().map_err(|e| format!("管道刷新失败: {}", e))?;

    let mut raw = Vec::new();
    pipe.read_to_end(&mut raw)
        .map_err(|e| format!("管道读取失败: {}", e))?;

    let text = String::from_utf8_lossy(&raw).to_string();
    let (header_part, body_part) = text
        .split_once("\r\n\r\n")
        .unwrap_or((text.as_str(), ""));

    let status_code = header_part
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or(0);

    Ok((status_code, body_part.to_string()))
}

pub fn get_mihomo_version(pipe_name: &str) -> Option<String> {
    let (status, body) = pipe_http_request(pipe_name, "GET", "/version", None).ok()?;
    if status != 200 {
        return None;
    }
    let val: Value = serde_json::from_str(&body).ok()?;
    val.get("version")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
}

pub fn get_mihomo_proxy_groups(pipe_name: &str) -> Vec<String> {
    let Ok((status, body)) = pipe_http_request(pipe_name, "GET", "/proxies", None) else {
        return Vec::new();
    };
    if status != 200 {
        return Vec::new();
    }
    let Ok(val) = serde_json::from_str::<Value>(&body) else {
        return Vec::new();
    };
    let Some(proxies) = val.get("proxies").and_then(|p| p.as_object()) else {
        return Vec::new();
    };

    let mut selectors = Vec::new();
    for (name, obj) in proxies {
        if matches!(name.as_str(), "GLOBAL" | "DIRECT" | "REJECT" | "REJECT-DROP" | "PASS" | "COMPATIBLE") {
            continue;
        }
        let ptype = obj.get("type").and_then(|t| t.as_str()).unwrap_or("");
        if matches!(ptype, "Selector" | "URLTest" | "Fallback" | "LoadBalance") {
            selectors.push((ptype == "Selector", name.clone()));
        }
    }
    // Put Selector groups first, then alphabetical
    selectors.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    selectors.into_iter().map(|(_, n)| n).collect()
}

pub fn reload_mihomo_config(pipe_name: &str, yaml_content: &str) -> Result<(), String> {
    let payload = serde_json::json!({
        "payload": yaml_content
    })
    .to_string();

    let (status, body) = pipe_http_request(pipe_name, "PUT", "/configs?force=true", Some(&payload))?;
    if status == 204 || status == 200 {
        Ok(())
    } else {
        Err(format!("Mihomo 重载返回 {}: {}", status, body.trim()))
    }
}

/// Parse proxy group names directly from clash-verge.yaml as fallback when Mihomo isn't running.
pub fn parse_proxy_groups_from_yaml(clash_dir: &Path) -> Vec<String> {
    let Ok(content) = fs::read_to_string(clash_dir.join("clash-verge.yaml")) else {
        return Vec::new();
    };
    let mut in_groups = false;
    let mut groups = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if line.starts_with("proxy-groups:") {
            in_groups = true;
            continue;
        }
        if in_groups && !line.starts_with(' ') && !line.starts_with('\t') && !line.starts_with('-') && !trimmed.is_empty() {
            break;
        }
        if in_groups {
            if let Some(rest) = trimmed.strip_prefix("- name:") {
                let name = rest.trim().trim_matches('"').trim_matches('\'');
                if !name.is_empty() && name != "GLOBAL" && !groups.contains(&name.to_string()) {
                    groups.push(name.to_string());
                }
            }
        }
    }
    groups
}

/// Inspect full status of Clash Verge + Mihomo on this machine.
pub fn inspect_clash_status(override_dir: Option<&str>) -> ClashStatus {
    let dir = detect_clash_dir(override_dir);
    let mut tun_enabled = false;
    let mut system_proxy_enabled = false;
    let mut proxy_mode = None;
    let mut whitelist_active_in_script = false;
    let mut has_backup = false;

    if let Some(ref d) = dir {
        if let Ok(verge) = fs::read_to_string(d.join("verge.yaml")) {
            for line in verge.lines() {
                let t = line.trim();
                if let Some(v) = t.strip_prefix("enable_tun_mode:") {
                    tun_enabled = v.trim() == "true";
                } else if let Some(v) = t.strip_prefix("enable_system_proxy:") {
                    system_proxy_enabled = v.trim() == "true";
                }
            }
        }
        if let Ok(cfg) = fs::read_to_string(d.join("config.yaml")) {
            for line in cfg.lines() {
                let t = line.trim();
                if let Some(v) = t.strip_prefix("mode:") {
                    proxy_mode = Some(v.trim().to_string());
                    break;
                }
            }
        }
        if let Ok(script) = fs::read_to_string(d.join("profiles").join("Script.js")) {
            whitelist_active_in_script = script.contains(SCRIPT_MARKER);
        }
        has_backup = d.join("profiles").join("Script.js.clashgate.bak").exists();
    }

    let pipe_name = find_mihomo_pipe(dir.as_deref());
    let mihomo_version = pipe_name.as_deref().and_then(get_mihomo_version);
    let mihomo_running = mihomo_version.is_some();

    let mut proxy_groups = if let Some(ref pipe) = pipe_name {
        get_mihomo_proxy_groups(pipe)
    } else {
        Vec::new()
    };
    if proxy_groups.is_empty() {
        if let Some(ref d) = dir {
            proxy_groups = parse_proxy_groups_from_yaml(d);
        }
    }

    // Check if clash-verge.exe is running by checking singleton lock or mihomo
    let clash_running = mihomo_running
        || dir
            .as_ref()
            .map(|d| d.join("singleton-instance.lock").exists())
            .unwrap_or(false);

    ClashStatus {
        detected_dir: dir.map(|d| d.to_string_lossy().to_string()),
        clash_running,
        mihomo_running,
        mihomo_version,
        tun_enabled,
        system_proxy_enabled,
        proxy_mode,
        pipe_name,
        proxy_groups,
        whitelist_active_in_script,
        has_backup,
    }
}
