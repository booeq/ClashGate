use std::fs;
use std::path::Path;

use crate::clash_ipc::{
    detect_clash_dir, find_mihomo_pipe, parse_proxy_groups_from_yaml, reload_mihomo_config,
    SCRIPT_MARKER,
};
use crate::models::{AppEntry, ApplyResult, GateConfig, MatchType, ProxyMode};

const YAML_APPLIED_MARKER: &str = "# ClashGate-Applied";
const DEFAULT_SCRIPT_JS: &str = "// Define main function (script entry)\n\nfunction main(config, profileName) {\n  return config;\n}\n";

const LAN_DIRECT_RULES: &[&str] = &[
    "IP-CIDR,127.0.0.0/8,DIRECT,no-resolve",
    "IP-CIDR,192.168.0.0/16,DIRECT,no-resolve",
    "IP-CIDR,10.0.0.0/8,DIRECT,no-resolve",
    "IP-CIDR,172.16.0.0/12,DIRECT,no-resolve",
    "IP-CIDR,100.64.0.0/10,DIRECT,no-resolve",
    "IP-CIDR6,::1/128,DIRECT,no-resolve",
    "IP-CIDR6,fe80::/10,DIRECT,no-resolve",
    "DOMAIN-SUFFIX,local,DIRECT",
    "DOMAIN-SUFFIX,localhost,DIRECT",
];

/// Escape a Windows directory path into a case-insensitive regex matching any executable inside it.
pub fn dir_to_path_regex(dir_path: &str) -> String {
    let trimmed = dir_path.trim().trim_end_matches(['\\', '/']);
    let mut escaped = String::with_capacity(trimmed.len() * 2 + 12);
    escaped.push_str("(?i)^");
    for ch in trimmed.chars() {
        match ch {
            '\\' => escaped.push_str(r"\\"),
            '/' => escaped.push_str(r"\\"),
            '.' | '+' | '*' | '?' | '^' | '$' | '(' | ')' | '[' | ']' | '{' | '}' | '|' => {
                escaped.push('\\');
                escaped.push(ch);
            }
            _ => escaped.push(ch),
        }
    }
    escaped.push_str(r"\\.*");
    escaped
}

/// Convert a single (MatchType, pattern) into a Mihomo rule matcher fragment (without target action).
pub fn build_matcher(match_type: &MatchType, pattern: &str) -> Option<String> {
    let p = pattern.trim();
    if p.is_empty() {
        return None;
    }
    match match_type {
        MatchType::Dir => Some(format!("PROCESS-PATH-REGEX,{}", dir_to_path_regex(p))),
        MatchType::Exe => Some(format!("PROCESS-PATH,{}", p)),
        MatchType::Name => Some(format!("PROCESS-NAME,{}", p)),
    }
}

fn collect_app_matchers(app: &AppEntry) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(m) = build_matcher(&app.match_type, &app.pattern) {
        out.push(m);
    }
    for extra in &app.extra_patterns {
        if let Some(m) = build_matcher(&extra.match_type, &extra.pattern) {
            if !out.contains(&m) {
                out.push(m);
            }
        }
    }
    out
}

/// Resolve the concrete proxy group name to use for `force_proxy` apps.
pub fn resolve_proxy_group(configured: &str, available_groups: &[String]) -> String {
    let trimmed = configured.trim();
    if !trimmed.is_empty() && trimmed != "auto" {
        if available_groups.is_empty() || available_groups.iter().any(|g| g == trimmed) {
            return trimmed.to_string();
        }
    }
    if let Some(first) = available_groups.first() {
        return first.clone();
    }
    "PROXY".to_string()
}

/// Build the ClashGate prefix rules and indicate whether original subscription rules should be kept after them.
/// Returns `(prefix_rules, keep_original_rules)`.
pub fn build_whitelist_rules(config: &GateConfig, proxy_group: &str) -> (Vec<String>, bool) {
    let mut rules: Vec<String> = LAN_DIRECT_RULES.iter().map(|s| (*s).to_string()).collect();

    let mut force_matchers: Vec<String> = Vec::new();
    let mut smart_matchers: Vec<String> = Vec::new();

    for app in &config.apps {
        if !app.enabled {
            continue;
        }
        let matchers = collect_app_matchers(app);
        match app.mode {
            ProxyMode::ForceProxy => {
                for m in matchers {
                    if !force_matchers.contains(&m) {
                        force_matchers.push(m);
                    }
                }
            }
            ProxyMode::SmartProxy => {
                for m in matchers {
                    if !smart_matchers.contains(&m) {
                        smart_matchers.push(m);
                    }
                }
            }
        }
    }

    // 1. Force-proxy apps go straight to target proxy group
    for m in force_matchers {
        rules.push(format!("{},{}", m, proxy_group));
    }

    // 2. Smart-proxy apps pass through gatekeeper into original subscription rules;
    //    every other app is immediately routed DIRECT!
    if smart_matchers.is_empty() {
        rules.push("MATCH,DIRECT".to_string());
        (rules, false)
    } else {
        let gatekeeper = if smart_matchers.len() == 1 {
            format!("NOT,(({})),DIRECT", smart_matchers[0])
        } else {
            let inner = smart_matchers
                .iter()
                .map(|m| format!("({})", m))
                .collect::<Vec<_>>()
                .join(",");
            format!("NOT,((OR,({}))),DIRECT", inner)
        };
        rules.push(gatekeeper);
        (rules, true)
    }
}

