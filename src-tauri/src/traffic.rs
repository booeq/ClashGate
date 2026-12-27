use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use chrono::{Datelike, Duration as ChronoDuration, Local, NaiveDate, Timelike};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::clash_ipc::{detect_clash_dir, find_mihomo_pipe, pipe_http_request};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BucketStats {
    pub proxy_up: u64,
    pub proxy_down: u64,
    pub direct_up: u64,
    pub direct_down: u64,
}

impl BucketStats {
    pub fn proxy_total(&self) -> u64 {
        self.proxy_up + self.proxy_down
    }
    pub fn direct_total(&self) -> u64 {
        self.direct_up + self.direct_down
    }
    pub fn total(&self) -> u64 {
        self.proxy_total() + self.direct_total()
    }
}

/// Persisted hourly traffic store:
/// date ("YYYY-MM-DD") -> hour ("00".."23") -> app_name -> BucketStats
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TrafficStore {
    pub days: HashMap<String, HashMap<String, HashMap<String, BucketStats>>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimeBucket {
    pub key: String,
    pub label: String,
    pub proxy_bytes: u64,
    pub direct_bytes: u64,
    pub total_bytes: u64,
    pub top_app: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppTrafficRow {
    pub app: String,
    pub proxy_bytes: u64,
    pub direct_bytes: u64,
    pub total_bytes: u64,
    pub proxy_up: u64,
    pub proxy_down: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrafficReport {
    pub range: String,
    pub app_filter: Option<String>,
    pub proxy_bytes: u64,
    pub direct_bytes: u64,
    pub total_bytes: u64,
    pub proxy_ratio: f64,
    pub buckets: Vec<TimeBucket>,
    pub apps: Vec<AppTrafficRow>,
    pub recording: bool,
}

#[derive(Debug, Clone)]
pub struct ConnSample {
    pub id: String,
    pub app: String,
    pub is_proxy: bool,
    pub upload: u64,
    pub download: u64,
}

pub struct TrafficRecorder {
    pub store: TrafficStore,
    pub prev_conns: HashMap<String, (u64, u64)>,
    pub seeded: bool,
    pub recording: bool,
    pub dirty: bool,
    pub last_flush: Instant,
    pub store_path: PathBuf,
}

impl TrafficRecorder {
    pub fn new(store_path: PathBuf) -> Self {
        let store = if let Ok(text) = fs::read_to_string(&store_path) {
            match serde_json::from_str::<TrafficStore>(&text) {
                Ok(s) => s,
                Err(_) => {
                    // Preserve corrupted or incompatible traffic data before falling back to empty store.
                    if let Some(parent) = store_path.parent() {
                        let ts = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_secs())
                            .unwrap_or(0);
                        let backup = parent.join(format!("traffic.corrupt-{ts}.bak"));
                        let _ = fs::copy(&store_path, &backup);
                    }
                    TrafficStore::default()
                }
            }
        } else {
            TrafficStore::default()
        };

        Self {
            store,
            prev_conns: HashMap::new(),
            seeded: false,
            recording: false,
            dirty: false,
            last_flush: Instant::now(),
            store_path,
        }
    }

    /// Process a batch of live Mihomo connections and record incremental bytes into the given date/hour.
    pub fn ingest_samples(&mut self, samples: &[ConnSample], date_key: &str, hour_key: &str) {
        self.recording = true;

        if !self.seeded {
            for s in samples {
                self.prev_conns.insert(s.id.clone(), (s.upload, s.download));
            }
            self.seeded = true;
            return;
        }

        let mut alive_ids = HashSet::with_capacity(samples.len());
        for s in samples {
            alive_ids.insert(s.id.clone());
            let (prev_up, prev_down) = self.prev_conns.get(&s.id).copied().unwrap_or((0, 0));
            let dup = s.upload.saturating_sub(prev_up);
            let ddown = s.download.saturating_sub(prev_down);
            self.prev_conns.insert(s.id.clone(), (s.upload, s.download));

            if dup == 0 && ddown == 0 {
                continue;
            }

            let entry = self
                .store
                .days
                .entry(date_key.to_string())
                .or_default()
                .entry(hour_key.to_string())
                .or_default()
                .entry(s.app.clone())
                .or_default();

            if s.is_proxy {
                entry.proxy_up += dup;
                entry.proxy_down += ddown;
            } else {
                entry.direct_up += dup;
                entry.direct_down += ddown;
            }
            self.dirty = true;
        }

        // Prune closed connections so memory stays tiny
        self.prev_conns.retain(|id, _| alive_ids.contains(id));
    }

    pub fn prune_old_days(&mut self, today: NaiveDate, keep_days: i64) {
        let cutoff = today - ChronoDuration::days(keep_days);
        let before = self.store.days.len();
        self.store.days.retain(|date_str, _| {
            NaiveDate::parse_from_str(date_str, "%Y-%m-%d")
                .map(|d| d >= cutoff)
                .unwrap_or(false)
        });
        if self.store.days.len() != before {
            self.dirty = true;
        }
    }

    pub fn flush_if_needed(&mut self, force: bool) {
        if !self.dirty {
            return;
        }
        if !force && self.last_flush.elapsed() < Duration::from_secs(12) {
            return;
        }
        if let Some(parent) = self.store_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string(&self.store) {
            let tmp = self.store_path.with_extension("json.tmp");
            if fs::write(&tmp, json).is_ok() && fs::rename(&tmp, &self.store_path).is_ok() {
                self.dirty = false;
                self.last_flush = Instant::now();
            }
        }
    }

    pub fn clear(&mut self) {
        self.store.days.clear();
        self.dirty = true;
        self.flush_if_needed(true);
    }
}

/// Normalize process name / path into a clean, readable app label.
pub fn normalize_app_name(process: &str, process_path: &str) -> String {
    let p = process.trim();
    let lower_path = process_path.to_ascii_lowercase();

    if lower_path.contains("\\antigravity\\") || p.eq_ignore_ascii_case("Antigravity.exe") {
        return "Antigravity".to_string();
    }
    if p.eq_ignore_ascii_case("codex.exe") || p.eq_ignore_ascii_case("codex-windows-sandbox-service.exe") {
        return "Codex".to_string();
    }
    if p.eq_ignore_ascii_case("msedge.exe") {
        return "Microsoft Edge".to_string();
    }
    if p.eq_ignore_ascii_case("chrome.exe") {
        return "Google Chrome".to_string();
    }
    if p.eq_ignore_ascii_case("Code.exe") {
        return "VS Code".to_string();
    }
    if p.eq_ignore_ascii_case("git.exe") || p.eq_ignore_ascii_case("git-remote-https.exe") {
        return "Git".to_string();
    }
    if p.is_empty() {
        return "其他 / 系统".to_string();
    }
    p.to_string()
}

pub fn is_proxy_chains(chains: &[String]) -> bool {
    if chains.is_empty() {
        return false;
    }
    // In Mihomo, direct connections have "DIRECT" as the leaf (index 0) or sole chain element
    !chains
        .iter()
        .any(|c| c.eq_ignore_ascii_case("DIRECT") || c.eq_ignore_ascii_case("REJECT") || c.eq_ignore_ascii_case("REJECT-DROP"))
}

pub fn fetch_live_connections(pipe_name: &str) -> Option<Vec<ConnSample>> {
    let (status, body) = pipe_http_request(pipe_name, "GET", "/connections", None).ok()?;
    if status != 200 {
        return None;
    }
    let val: Value = serde_json::from_str(&body).ok()?;
    let conns = val.get("connections")?.as_array()?;

    let mut out = Vec::with_capacity(conns.len());
    for c in conns {
        let Some(id) = c.get("id").and_then(|v| v.as_str()) else {
            continue;
        };
        let upload = c.get("upload").and_then(|v| v.as_u64()).unwrap_or(0);
        let download = c.get("download").and_then(|v| v.as_u64()).unwrap_or(0);
        let chains: Vec<String> = c
            .get("chains")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|x| x.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();

        let meta = c.get("metadata");
        let proc_name = meta
            .and_then(|m| m.get("process"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let proc_path = meta
            .and_then(|m| m.get("processPath"))
            .and_then(|v| v.as_str())
            .unwrap_or("");

        out.push(ConnSample {
            id: id.to_string(),
            app: normalize_app_name(proc_name, proc_path),
            is_proxy: is_proxy_chains(&chains),
            upload,
            download,
        });
    }
    Some(out)
}

/// Build an aggregated TrafficReport for "today", "7d", or "30d", optionally filtered by one app.
pub fn build_report(
    store: &TrafficStore,
    range: &str,
    app_filter: Option<&str>,
    today: NaiveDate,
    recording: bool,
) -> TrafficReport {
    let filter_clean = app_filter
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());

    let mut app_totals: HashMap<String, BucketStats> = HashMap::new();
    let mut buckets: Vec<TimeBucket> = Vec::new();

    if range == "today" {
        let date_key = today.format("%Y-%m-%d").to_string();
        let day_map = store.days.get(&date_key);

        for h in 0..24u32 {
            let h_key = format!("{:02}", h);
            let mut b_proxy = 0u64;
            let mut b_direct = 0u64;
            let mut top_app: Option<(String, u64)> = None;

            if let Some(hours) = day_map {
                if let Some(apps_map) = hours.get(&h_key) {
                    for (app, st) in apps_map {
                        // Always accumulate into overall app ranking
                        let agg = app_totals.entry(app.clone()).or_default();
                        agg.proxy_up += st.proxy_up;
                        agg.proxy_down += st.proxy_down;
                        agg.direct_up += st.direct_up;
                        agg.direct_down += st.direct_down;

                        if let Some(ref f) = filter_clean {
                            if app != f {
                                continue;
                            }
                        }
                        let pt = st.proxy_total();
                        let dt = st.direct_total();
                        b_proxy += pt;
                        b_direct += dt;
                        let tot = pt + dt;
                        if tot > 0 {
                            if top_app.as_ref().map(|(_, v)| tot > *v).unwrap_or(true) {
                                top_app = Some((app.clone(), tot));
                            }
                        }
                    }
                }
            }

            buckets.push(TimeBucket {
                key: h_key.clone(),
                label: format!("{}:00", h_key),
                proxy_bytes: b_proxy,
                direct_bytes: b_direct,
                total_bytes: b_proxy + b_direct,
                top_app: top_app.map(|(n, _)| n),
            });
        }
    } else {
        let num_days: i64 = if range == "30d" { 30 } else { 7 };
        for offset in (0..num_days).rev() {
            let d = today - ChronoDuration::days(offset);
            let date_key = d.format("%Y-%m-%d").to_string();
            let label = format!("{:02}-{:02}", d.month(), d.day());

            let mut b_proxy = 0u64;
            let mut b_direct = 0u64;
            let mut day_app_totals: HashMap<String, u64> = HashMap::new();

            if let Some(hours) = store.days.get(&date_key) {
                for apps_map in hours.values() {
                    for (app, st) in apps_map {
                        let agg = app_totals.entry(app.clone()).or_default();
                        agg.proxy_up += st.proxy_up;
                        agg.proxy_down += st.proxy_down;
                        agg.direct_up += st.direct_up;
                        agg.direct_down += st.direct_down;

                        if let Some(ref f) = filter_clean {
                            if app != f {
                                continue;
                            }
                        }
                        let pt = st.proxy_total();
                        let dt = st.direct_total();
                        b_proxy += pt;
                        b_direct += dt;
                        *day_app_totals.entry(app.clone()).or_insert(0) += pt + dt;
                    }
                }
            }

            let top_app = day_app_totals
                .into_iter()
                .filter(|(_, v)| *v > 0)
                .max_by_key(|(_, v)| *v)
                .map(|(n, _)| n);

            buckets.push(TimeBucket {
                key: date_key,
                label,
                proxy_bytes: b_proxy,
                direct_bytes: b_direct,
                total_bytes: b_proxy + b_direct,
                top_app,
            });
        }
    }

    let proxy_bytes: u64 = buckets.iter().map(|b| b.proxy_bytes).sum();
    let direct_bytes: u64 = buckets.iter().map(|b| b.direct_bytes).sum();
    let total_bytes = proxy_bytes + direct_bytes;
    let proxy_ratio = if total_bytes > 0 {
        (proxy_bytes as f64 / total_bytes as f64) * 100.0
    } else {
        0.0
    };

    let mut apps: Vec<AppTrafficRow> = app_totals
        .into_iter()
        .filter(|(_, st)| st.total() > 0)
        .map(|(app, st)| AppTrafficRow {
            app,
            proxy_bytes: st.proxy_total(),
            direct_bytes: st.direct_total(),
            total_bytes: st.total(),
            proxy_up: st.proxy_up,
            proxy_down: st.proxy_down,
        })
        .collect();

    // Default sort by proxy bytes desc, then total desc
    apps.sort_by(|a, b| {
        b.proxy_bytes
            .cmp(&a.proxy_bytes)
            .then_with(|| b.total_bytes.cmp(&a.total_bytes))
    });

    TrafficReport {
        range: range.to_string(),
        app_filter: filter_clean,
        proxy_bytes,
        direct_bytes,
        total_bytes,
        proxy_ratio,
        buckets,
        apps,
        recording,
    }
}

/// Spawn a lightweight background thread polling Mihomo `/connections` every 3 seconds.
pub fn spawn_traffic_sampler(
    recorder: Arc<Mutex<TrafficRecorder>>,
    clash_dir_override: Arc<Mutex<Option<String>>>,
) {
    thread::spawn(move || {
        let mut tick_count: u64 = 0;
        let mut cached_pipe: Option<String> = None;
        let mut cached_override: Option<String> = None;
        loop {
            let current_override = clash_dir_override
                .lock()
                .ok()
                .and_then(|g| g.clone());
            if current_override != cached_override {
                cached_override = current_override.clone();
                cached_pipe = None;
            }

            if cached_pipe.is_none() {
                let clash_dir = detect_clash_dir(current_override.as_deref());
                cached_pipe = find_mihomo_pipe(clash_dir.as_deref());
            }

            if let Some(ref pipe_name) = cached_pipe {
                if let Some(samples) = fetch_live_connections(pipe_name) {
                    let now = Local::now();
                    let date_key = now.format("%Y-%m-%d").to_string();
                    let hour_key = format!("{:02}", now.hour());

                    if let Ok(mut rec) = recorder.lock() {
                        rec.ingest_samples(&samples, &date_key, &hour_key);
                        if tick_count % 200 == 0 {
                            rec.prune_old_days(now.date_naive(), 60);
                        }
                        rec.flush_if_needed(false);
                    }
                } else {
                    cached_pipe = None;
                    if let Ok(mut rec) = recorder.lock() {
                        rec.recording = false;
                    }
                }
            } else if let Ok(mut rec) = recorder.lock() {
                rec.recording = false;
                rec.seeded = false;
                rec.prev_conns.clear();
            }

            tick_count = tick_count.wrapping_add(1);
            thread::sleep(Duration::from_secs(3));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_normalize_app_name_maps_antigravity_and_browsers() {
        assert_eq!(
            normalize_app_name(
                "language_server.exe",
                r"C:\Users\booeq\AppData\Local\Programs\antigravity\resources\language_server.exe"
            ),
            "Antigravity"
        );
        assert_eq!(normalize_app_name("msedge.exe", ""), "Microsoft Edge");
        assert_eq!(normalize_app_name("codex.exe", ""), "Codex");
        assert_eq!(normalize_app_name("", ""), "其他 / 系统");
    }

    #[test]
    fn test_is_proxy_chains() {
        assert!(!is_proxy_chains(&["DIRECT".into()]));
        assert!(!is_proxy_chains(&["DIRECT".into(), "Microsoft".into()]));
        assert!(is_proxy_chains(&["台湾 04".into(), "MESL".into()]));
    }

    #[test]
    fn test_delta_seeding_and_aggregation() {
        let mut rec = TrafficRecorder::new(PathBuf::from("nonexistent_test_traffic.json"));

        // Poll 1: existing 1000-byte connection should only seed, NOT spike current hour
        rec.ingest_samples(
            &[ConnSample {
                id: "c1".into(),
                app: "Antigravity".into(),
                is_proxy: true,
                upload: 100,
                download: 1000,
            }],
            "2026-12-27",
            "02",
        );
        assert!(rec.store.days.is_empty());

        // Poll 2: c1 grows by +50 up / +500 down; new c2 appears with 2000 direct bytes
        rec.ingest_samples(
            &[
                ConnSample {
                    id: "c1".into(),
                    app: "Antigravity".into(),
                    is_proxy: true,
                    upload: 150,
                    download: 1500,
                },
                ConnSample {
                    id: "c2".into(),
                    app: "svchost.exe".into(),
                    is_proxy: false,
                    upload: 0,
                    download: 2000,
                },
            ],
            "2026-12-27",
            "02",
        );

        let today = NaiveDate::from_ymd_opt(2026, 12, 27).unwrap();
        let report = build_report(&rec.store, "today", None, today, true);
        assert_eq!(report.buckets.len(), 24);
        assert_eq!(report.proxy_bytes, 550);
        assert_eq!(report.direct_bytes, 2000);
        assert_eq!(report.apps.len(), 2);
        assert_eq!(report.buckets[2].proxy_bytes, 550);
        assert_eq!(report.buckets[2].direct_bytes, 2000);

        // App filter drilldown keeps full app ranking but filters buckets
        let filtered = build_report(&rec.store, "today", Some("Antigravity"), today, true);
        assert_eq!(filtered.proxy_bytes, 550);
        assert_eq!(filtered.direct_bytes, 0);
        assert_eq!(filtered.apps.len(), 2);
    }

    #[test]
    fn test_corrupt_traffic_file_is_backed_up() {
        let temp_dir = std::env::temp_dir().join(format!(
            "clashgate_traffic_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&temp_dir);
        fs::create_dir_all(&temp_dir).unwrap();
        let corrupt_path = temp_dir.join("traffic.json");
        fs::write(&corrupt_path, "{ invalid json !!!").unwrap();

        let rec = TrafficRecorder::new(corrupt_path.clone());
        assert!(rec.store.days.is_empty());

        let has_backup = fs::read_dir(&temp_dir)
            .unwrap()
            .flatten()
            .any(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("traffic.corrupt-")
            });
        assert!(has_backup, "expected corrupt traffic.json backup file");

        let _ = fs::remove_dir_all(&temp_dir);
    }
}
