const { invoke } = window.__TAURI__.core;
const { open: openDialog } = window.__TAURI__.dialog;
const { listen } = window.__TAURI__.event;

let state = {
  config: null,
  status: null,
  appMeta: null,
  updateInfo: null,
  checkingUpdate: false,
  installingUpdate: false,
  aboutOpen: false,
  processes: [],
  activeTab: "whitelist",
  categoryFilter: "全部",
  searchQuery: "",
  procSearch: "",
  dirty: false,
  modalMatchType: "dir",
  modalProxyMode: "force_proxy",
  trafficRange: "today",
  trafficAppFilter: null,
  trafficSort: "proxy",
  trafficReport: null,
  trafficTimer: null,
};

function formatBytes(bytes) {
  const b = Number(bytes) || 0;
  if (b < 1024) return `${b} B`;
  if (b < 1024 * 1024) return `${(b / 1024).toFixed(1)} KB`;
  if (b < 1024 * 1024 * 1024) return `${(b / (1024 * 1024)).toFixed(2)} MB`;
  return `${(b / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

const $ = (id) => document.getElementById(id);

function showToast(msg, type = "info", duration = 3200) {
  const el = $("toast");
  el.textContent = msg;
  el.className = `toast ${type}`;
  clearTimeout(showToast._timer);
  showToast._timer = setTimeout(() => {
    el.classList.add("hidden");
  }, duration);
}

function applyTheme(theme) {
  let effective = theme;
  if (theme === "system") {
    effective = window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
  }
  document.documentElement.setAttribute("data-theme", effective);
}

function setDirty(isDirty) {
  state.dirty = isDirty;
  $("dirty-badge").classList.toggle("hidden", !isDirty);
}

function escapeHtml(str) {
  return String(str)
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");
}

function renderStatus() {
  const s = state.status;
  if (!s) return;

  const dot = $("status-dot");
  const title = $("status-title");
  const meta = $("status-meta");
  const pills = $("status-pills");

  if (s.mihomo_running) {
    dot.className = "status-dot online";
    title.textContent = "Clash Verge";
    meta.textContent = `${s.mihomo_version || ""}`;
  } else if (s.detected_dir) {
    dot.className = "status-dot warn";
    title.textContent = "内核未运行";
    meta.textContent = "启动 Clash 后生效";
  } else {
    dot.className = "status-dot";
    title.textContent = "未找到 Clash";
    meta.textContent = "请在设置中指定目录";
  }

  const pillItems = [];
  pillItems.push(
    s.tun_enabled
      ? `<span class="mini-pill ok">TUN</span>`
      : `<span class="mini-pill warn">TUN 关</span>`
  );
  if (s.whitelist_active_in_script) {
    pillItems.push(`<span class="mini-pill ok">已生效</span>`);
  }
  pills.innerHTML = pillItems.join("");

  const showTunChip = Boolean(state.config?.whitelist_enabled && s.detected_dir && !s.tun_enabled);
  $("tun-hint-chip").classList.toggle("hidden", !showTunChip);

  $("setting-dir-display").textContent = s.detected_dir || "未检测到";
  const select = $("setting-proxy-group");
  const currentVal = state.config?.proxy_group || "auto";
  const opts = [`<option value="auto">自动（推荐）</option>`];
  for (const g of s.proxy_groups || []) {
    opts.push(`<option value="${escapeHtml(g)}">${escapeHtml(g)}</option>`);
  }
  select.innerHTML = opts.join("");
  select.value = currentVal;
}

function renderHero() {
  const cfg = state.config;
  if (!cfg) return;

  $("master-whitelist-toggle").checked = cfg.whitelist_enabled;
  const enabledCount = cfg.apps.filter((a) => a.enabled).length;
  $("nav-enabled-count").textContent = String(enabledCount);

  $("hero-summary").textContent = cfg.whitelist_enabled
    ? `已放行 ${enabledCount} 项 · 其余全部直连`
    : "已暂停（使用原版规则）";

  $("setting-theme").value = cfg.theme || "system";
  $("setting-minimize-tray").checked = cfg.minimize_to_tray !== false;
  $("setting-auto-start").checked = Boolean(cfg.auto_start);
  $("setting-silent-update").checked = cfg.silent_update_check !== false;
}

function renderApps() {
  const cfg = state.config;
  if (!cfg) return;

  const q = state.searchQuery.trim().toLowerCase();
  const list = cfg.apps.filter((app) => {
    if (state.categoryFilter !== "全部" && app.category !== state.categoryFilter) {
      return false;
    }
    if (q) {
      const hay = `${app.name} ${app.pattern} ${app.category}`.toLowerCase();
      if (!hay.includes(q)) return false;
    }
    return true;
  });

  const grid = $("app-grid");
  if (list.length === 0) {
    grid.innerHTML = `<div class="card" style="grid-column:1/-1;text-align:center;color:var(--text-muted)">无匹配项</div>`;
    return;
  }

  grid.innerHTML = list
    .map((app) => {
      const isForce = app.mode === "force_proxy";
      const tip = `${app.pattern}${app.note ? " — " + app.note : ""}`;
      return `
        <div class="app-card ${app.enabled ? "enabled" : "disabled"}" data-id="${escapeHtml(app.id)}" title="${escapeHtml(tip)}">
          <div class="app-card-top">
            <span class="app-name">${escapeHtml(app.name)}</span>
            <label class="switch">
              <input type="checkbox" class="app-toggle" data-id="${escapeHtml(app.id)}" ${app.enabled ? "checked" : ""} />
              <span class="slider"></span>
            </label>
          </div>
          <div class="app-card-bottom">
            <div class="mode-toggle">
              <button class="mode-btn ${isForce ? "active" : ""}" data-id="${escapeHtml(app.id)}" data-mode="force_proxy" title="全部流量走代理">全代理</button>
              <button class="mode-btn ${!isForce ? "active" : ""}" data-id="${escapeHtml(app.id)}" data-mode="smart_proxy" title="仅海外走代理，国内网站和下载直连">智能分流</button>
            </div>
            <button class="btn-delete" data-id="${escapeHtml(app.id)}" title="移除">&times;</button>
          </div>
        </div>
      `;
    })
    .join("");
}

function renderProcesses() {
  const q = state.procSearch.trim().toLowerCase();
  const filtered = state.processes.filter((p) => {
    if (!q) return true;
    return p.name.toLowerCase().includes(q) || p.path.toLowerCase().includes(q);
  });

  const box = $("proc-list");
  if (filtered.length === 0) {
    box.innerHTML = `<div style="text-align:center;padding:20px;color:var(--text-muted)">未找到进程</div>`;
    return;
  }

  box.innerHTML = filtered
    .map(
      (p) => `
      <div class="proc-item">
        <div class="proc-meta">
          <div class="proc-name">${escapeHtml(p.name)}</div>
          <div class="proc-path" title="${escapeHtml(p.path)}">${escapeHtml(p.path)}</div>
        </div>
        <div class="proc-actions">
          <button class="btn btn-secondary btn-xs proc-add-dir" data-name="${escapeHtml(p.name)}" data-dir="${escapeHtml(p.dir)}">按目录</button>
          <button class="btn btn-secondary btn-xs proc-add-name" data-name="${escapeHtml(p.name)}">按进程</button>
        </div>
      </div>
    `
    )
    .join("");
}

async function refreshPreview() {
  if (!state.config) return;
  try {
    const lines = await invoke("get_preview_rules", { config: state.config });
    $("rules-preview-box").textContent = lines.join("\n");
  } catch (e) {
    $("rules-preview-box").textContent = `预览失败: ${e}`;
  }
}

async function refreshStatus() {
  try {
    state.status = await invoke("get_clash_status", {
      overrideDir: state.config?.clash_dir_override || null,
    });
    renderStatus();
  } catch (e) {
    showToast(`检测失败: ${e}`, "error");
  }
}

async function refreshProcesses() {
  $("proc-list").innerHTML = `<div style="text-align:center;padding:18px;color:var(--text-muted)">扫描中...</div>`;
  try {
    state.processes = await invoke("get_running_processes");
    renderProcesses();
  } catch (e) {
    showToast(`扫描失败: ${e}`, "error");
  }
}

async function persistConfig() {
  try {
    state.config = await invoke("save_config", { config: state.config });
  } catch (e) {
    showToast(`保存失败: ${e}`, "error");
  }
}

async function applyWhitelist() {
  const btn = $("btn-apply");
  btn.disabled = true;
  btn.querySelector("span").textContent = "应用中...";
  try {
    const res = await invoke("apply_whitelist", { config: state.config });
    if (res.success) {
      state.config = await invoke("get_config");
      setDirty(false);
      renderHero();
      await refreshStatus();
      await refreshPreview();
      showToast(res.message, res.hot_reloaded ? "success" : "warn", 3500);
    } else {
      showToast(res.message, "error", 4500);
    }
  } catch (e) {
    showToast(`应用失败: ${e}`, "error", 4500);
  } finally {
    btn.disabled = false;
    btn.querySelector("span").textContent = "应用";
  }
}

function addAppEntry({ name, matchType, pattern, mode, category = "自定义", note = "" }) {
  const cleanPattern = pattern.trim();
  if (!cleanPattern) {
    showToast("请填写路径或进程名", "error");
    return false;
  }
  const exists = state.config.apps.find(
    (a) => a.match_type === matchType && a.pattern.toLowerCase() === cleanPattern.toLowerCase()
  );
  if (exists) {
    exists.enabled = true;
    showToast(`已启用「${exists.name}」`, "info");
  } else {
    state.config.apps.unshift({
      id: `custom_${Date.now()}`,
      name: name.trim() || cleanPattern,
      category,
      enabled: true,
      mode,
      match_type: matchType,
      pattern: cleanPattern,
      extra_patterns: [],
      note,
      detected: true,
    });
    showToast(`已添加「${name.trim() || cleanPattern}」`, "success");
  }
  setDirty(true);
  renderHero();
  renderApps();
  persistConfig();
  return true;
}

async function refreshTraffic() {
  try {
    state.trafficReport = await invoke("get_traffic_stats", {
      range: state.trafficRange,
      appFilter: state.trafficAppFilter,
    });
    renderTraffic();
  } catch (e) {
    showToast(`读取流量统计失败: ${e}`, "error");
  }
}

function renderTraffic() {
  const rep = state.trafficReport;
  if (!rep) return;

  const recEl = $("traffic-rec-status");
  recEl.classList.toggle("live", Boolean(rep.recording));
  $("traffic-rec-text").textContent = rep.recording ? "实时记录中" : "等待内核连接";

  $("kpi-proxy").textContent = formatBytes(rep.proxy_bytes);
  $("kpi-direct").textContent = formatBytes(rep.direct_bytes);
  $("kpi-total").textContent = formatBytes(rep.total_bytes);
  $("kpi-ratio").textContent = `梯子 ${rep.proxy_ratio.toFixed(1)}%`;

  // Chart header
  if (state.trafficAppFilter) {
    $("chart-title").textContent = `时段分布 · ${state.trafficAppFilter}`;
    $("btn-clear-app-filter").classList.remove("hidden");
  } else {
    $("chart-title").textContent = "时段分布 · 全部汇总";
    $("btn-clear-app-filter").classList.add("hidden");
  }

  // Render stacked bars
  const chart = $("traffic-bar-chart");
  const buckets = rep.buckets || [];
  const maxTotal = Math.max(1, ...buckets.map((b) => b.total_bytes));
  const showEvery = buckets.length > 16 ? 3 : buckets.length > 10 ? 2 : 1;

  chart.innerHTML = buckets
    .map((b, idx) => {
      const showLabel = idx % showEvery === 0 || idx === buckets.length - 1;
      const xLbl = showLabel
        ? `<span class="bar-x">${escapeHtml(rep.range === "today" ? b.key : b.label)}</span>`
        : "";
      if (b.total_bytes === 0) {
        return `<div class="bar-col" data-idx="${idx}"><div class="bar-empty"></div>${xLbl}</div>`;
      }
      const totalPct = Math.max(4, (b.total_bytes / maxTotal) * 100);
      const proxyPct = (b.proxy_bytes / b.total_bytes) * 100;
      const directPct = 100 - proxyPct;
      return `
        <div class="bar-col" data-idx="${idx}">
          <div class="bar-stack" style="height:${totalPct.toFixed(1)}%">
            ${b.proxy_bytes > 0 ? `<div class="bar-seg-proxy" style="height:${proxyPct.toFixed(1)}%"></div>` : ""}
            ${b.direct_bytes > 0 ? `<div class="bar-seg-direct" style="height:${directPct.toFixed(1)}%"></div>` : ""}
          </div>
          ${xLbl}
        </div>
      `;
    })
    .join("");

  // Render app ranking
  const rankEl = $("traffic-rank-list");
  const apps = [...(rep.apps || [])];
  if (state.trafficSort === "total") {
    apps.sort((a, b) => b.total_bytes - a.total_bytes);
  } else {
    apps.sort((a, b) => b.proxy_bytes - a.proxy_bytes || b.total_bytes - a.total_bytes);
  }

  if (apps.length === 0) {
    rankEl.innerHTML = `<div style="text-align:center;padding:24px;color:var(--text-muted)">暂无流量记录（保持 ClashGate 托盘运行即可自动统计）</div>`;
    return;
  }

  const maxAppTotal = Math.max(1, ...apps.map((a) => a.total_bytes));
  rankEl.innerHTML = apps
    .map((a) => {
      const selected = state.trafficAppFilter === a.app;
      const barPct = Math.max(2, (a.total_bytes / maxAppTotal) * 100);
      const pPct = a.total_bytes > 0 ? (a.proxy_bytes / a.total_bytes) * barPct : 0;
      const dPct = Math.max(0, barPct - pPct);
      return `
        <div class="rank-row ${selected ? "selected" : ""}" data-app="${escapeHtml(a.app)}">
          <div class="rank-top">
            <span class="rank-name">${escapeHtml(a.app)}</span>
            <span class="rank-nums">
              <span class="num-proxy">梯子 ${formatBytes(a.proxy_bytes)}</span>
              <span class="num-direct">直连 ${formatBytes(a.direct_bytes)}</span>
            </span>
          </div>
          <div class="rank-bar-track">
            <div class="rank-bar-proxy" style="width:${pPct.toFixed(1)}%"></div>
            <div class="rank-bar-direct" style="width:${dPct.toFixed(1)}%"></div>
          </div>
        </div>
      `;
    })
    .join("");
}

function formatTokenSource(meta) {
  if (!meta) return "未配置（公开仓库无需配置）";
  const map = {
    local_override: "已使用本地手动配置的更新凭据",
    env_gh_token: "已自动读取环境变量 GH_TOKEN",
    env_github_token: "已自动读取环境变量 GITHUB_TOKEN",
    gh_cli: "已自动复用本机 gh CLI 凭据",
    git_credential: "已自动复用本机 Git 凭据管理器",
    env_ai_tools_pat: "已自动读取环境变量 AI_TOOLS_UPDATER_PAT",
    workspace_secret: "已自动读取工作区只读凭据",
    none: "未配置（公开仓库无需配置，私有仓库可手动填入只读 PAT）",
  };
  return map[meta.token_source] || "未配置";
}

function renderAppMeta() {
  const meta = state.appMeta;
  if (!meta) return;
  const verText = `v${meta.version}`;
  $("settings-version-text").textContent = verText;
  $("about-version-badge").textContent = verText;
  $("about-data-dir-path").textContent = meta.data_dir;
  $("about-token-source").textContent = formatTokenSource(meta);
}

function renderUpdateIndicators() {
  const hasUpdate = Boolean(state.updateInfo && state.updateInfo.has_update);
  $("topbar-update-dot").classList.toggle("hidden", !hasUpdate);
  $("nav-update-dot").classList.toggle("hidden", !hasUpdate);
  $("about-entry-dot").classList.toggle("hidden", !hasUpdate);
}

function renderUpdateSection(errorMsg = null) {
  renderUpdateIndicators();
  const statusEl = $("about-update-status");
  const availBox = $("about-update-available");
  const btnCheck = $("btn-check-update");

  btnCheck.disabled = state.checkingUpdate || state.installingUpdate;
  btnCheck.textContent = state.checkingUpdate ? "检查中..." : "检查更新";

  if (errorMsg) {
    statusEl.textContent = errorMsg;
    availBox.classList.add("hidden");
    return;
  }

  const info = state.updateInfo;
  if (!info) {
    statusEl.textContent = "点击检查 GitHub Releases 最新版本";
    availBox.classList.add("hidden");
    return;
  }

  if (info.has_update) {
    statusEl.textContent = `发现新版本 v${info.latest_version}（当前 v${info.current_version}）`;
    $("about-latest-version").textContent = `新版本 v${info.latest_version}`;
    $("about-published-at").textContent = info.published_at ? info.published_at.slice(0, 10) : "";
    $("about-release-notes").textContent = info.release_notes || "暂无更新说明。";
    const sizeText = info.exe_size ? ` · ${formatBytes(info.exe_size)}` : "";
    $("about-asset-meta").textContent = info.exe_asset_name
      ? `${info.exe_asset_name}${sizeText}`
      : "未检测到便携版 .exe 资产";
    $("btn-install-update").disabled = state.installingUpdate || !info.exe_asset_name;
    availBox.classList.remove("hidden");
  } else {
    statusEl.textContent = `当前已是最新版本（v${info.current_version}）`;
    availBox.classList.add("hidden");
  }
}

function setAboutView(open) {
  state.aboutOpen = open;
  $("settings-main-view").classList.toggle("hidden", open);
  $("settings-about-view").classList.toggle("hidden", !open);
  if (state.activeTab === "settings") {
    $("page-title").textContent = open ? "关于 ClashGate" : "设置";
  }
}

async function runUpdateCheck(silent = false) {
  if (state.checkingUpdate) return;
  state.checkingUpdate = true;
  if (!silent) {
    renderUpdateSection();
  }
  try {
    const res = await invoke("check_for_updates");
    state.updateInfo = res;
    renderUpdateSection();
    if (!silent) {
      if (res.has_update) {
        showToast(`发现新版本 v${res.latest_version}`, "info");
      } else {
        showToast(`当前已是最新版本 v${res.current_version}`, "success", 2200);
      }
    }
  } catch (e) {
    if (!silent) {
      renderUpdateSection(String(e));
      showToast(String(e), "error", 4000);
    }
  } finally {
    state.checkingUpdate = false;
    renderUpdateSection();
  }
}

function switchTab(tab) {
  state.activeTab = tab;
  document.querySelectorAll(".nav-item").forEach((b) => {
    b.classList.toggle("active", b.dataset.tab === tab);
  });
  document.querySelectorAll(".tab-panel").forEach((p) => {
    p.classList.toggle("active", p.id === `tab-${tab}`);
  });
  $("btn-topbar-settings").classList.toggle("active", tab === "settings");
  if (tab !== "settings") {
    setAboutView(false);
  }
  const titles = {
    whitelist: "应用白名单",
    traffic: "流量统计",
    processes: "进程扫描",
    preview: "规则预览",
    settings: state.aboutOpen ? "关于 ClashGate" : "设置",
  };
  $("page-title").textContent = titles[tab] || "ClashGate";

  clearInterval(state.trafficTimer);
  state.trafficTimer = null;

  if (tab === "traffic") {
    refreshTraffic();
    state.trafficTimer = setInterval(refreshTraffic, 5000);
  } else if (tab === "processes" && state.processes.length === 0) {
    refreshProcesses();
  } else if (tab === "preview") {
    refreshPreview();
  }
}

function bindEvents() {
  document.querySelectorAll(".nav-item").forEach((btn) => {
    btn.addEventListener("click", () => switchTab(btn.dataset.tab));
  });

  $("master-whitelist-toggle").addEventListener("change", (e) => {
    state.config.whitelist_enabled = e.target.checked;
    setDirty(true);
    renderHero();
    renderStatus();
    persistConfig();
  });

  $("btn-apply").addEventListener("click", applyWhitelist);
  $("clash-status-card").addEventListener("click", async () => {
    await refreshStatus();
    showToast("状态已刷新", "info", 1500);
  });

  $("category-filters").addEventListener("click", (e) => {
    const btn = e.target.closest(".pill");
    if (!btn) return;
    state.categoryFilter = btn.dataset.cat;
    document.querySelectorAll("#category-filters .pill").forEach((p) => p.classList.remove("active"));
    btn.classList.add("active");
    renderApps();
  });

  $("app-search").addEventListener("input", (e) => {
    state.searchQuery = e.target.value;
    renderApps();
  });
  $("proc-search").addEventListener("input", (e) => {
    state.procSearch = e.target.value;
    renderProcesses();
  });

  $("app-grid").addEventListener("change", (e) => {
    if (e.target.classList.contains("app-toggle")) {
      const app = state.config.apps.find((a) => a.id === e.target.dataset.id);
      if (app) {
        app.enabled = e.target.checked;
        setDirty(true);
        renderHero();
        renderApps();
        persistConfig();
      }
    }
  });

  $("app-grid").addEventListener("click", (e) => {
    const modeBtn = e.target.closest(".mode-btn");
    if (modeBtn) {
      const app = state.config.apps.find((a) => a.id === modeBtn.dataset.id);
      if (app && app.mode !== modeBtn.dataset.mode) {
        app.mode = modeBtn.dataset.mode;
        setDirty(true);
        renderHero();
        renderApps();
        persistConfig();
      }
      return;
    }

    const delBtn = e.target.closest(".btn-delete");
    if (delBtn) {
      state.config.apps = state.config.apps.filter((a) => a.id !== delBtn.dataset.id);
      setDirty(true);
      renderHero();
      renderApps();
      persistConfig();
    }
  });

  $("btn-refresh-procs").addEventListener("click", refreshProcesses);
  $("proc-list").addEventListener("click", (e) => {
    const dirBtn = e.target.closest(".proc-add-dir");
    if (dirBtn) {
      const baseName = dirBtn.dataset.name.replace(/\.exe$/i, "");
      addAppEntry({
        name: baseName,
        matchType: "dir",
        pattern: dirBtn.dataset.dir,
        mode: "force_proxy",
      });
      return;
    }
    const nameBtn = e.target.closest(".proc-add-name");
    if (nameBtn) {
      const baseName = nameBtn.dataset.name.replace(/\.exe$/i, "");
      addAppEntry({
        name: baseName,
        matchType: "name",
        pattern: nameBtn.dataset.name,
        mode: "force_proxy",
      });
    }
  });

  $("btn-copy-rules").addEventListener("click", async () => {
    await navigator.clipboard.writeText($("rules-preview-box").textContent);
    showToast("已复制", "success", 1800);
  });

  $("setting-proxy-group").addEventListener("change", (e) => {
    state.config.proxy_group = e.target.value;
    setDirty(true);
    persistConfig();
  });

  $("setting-theme").addEventListener("change", (e) => {
    state.config.theme = e.target.value;
    applyTheme(state.config.theme);
    persistConfig();
  });

  $("setting-minimize-tray").addEventListener("change", (e) => {
    state.config.minimize_to_tray = e.target.checked;
    persistConfig();
  });

  $("setting-auto-start").addEventListener("change", async (e) => {
    const enabled = e.target.checked;
    try {
      state.config = await invoke("set_auto_start", { enabled });
      showToast(enabled ? "已开启开机静默启动" : "已关闭开机启动", "success", 2200);
    } catch (err) {
      e.target.checked = !enabled;
      showToast(`设置开机启动失败: ${err}`, "error", 4000);
    }
  });

  $("setting-silent-update").addEventListener("change", (e) => {
    state.config.silent_update_check = e.target.checked;
    persistConfig();
  });

  $("btn-topbar-settings").addEventListener("click", () => {
    setAboutView(false);
    switchTab("settings");
  });

  const openAboutHandler = () => {
    setAboutView(true);
    renderAppMeta();
    renderUpdateSection();
  };
  $("btn-open-about").addEventListener("click", openAboutHandler);
  $("btn-open-about").addEventListener("keydown", (e) => {
    if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      openAboutHandler();
    }
  });
  $("btn-back-settings").addEventListener("click", () => setAboutView(false));

  $("btn-check-update").addEventListener("click", () => runUpdateCheck(false));

  $("btn-install-update").addEventListener("click", async () => {
    if (!state.updateInfo || state.installingUpdate) return;
    state.installingUpdate = true;
    $("btn-install-update").disabled = true;
    $("btn-install-update").textContent = "更新中...";
    $("btn-check-update").disabled = true;
    $("about-progress-wrap").classList.remove("hidden");
    $("about-progress-fill").style.width = "0%";
    $("about-progress-pct").textContent = "0%";
    $("about-progress-msg").textContent = "正在启动下载...";
    try {
      await invoke("download_and_install_update", { update: state.updateInfo });
      $("about-progress-fill").style.width = "100%";
      $("about-progress-pct").textContent = "100%";
      $("about-progress-msg").textContent = "校验通过，即将重启应用...";
      showToast("下载校验完成，正在原地替换并重启...", "success", 3000);
    } catch (e) {
      state.installingUpdate = false;
      $("btn-install-update").disabled = false;
      $("btn-install-update").textContent = "立即更新";
      $("btn-check-update").disabled = false;
      $("about-progress-msg").textContent = `更新失败: ${e}`;
      showToast(`更新失败: ${e}`, "error", 5000);
    }
  });

  $("btn-toggle-token").addEventListener("click", () => {
    $("about-token-editor").classList.toggle("hidden");
  });

  $("btn-save-token").addEventListener("click", async () => {
    const val = $("input-updater-token").value.trim();
    if (!val) {
      showToast("请输入有效的 GitHub PAT，或点击「清除」移除本地凭据", "warn");
      return;
    }
    try {
      state.appMeta = await invoke("save_updater_token", { token: val });
      $("input-updater-token").value = "";
      $("about-token-editor").classList.add("hidden");
      renderAppMeta();
      showToast("已保存本地更新凭据", "success", 2200);
    } catch (e) {
      showToast(`保存失败: ${e}`, "error");
    }
  });

  $("btn-clear-token").addEventListener("click", async () => {
    try {
      state.appMeta = await invoke("save_updater_token", { token: "" });
      $("input-updater-token").value = "";
      $("about-token-editor").classList.add("hidden");
      renderAppMeta();
      showToast("已清除本地更新凭据", "info", 2200);
    } catch (e) {
      showToast(`清除失败: ${e}`, "error");
    }
  });

  $("btn-open-changelog").addEventListener("click", async () => {
    const url = state.appMeta?.releases_url || "https://github.com/booeq/ClashGate/releases";
    try {
      await invoke("open_external_url", { url });
    } catch (e) {
      showToast(`打开失败: ${e}`, "error");
    }
  });

  $("btn-open-repo").addEventListener("click", async () => {
    const url = state.appMeta?.repo_url || "https://github.com/booeq/ClashGate";
    try {
      await invoke("open_external_url", { url });
    } catch (e) {
      showToast(`打开失败: ${e}`, "error");
    }
  });

  $("btn-open-data-dir").addEventListener("click", async () => {
    try {
      await invoke("open_data_dir");
    } catch (e) {
      showToast(`打开目录失败: ${e}`, "error");
    }
  });

  // Traffic Tab Events
  $("traffic-range-pills").addEventListener("click", (e) => {
    const btn = e.target.closest(".pill");
    if (!btn) return;
    state.trafficRange = btn.dataset.range;
    document.querySelectorAll("#traffic-range-pills .pill").forEach((p) => p.classList.remove("active"));
    btn.classList.add("active");
    refreshTraffic();
  });

  $("traffic-sort-toggle").addEventListener("click", (e) => {
    const btn = e.target.closest(".mode-btn");
    if (!btn) return;
    state.trafficSort = btn.dataset.sort;
    document.querySelectorAll("#traffic-sort-toggle .mode-btn").forEach((b) => b.classList.remove("active"));
    btn.classList.add("active");
    renderTraffic();
  });

  $("traffic-rank-list").addEventListener("click", (e) => {
    const row = e.target.closest(".rank-row");
    if (!row) return;
    const app = row.dataset.app;
    state.trafficAppFilter = state.trafficAppFilter === app ? null : app;
    refreshTraffic();
  });

  $("btn-clear-app-filter").addEventListener("click", () => {
    state.trafficAppFilter = null;
    refreshTraffic();
  });

  $("btn-clear-traffic").addEventListener("click", async () => {
    try {
      await invoke("clear_traffic_stats");
      state.trafficAppFilter = null;
      await refreshTraffic();
      showToast("已清空流量记录", "info", 2000);
    } catch (e) {
      showToast(`清空失败: ${e}`, "error");
    }
  });

  // Bar Chart Hover Tooltip
  const barChart = $("traffic-bar-chart");
  const tooltip = $("chart-tooltip");
  barChart.addEventListener("mousemove", (e) => {
    const col = e.target.closest(".bar-col");
    if (!col || !state.trafficReport) {
      tooltip.classList.add("hidden");
      return;
    }
    const b = state.trafficReport.buckets[Number(col.dataset.idx)];
    if (!b) return;
    tooltip.innerHTML = `
      <div style="font-weight:700;margin-bottom:3px">${escapeHtml(b.label)}</div>
      <div>🔵 梯子：${formatBytes(b.proxy_bytes)}</div>
      <div>🟢 直连：${formatBytes(b.direct_bytes)}</div>
      ${b.top_app ? `<div style="color:#cbd5e1;margin-top:2px">主力：${escapeHtml(b.top_app)}</div>` : ""}
    `;
    tooltip.classList.remove("hidden");
    const left = Math.min(window.innerWidth - 180, e.clientX + 12);
    const top = Math.max(12, e.clientY - 76);
    tooltip.style.left = `${left}px`;
    tooltip.style.top = `${top}px`;
  });
  barChart.addEventListener("mouseleave", () => {
    tooltip.classList.add("hidden");
  });

  $("btn-pick-clash-dir").addEventListener("click", async () => {
    const selected = await openDialog({ directory: true, multiple: false, title: "选择 Clash Verge 目录" });
    if (selected) {
      state.config.clash_dir_override = selected;
      await persistConfig();
      await refreshStatus();
      showToast("目录已更新", "success");
    }
  });

  $("btn-restore-clash").addEventListener("click", async () => {
    state.config.whitelist_enabled = false;
    renderHero();
    await applyWhitelist();
  });

  $("btn-reset-apps").addEventListener("click", async () => {
    state.config = await invoke("reset_default_apps", { config: state.config });
    setDirty(true);
    renderHero();
    renderApps();
    showToast("已重置默认列表", "info");
  });

  const openModal = () => {
    $("add-name").value = "";
    $("add-pattern").value = "";
    $("add-modal").classList.remove("hidden");
  };
  const closeModal = () => $("add-modal").classList.add("hidden");

  $("btn-add-app").addEventListener("click", openModal);
  $("btn-close-modal").addEventListener("click", closeModal);
  $("btn-cancel-modal").addEventListener("click", closeModal);

  $("add-match-type").addEventListener("click", (e) => {
    const btn = e.target.closest(".seg-btn");
    if (!btn) return;
    state.modalMatchType = btn.dataset.val;
    document.querySelectorAll("#add-match-type .seg-btn").forEach((b) => b.classList.remove("active"));
    btn.classList.add("active");
    const labels = {
      dir: ["安装目录", "选择或输入目录路径", true],
      exe: [".exe 路径", "选择或输入 .exe 路径", true],
      name: ["进程名", "例如：msedge.exe", false],
    };
    const [lbl, ph, showBrowse] = labels[state.modalMatchType];
    $("add-pattern-label").textContent = lbl;
    $("add-pattern").placeholder = ph;
    $("btn-browse-target").classList.toggle("hidden", !showBrowse);
  });

  $("add-proxy-mode").addEventListener("click", (e) => {
    const btn = e.target.closest(".seg-btn");
    if (!btn) return;
    state.modalProxyMode = btn.dataset.val;
    document.querySelectorAll("#add-proxy-mode .seg-btn").forEach((b) => b.classList.remove("active"));
    btn.classList.add("active");
  });

  $("btn-browse-target").addEventListener("click", async () => {
    const isDir = state.modalMatchType === "dir";
    const selected = await openDialog({
      directory: isDir,
      multiple: false,
      title: isDir ? "选择安装目录" : "选择 .exe",
      filters: isDir ? undefined : [{ name: "可执行文件", extensions: ["exe"] }],
    });
    if (selected) {
      $("add-pattern").value = selected;
      if (!$("add-name").value.trim()) {
        const parts = selected.split(/[\\/]/).filter(Boolean);
        const last = parts[parts.length - 1] || "";
        $("add-name").value = last.replace(/\.exe$/i, "");
      }
    }
  });

  $("btn-confirm-add").addEventListener("click", () => {
    const ok = addAppEntry({
      name: $("add-name").value,
      matchType: state.modalMatchType,
      pattern: $("add-pattern").value,
      mode: state.modalProxyMode,
    });
    if (ok) closeModal();
  });
}

async function init() {
  bindEvents();
  const colorSchemeMedia = window.matchMedia("(prefers-color-scheme: dark)");
  const onColorSchemeChange = () => {
    if ((state.config?.theme || "system") === "system") {
      applyTheme("system");
    }
  };
  if (typeof colorSchemeMedia.addEventListener === "function") {
    colorSchemeMedia.addEventListener("change", onColorSchemeChange);
  } else if (typeof colorSchemeMedia.addListener === "function") {
    colorSchemeMedia.addListener(onColorSchemeChange);
  }
  try {
    await listen("update-progress", (event) => {
      const p = event.payload || {};
      $("about-progress-wrap").classList.remove("hidden");
      const pct = Math.max(0, Math.min(100, Number(p.percent) || 0));
      $("about-progress-fill").style.width = `${pct.toFixed(1)}%`;
      $("about-progress-pct").textContent = `${Math.round(pct)}%`;
      if (p.message) {
        $("about-progress-msg").textContent =
          p.stage === "downloading" && p.total > 0
            ? `${p.message} (${formatBytes(p.downloaded)} / ${formatBytes(p.total)})`
            : p.message;
      }
    });
  } catch (_) {}

  try {
    state.config = await invoke("get_config");
    state.appMeta = await invoke("get_app_meta");
    applyTheme(state.config.theme || "system");
    renderHero();
    renderApps();
    renderAppMeta();
    renderUpdateSection();
    await refreshStatus();
    if (state.config.silent_update_check !== false) {
      runUpdateCheck(true);
    }
  } catch (e) {
    showToast(`初始化失败: ${e}`, "error", 5000);
  }
}

window.addEventListener("DOMContentLoaded", init);