/// Generate Clash Verge Global Extend Script (`profiles/Script.js`).
pub fn generate_script_js(config: &GateConfig) -> String {
    if !config.whitelist_enabled {
        return DEFAULT_SCRIPT_JS.to_string();
    }

    let mut force_matchers: Vec<String> = Vec::new();
    let mut smart_matchers: Vec<String> = Vec::new();

    for app in &config.apps {
        if !app.enabled {
            continue;
        }
        let matchers = collect_app_matchers(app);
        match app.mode {
            ProxyMode::ForceProxy => {
                for m in matchers {
                    if !force_matchers.contains(&m) {
                        force_matchers.push(m);
                    }
                }
            }
            ProxyMode::SmartProxy => {
                for m in matchers {
                    if !smart_matchers.contains(&m) {
                        smart_matchers.push(m);
                    }
                }
            }
        }
    }

    let preferred_group_json = serde_json::to_string(&config.proxy_group).unwrap_or_else(|_| "\"auto\"".to_string());
    let force_json = serde_json::to_string_pretty(&force_matchers).unwrap_or_else(|_| "[]".to_string());
    let smart_json = serde_json::to_string_pretty(&smart_matchers).unwrap_or_else(|_| "[]".to_string());
    let lan_json = serde_json::to_string_pretty(&LAN_DIRECT_RULES).unwrap_or_else(|_| "[]".to_string());

    format!(
        r#"{marker}
// Auto-generated by ClashGate. Do not edit manually; manage rules in ClashGate.

function main(config, profileName) {{
  if (!config || typeof config !== "object") {{
    return config;
  }}

  // Ensure Mihomo resolves process names and paths
  config["find-process-mode"] = "strict";

  const preferredGroup = {preferred_group};
  const groups = Array.isArray(config["proxy-groups"]) ? config["proxy-groups"] : [];
  let targetGroup = preferredGroup;
  const hasPreferred = groups.some((g) => g && g.name === preferredGroup);
  if (!preferredGroup || preferredGroup === "auto" || !hasPreferred) {{
    const firstSelect = groups.find(
      (g) => g && g.type === "select" && !["GLOBAL", "DIRECT", "REJECT"].includes(g.name)
    );
    const firstAny = groups.find(
      (g) => g && !["GLOBAL", "DIRECT", "REJECT"].includes(g.name)
    );
    targetGroup = (firstSelect && firstSelect.name) || (firstAny && firstAny.name) || "PROXY";
  }}

  const lanDirectRules = {lan_rules};
  const forceMatchers = {force_matchers};
  const smartMatchers = {smart_matchers};

  const prefixRules = [...lanDirectRules];
  for (const m of forceMatchers) {{
    prefixRules.push(`${{m}},${{targetGroup}}`);
  }}

  if (smartMatchers.length === 0) {{
    prefixRules.push("MATCH,DIRECT");
    config.rules = prefixRules;
    return config;
  }}

  const gatekeeper =
    smartMatchers.length === 1
      ? `NOT,((${{smartMatchers[0]}})),DIRECT`
      : `NOT,((OR,(${{smartMatchers.map((m) => `(${{m}})`).join(",")}}))),DIRECT`;

  prefixRules.push(gatekeeper);
  const originalRules = Array.isArray(config.rules) ? config.rules : [];
  config.rules = [...prefixRules, ...originalRules];
  return config;
}}
"#,
        marker = SCRIPT_MARKER,
        preferred_group = preferred_group_json,
        lan_rules = lan_json,
        force_matchers = force_json,
        smart_matchers = smart_json,
    )
}

/// Format a Mihomo rule line for YAML list item (single-quoted safely if it contains special chars).
fn yaml_rule_item(rule: &str) -> String {
    let needs_quote = rule.contains('\\')
        || rule.contains('(')
        || rule.contains(')')
        || rule.contains(':')
        || rule.contains('*')
        || rule.contains('?')
        || rule.contains('#')
        || rule.contains('[')
        || rule.contains(']');
    if needs_quote {
        let escaped = rule.replace('\'', "''");
        format!("- '{}'", escaped)
    } else {
        format!("- {}", rule)
    }
}

/// Transform a clean (non-ClashGate-modified) clash-verge.yaml content by injecting whitelist rules.
pub fn patch_clash_yaml_content(
    base_yaml: &str,
    prefix_rules: &[String],
    keep_original_rules: bool,
) -> String {
    let mut out_lines: Vec<String> = Vec::new();
    let lines: Vec<&str> = base_yaml.lines().collect();

    out_lines.push(YAML_APPLIED_MARKER.to_string());

    let mut has_find_process = false;
    let mut i = 0;
    let mut patched_rules = false;

    while i < lines.len() {
        let line = lines[i];
        if line.trim() == YAML_APPLIED_MARKER {
            i += 1;
            continue;
        }
        if line.starts_with("find-process-mode:") {
            out_lines.push("find-process-mode: strict".to_string());
            has_find_process = true;
            i += 1;
            continue;
        }
        if line.starts_with("rules:") {
            if !has_find_process {
                out_lines.push("find-process-mode: strict".to_string());
                has_find_process = true;
            }
            out_lines.push("rules:".to_string());
            for r in prefix_rules {
                out_lines.push(yaml_rule_item(r));
            }
            patched_rules = true;
            i += 1;
            // Consume original rule list items
            while i < lines.len() {
                let rline = lines[i];
                let trimmed = rline.trim();
                let is_list_item = rline.starts_with('-')
                    || rline.starts_with("  -")
                    || rline.starts_with('\t')
                    || trimmed.is_empty()
                    || trimmed.starts_with('#');
                if !is_list_item {
                    break;
                }
                if keep_original_rules && !trimmed.is_empty() {
                    out_lines.push(rline.to_string());
                }
                i += 1;
            }
            continue;
        }
        out_lines.push(line.to_string());
        i += 1;
    }

    if !patched_rules {
        if !has_find_process {
            out_lines.push("find-process-mode: strict".to_string());
        }
        out_lines.push("rules:".to_string());
        for r in prefix_rules {
            out_lines.push(yaml_rule_item(r));
        }
    }

    let mut result = out_lines.join("\n");
    result.push('\n');
    result
}

/// Apply GateConfig to Clash Verge (writes profiles/Script.js + patches clash-verge.yaml + hot-reloads Mihomo).
pub fn apply_to_clash(config: &GateConfig) -> ApplyResult {
    let Some(clash_dir) = detect_clash_dir(config.clash_dir_override.as_deref()) else {
        return ApplyResult {
            success: false,
            script_written: false,
            hot_reloaded: false,
            message: "未找到 Clash Verge 配置目录，请在设置中手动指定。".to_string(),
            preview_rules: Vec::new(),
        };
    };

    let profiles_dir = clash_dir.join("profiles");
    let script_path = profiles_dir.join("Script.js");
    let script_backup_path = profiles_dir.join("Script.js.clashgate.bak");
    let yaml_path = clash_dir.join("clash-verge.yaml");
    let yaml_orig_path = clash_dir.join("clash-verge.yaml.clashgate.orig");

    // 1. Backup original Script.js once if it's not already managed by ClashGate
    if script_path.exists() && !script_backup_path.exists() {
        if let Ok(existing) = fs::read_to_string(&script_path) {
            if !existing.contains(SCRIPT_MARKER) {
                let _ = fs::write(&script_backup_path, existing);
            }
        }
    }

    let pipe_name = find_mihomo_pipe(Some(&clash_dir));

    // Handle Disable / Restore original mode
    if !config.whitelist_enabled {
        let restore_script = if script_backup_path.exists() {
            fs::read_to_string(&script_backup_path).unwrap_or_else(|_| DEFAULT_SCRIPT_JS.to_string())
        } else {
            DEFAULT_SCRIPT_JS.to_string()
        };

        if let Err(e) = fs::write(&script_path, restore_script) {
            return ApplyResult {
                success: false,
                script_written: false,
                hot_reloaded: false,
                message: format!("恢复 Script.js 失败: {}", e),
                preview_rules: Vec::new(),
            };
        }

        // Restore clash-verge.yaml if we have a clean backup
        let restored_yaml = if yaml_orig_path.exists() {
            fs::read_to_string(&yaml_orig_path).ok()
        } else {
            fs::read_to_string(&yaml_path).ok()
        };
        if let Some(ref orig_yaml) = restored_yaml {
            let _ = fs::write(&yaml_path, orig_yaml);
        }

        let mut hot_reloaded = false;
        let mut msg = "已恢复原版规则".to_string();
        if let (Some(ref pipe), Some(ref orig_yaml)) = (&pipe_name, &restored_yaml) {
            match reload_mihomo_config(pipe, orig_yaml) {
                Ok(()) => {
                    hot_reloaded = true;
                    msg = "已关闭白名单并热重载生效".to_string();
                }
                Err(e) => {
                    msg = format!("已恢复脚本，请到 Clash Verge 手动刷新 ({})", e);
                }
            }
        }

        return ApplyResult {
            success: true,
            script_written: true,
            hot_reloaded,
            message: msg,
            preview_rules: Vec::new(),
        };
    }

    // 2. Write Script.js for permanent persistence across Clash Verge restarts & subscription updates
    let script_content = generate_script_js(config);
    if let Err(e) = fs::create_dir_all(&profiles_dir).and_then(|_| fs::write(&script_path, &script_content)) {
        return ApplyResult {
            success: false,
            script_written: false,
            hot_reloaded: false,
            message: format!("写入 Script.js 失败: {}", e),
            preview_rules: Vec::new(),
        };
    }

    // 3. Determine available proxy groups & build preview rules
    let available_groups = parse_proxy_groups_from_yaml(&clash_dir);
    let target_group = resolve_proxy_group(&config.proxy_group, &available_groups);
    let (prefix_rules, keep_original) = build_whitelist_rules(config, &target_group);

    // 4. Patch clash-verge.yaml from clean base & hot-reload Mihomo immediately
    let mut hot_reloaded = false;
    let mut msg = "已写入 Clash Verge 全局扩展脚本（重启或刷新订阅后自动生效）。".to_string();

    if yaml_path.exists() {
        if let Ok(current_yaml) = fs::read_to_string(&yaml_path) {
            // If current clash-verge.yaml is freshly generated by Clash Verge (no marker), refresh our clean base!
            if !current_yaml.contains(YAML_APPLIED_MARKER) {
                let _ = fs::write(&yaml_orig_path, &current_yaml);
            }

            let base_yaml = fs::read_to_string(&yaml_orig_path).unwrap_or(current_yaml);
            let patched = patch_clash_yaml_content(&base_yaml, &prefix_rules, keep_original);

            if let Err(e) = fs::write(&yaml_path, &patched) {
                msg = format!("脚本已写入，更新配置失败: {}", e);
            } else if let Some(ref pipe) = pipe_name {
                match reload_mihomo_config(pipe, &patched) {
                    Ok(()) => {
                        hot_reloaded = true;
                        msg = format!("已生效并热重载（出口：{}）", target_group);
                    }
                    Err(e) => {
                        msg = format!("脚本已写入，自动重载失败，请在 Clash Verge 点刷新 ({})", e);
                    }
                }
            } else {
                msg = "已写入脚本（启动 Clash Verge 后自动生效）".to_string();
            }
        }
    }

    ApplyResult {
        success: true,
        script_written: true,
        hot_reloaded,
        message: msg,
        preview_rules: prefix_rules,
    }
}

/// Helper to read preview rules without touching disk.
pub fn preview_rules(config: &GateConfig, clash_dir: Option<&Path>) -> Vec<String> {
    if !config.whitelist_enabled {
        return vec!["# 白名单已暂停：使用 Clash Verge 原有规则".to_string()];
    }
    let groups = clash_dir
        .map(parse_proxy_groups_from_yaml)
        .unwrap_or_default();
    let target = resolve_proxy_group(&config.proxy_group, &groups);
    let (mut rules, keep_original) = build_whitelist_rules(config, &target);
    if keep_original {
        rules.push("# ...（仅「智能分流」应用会继续匹配订阅原有国内外规则）".to_string());
    }
    rules
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::ExtraPattern;

    fn sample_config(force: bool, smart_count: usize) -> GateConfig {
        let mut apps = Vec::new();
        if force {
            apps.push(AppEntry {
                id: "antigravity".into(),
                name: "Antigravity".into(),
                category: "AI 开发".into(),
                enabled: true,
                mode: ProxyMode::ForceProxy,
                match_type: MatchType::Dir,
                pattern: r"C:\Users\booeq\AppData\Local\Programs\antigravity".into(),
                extra_patterns: vec![],
                note: String::new(),
                detected: true,
            });
            apps.push(AppEntry {
                id: "codex".into(),
                name: "Codex".into(),
                category: "AI 开发".into(),
                enabled: true,
                mode: ProxyMode::ForceProxy,
                match_type: MatchType::Name,
                pattern: "codex.exe".into(),
                extra_patterns: vec![ExtraPattern {
                    match_type: MatchType::Name,
                    pattern: "codex-windows-sandbox-service.exe".into(),
                }],
                note: String::new(),
                detected: true,
            });
        }
        if smart_count >= 1 {
            apps.push(AppEntry {
                id: "edge".into(),
                name: "Edge".into(),
                category: "浏览器".into(),
                enabled: true,
                mode: ProxyMode::SmartProxy,
                match_type: MatchType::Name,
                pattern: "msedge.exe".into(),
                extra_patterns: vec![],
                note: String::new(),
                detected: true,
            });
        }
        if smart_count >= 2 {
            apps.push(AppEntry {
                id: "chrome".into(),
                name: "Chrome".into(),
                category: "浏览器".into(),
                enabled: true,
                mode: ProxyMode::SmartProxy,
                match_type: MatchType::Name,
                pattern: "chrome.exe".into(),
                extra_patterns: vec![],
                note: String::new(),
                detected: true,
            });
        }
        GateConfig {
            whitelist_enabled: true,
            proxy_group: "auto".into(),
            clash_dir_override: None,
            theme: "system".into(),
            minimize_to_tray: true,
            auto_start: false,
            silent_update_check: true,
            apps,
            last_applied: None,
        }
    }

    #[test]
    fn test_dir_to_path_regex_escapes_parens_and_backslashes() {
        let r = dir_to_path_regex(r"C:\Program Files (x86)\Microsoft\Edge\Application\");
        assert_eq!(
            r,
            r"(?i)^C:\\Program Files \(x86\)\\Microsoft\\Edge\\Application\\.*"
        );
    }

    #[test]
    fn test_force_only_ends_with_match_direct() {
        let cfg = sample_config(true, 0);
        let (rules, keep) = build_whitelist_rules(&cfg, "MESL");
        assert!(!keep);
        assert_eq!(rules.last().unwrap(), "MATCH,DIRECT");
        assert!(rules.iter().any(|r| r == "PROCESS-NAME,codex.exe,MESL"));
        assert!(rules.iter().any(|r| r.starts_with("PROCESS-PATH-REGEX,(?i)^C:\\\\Users")));
    }

    #[test]
    fn test_single_smart_uses_not_rule() {
        let cfg = sample_config(true, 1);
        let (rules, keep) = build_whitelist_rules(&cfg, "MESL");
        assert!(keep);
        assert_eq!(
            rules.last().unwrap(),
            "NOT,((PROCESS-NAME,msedge.exe)),DIRECT"
        );
    }

    #[test]
    fn test_multi_smart_uses_not_or_rule() {
        let cfg = sample_config(true, 2);
        let (rules, keep) = build_whitelist_rules(&cfg, "MESL");
        assert!(keep);
        assert_eq!(
            rules.last().unwrap(),
            "NOT,((OR,((PROCESS-NAME,msedge.exe),(PROCESS-NAME,chrome.exe)))),DIRECT"
        );
    }

    #[test]
    fn test_patch_clash_yaml_is_clean_and_preserves_original_rules() {
        let base = "mode: rule\nmixed-port: 7890\nrules:\n- GEOIP,CN,DIRECT\n- MATCH,Final\n";
        let cfg = sample_config(true, 2);
        let (prefix, keep) = build_whitelist_rules(&cfg, "MESL");
        let patched = patch_clash_yaml_content(base, &prefix, keep);
        assert!(patched.starts_with(YAML_APPLIED_MARKER));
        assert!(patched.contains("find-process-mode: strict"));
        assert!(patched.contains("PROCESS-NAME,codex.exe,MESL"));
        assert!(patched.contains("- 'NOT,((OR,((PROCESS-NAME,msedge.exe),(PROCESS-NAME,chrome.exe)))),DIRECT'"));
        assert!(patched.contains("- GEOIP,CN,DIRECT"));
        assert!(patched.contains("- MATCH,Final"));
    }

    #[test]
    fn test_generate_script_js_contains_marker_and_gatekeeper() {
        let cfg = sample_config(true, 2);
        let js = generate_script_js(&cfg);
        assert!(js.contains(SCRIPT_MARKER));
        assert!(js.contains("find-process-mode"));
        assert!(js.contains("msedge.exe"));
        assert!(js.contains("chrome.exe"));
    }
}
