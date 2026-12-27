(function () {
  "use strict";

  const QUALITY_OPTIONS = [
    "4320p 60fps (8K)",
    "2160p 60fps (4K)",
    "1440p 60fps",
    "1080p 60fps",
    "1080p",
    "720p 60fps",
    "480p",
    "Audio Only (MP3)"
  ];
  const CONN_OPTIONS = ["2", "5", "8", "10", "16"];
  const RING_CIRCUMFERENCE = 2 * Math.PI * 22;
  const MAX_LOG_LINES = 600;

  const state = {
    nav: "download",
    busy: false,
    consoleOpen: false,
    settings: {
      theme: "dark",
      default_quality: "1080p 60fps",
      save_path: "",
      download_subtitles: false,
      embed_thumbnail: true,
      embed_metadata: true,
      max_connections: "5",
      start_with_windows: false
    },
    history: [],
    appVersion: "5.0.4",
    pendingUpdate: null,
    ytdlpVersion: "--",
    ffmpegVersion: "--",
    logCount: 0,
    logHasContent: false,
    lastUrl: ""
  };

  const $ = (id) => document.getElementById(id);

  window.addEventListener("error", (e) => {
    ipc("js_error", { message: String(e.message || e), line: e.lineno || 0 });
  });
  window.addEventListener("unhandledrejection", (e) => {
    ipc("js_error", { message: String(e.reason || e) });
  });

  function ipc(cmd, payload) {
    const msg = JSON.stringify(Object.assign({ cmd }, payload || {}));
    if (window.ipc && typeof window.ipc.postMessage === "function") {
      window.ipc.postMessage(msg);
    }
  }

  // Theme
  function applyTheme(mode) {
    const norm = ["dark", "light", "system"].includes(mode) ? mode : "dark";
    const effective =
      norm === "system"
        ? window.matchMedia("(prefers-color-scheme: light)").matches
          ? "light"
          : "dark"
        : norm;
    document.documentElement.setAttribute("data-theme", effective);
    document.querySelectorAll("[data-theme-choice]").forEach((btn) => {
      btn.setAttribute("aria-pressed", String(btn.dataset.themeChoice === norm));
    });
  }

  window.matchMedia("(prefers-color-scheme: light)").addEventListener("change", () => {
    if (state.settings.theme === "system") applyTheme("system");
  });

  // Toast
  function showToast(message, kind) {
    const host = $("toast-host");
    const el = document.createElement("div");
    el.className = "toast " + (kind || "info");
    const iconPath =
      kind === "success"
        ? '<polyline points="20 6 9 17 4 12"/>'
        : kind === "error"
          ? '<circle cx="12" cy="12" r="9"/><line x1="12" y1="8" x2="12" y2="12"/><line x1="12" y1="16" x2="12.01" y2="16"/>'
          : '<circle cx="12" cy="12" r="9"/><path d="M12 16v-4m0-4h.01"/>';
    el.innerHTML = `<svg class="icon icon-sm" viewBox="0 0 24 24" aria-hidden="true">${iconPath}</svg><span></span>`;
    el.querySelector("span").textContent = message;
    host.appendChild(el);
    setTimeout(() => {
      el.style.opacity = "0";
      el.style.transition = "opacity 180ms ease";
      setTimeout(() => el.remove(), 200);
    }, 3600);
  }

  // Navigation
  const NAV_TITLES = {
    download: "Download",
    history: "History",
    settings: "Settings",
    about: "About"
  };

  function switchNav(name) {
    if (!NAV_TITLES[name]) return;
    state.nav = name;
    document.querySelectorAll(".nav-item").forEach((btn) => {
      if (btn.dataset.nav === name) btn.setAttribute("aria-current", "page");
      else btn.removeAttribute("aria-current");
    });
    document.querySelectorAll(".view").forEach((sec) => {
      sec.classList.toggle("active", sec.id === "view-" + name);
    });
    $("topbar-title").textContent = NAV_TITLES[name];
    closeAllListboxes();
  }

  document.querySelectorAll(".nav-item").forEach((btn) => {
    btn.addEventListener("click", () => switchNav(btn.dataset.nav));
  });

  // Console Drawer
  function setConsoleOpen(open) {
    state.consoleOpen = !!open;
    $("console-panel").classList.toggle("open", state.consoleOpen);
    $("console-toggle").setAttribute("aria-pressed", String(state.consoleOpen));
  }

  $("console-toggle").addEventListener("click", () => setConsoleOpen(!state.consoleOpen));

  function appendLog(line, level) {
    const logEl = $("console-log");
    if (!state.logHasContent) {
      logEl.textContent = "";
      state.logHasContent = true;
    }
    const pinned = logEl.scrollHeight - logEl.scrollTop - logEl.clientHeight < 40;
    const div = document.createElement("div");
    if (level === "error") div.className = "log-err";
    else if (level === "warn") div.className = "log-warn";
    else if (level === "dim") div.className = "log-dim";
    div.textContent = line;
    logEl.appendChild(div);
    state.logCount += 1;
    if (state.logCount > MAX_LOG_LINES) {
      while (logEl.childElementCount > MAX_LOG_LINES) {
        logEl.removeChild(logEl.firstElementChild);
      }
      state.logCount = logEl.childElementCount;
    }
    if (pinned) logEl.scrollTop = logEl.scrollHeight;
  }

  $("btn-clear-log").addEventListener("click", () => {
    $("console-log").innerHTML = '<span class="log-dim">Cleared.</span>';
    state.logHasContent = false;
    state.logCount = 0;
  });

  $("btn-copy-log").addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText($("console-log").innerText);
      showToast("Console log copied", "success");
    } catch (_) {
      showToast("Unable to copy log", "error");
    }
  });

  // Custom ARIA Listbox (full keyboard parity)
  const listboxes = [];

  function closeAllListboxes(except) {
    listboxes.forEach((lb) => {
      if (lb.root !== except) lb.close();
    });
  }

  function createListbox(rootId, valueSpanId, options, onChange) {
    const root = $(rootId);
    const trigger = root.querySelector(".listbox-trigger");
    const menu = root.querySelector(".listbox-menu");
    const valueSpan = $(valueSpanId);
    let current = root.dataset.value || options[0];
    let activeIdx = Math.max(0, options.indexOf(current));
    let typeBuf = "";
    let typeTimer = null;

    function render() {
      menu.innerHTML = "";
      options.forEach((opt, i) => {
        const el = document.createElement("div");
        el.className = "listbox-option" + (i === activeIdx ? " active" : "");
        el.setAttribute("role", "option");
        el.setAttribute("aria-selected", String(opt === current));
        el.dataset.index = String(i);
        const label = document.createElement("span");
        label.textContent = opt;
        el.appendChild(label);
        if (opt === current) {
          el.insertAdjacentHTML(
            "beforeend",
            '<svg class="icon icon-sm" viewBox="0 0 24 24" aria-hidden="true"><polyline points="20 6 9 17 4 12"/></svg>'
          );
        }
        el.addEventListener("mousedown", (e) => {
          e.preventDefault();
          select(opt, true);
          close();
          trigger.focus();
        });
        menu.appendChild(el);
      });
    }

    function open() {
      closeAllListboxes(root);
      activeIdx = Math.max(0, options.indexOf(current));
      render();
      trigger.setAttribute("aria-expanded", "true");
      menu.classList.add("open");
    }

    function close() {
      trigger.setAttribute("aria-expanded", "false");
      menu.classList.remove("open");
    }

    function select(opt, notify) {
      if (!options.includes(opt)) return;
      current = opt;
      root.dataset.value = opt;
      valueSpan.textContent = opt;
      activeIdx = options.indexOf(opt);
      if (notify && onChange) onChange(opt);
    }

    function handleKey(e) {
      const isOpen = trigger.getAttribute("aria-expanded") === "true";
      if (e.key === "ArrowDown") {
        e.preventDefault();
        if (!isOpen) open();
        else {
          activeIdx = (activeIdx + 1) % options.length;
          render();
        }
      } else if (e.key === "ArrowUp") {
        e.preventDefault();
        if (!isOpen) open();
        else {
          activeIdx = (activeIdx - 1 + options.length) % options.length;
          render();
        }
      } else if (e.key === "Home") {
        e.preventDefault();
        if (!isOpen) open();
        activeIdx = 0;
        render();
      } else if (e.key === "End") {
        e.preventDefault();
        if (!isOpen) open();
        activeIdx = options.length - 1;
        render();
      } else if (e.key === "Enter" || e.key === " ") {
        e.preventDefault();
        if (!isOpen) open();
        else {
          select(options[activeIdx], true);
          close();
        }
      } else if (e.key === "Escape") {
        if (isOpen) {
          e.preventDefault();
          close();
        }
      } else if (e.key.length === 1 && !e.ctrlKey && !e.metaKey && !e.altKey) {
        typeBuf += e.key.toLowerCase();
        clearTimeout(typeTimer);
        typeTimer = setTimeout(() => { typeBuf = ""; }, 500);
        const found = options.findIndex((o) => o.toLowerCase().startsWith(typeBuf));
        if (found >= 0) {
          activeIdx = found;
          if (isOpen) render();
          else select(options[found], true);
        }
      }
    }

    trigger.addEventListener("click", () => {
      if (trigger.getAttribute("aria-expanded") === "true") close();
      else open();
    });
    trigger.addEventListener("keydown", handleKey);
    render();

    const api = { root, open, close, select, getValue: () => current };
    listboxes.push(api);
    return api;
  }

  document.addEventListener("click", (e) => {
    if (!e.target.closest(".listbox")) closeAllListboxes();
  });

  const qualityLB = createListbox("quality-listbox", "quality-value", QUALITY_OPTIONS);
  const defaultQualityLB = createListbox(
    "default-quality-listbox",
    "default-q-value",
    QUALITY_OPTIONS,
    (val) => {
      state.settings.default_quality = val;
      qualityLB.select(val, false);
      ipc("update_setting", { key: "default_quality", value: val });
    }
  );
  const connLB = createListbox("conn-listbox", "conn-value", CONN_OPTIONS, (val) => {
    state.settings.max_connections = val;
    ipc("update_setting", { key: "max_connections", value: val });
  });

  // URL Validation
  function classifyUrl(raw) {
    const val = raw.trim();
    if (!val) return { ok: false, text: "Video, Shorts, playlist, or channel", cls: "" };
    try {
      const u = new URL(val);
      if (!/^https?:$/.test(u.protocol)) throw new Error("protocol");
      const host = u.hostname.toLowerCase();
      if (host.includes("youtube.com") || host.includes("youtu.be")) {
        if (u.pathname.includes("/shorts/")) return { ok: true, text: "YouTube Short", cls: "valid" };
        if (u.pathname === "/playlist") return { ok: true, text: "YouTube playlist", cls: "valid" };
        if (u.pathname.startsWith("/@") || u.pathname.startsWith("/channel/")) {
          return { ok: true, text: "YouTube channel", cls: "valid" };
        }
        return { ok: true, text: "YouTube video", cls: "valid" };
      }
      return { ok: true, text: "Supported web link", cls: "valid" };
    } catch (_) {
      return { ok: false, text: "Enter a valid http(s) URL", cls: "invalid" };
    }
  }

  function updateUrlState() {
    const res = classifyUrl($("url-input").value);
    const pill = $("url-status");
    pill.textContent = res.text;
    pill.className = "validation-pill " + res.cls;
    $("url-box").classList.toggle("error", res.cls === "invalid");
    return res.ok;
  }

  $("url-input").addEventListener("input", updateUrlState);
  $("url-input").addEventListener("keydown", (e) => {
    if (e.key === "Enter" && !state.busy) {
      e.preventDefault();
      startFetch();
    }
  });

  $("btn-paste").addEventListener("click", async () => {
    try {
      const text = await navigator.clipboard.readText();
      if (text) {
        $("url-input").value = text.trim();
        updateUrlState();
        $("url-input").focus();
      }
    } catch (_) {
      ipc("read_clipboard");
    }
  });

  $("btn-browse").addEventListener("click", () => ipc("pick_folder"));
  $("btn-open-default-dir").addEventListener("click", () => ipc("open_folder", { path: state.settings.save_path }));
  $("btn-open-bin").addEventListener("click", () => ipc("open_tools_folder"));
  $("btn-clear-history").addEventListener("click", () => ipc("clear_history"));
  $("btn-check-updates").addEventListener("click", () => ipc("check_updates"));

  function setProgressUI(percent, statusText, metricsText, metaText, mode) {
    const p = Math.max(0, Math.min(100, Number(percent) || 0));
    const offset = RING_CIRCUMFERENCE * (1 - p / 100);
    $("ring-fill").style.strokeDashoffset = String(offset);
    $("ring-fill").setAttribute("class", "ring-fill" + (mode ? " " + mode : ""));
    $("ring-label").textContent = Math.round(p) + "%";
    $("bar-fill").style.transform = `scaleX(${p / 100})`;
    $("bar-fill").className = "bar-fill" + (mode ? " " + mode : "");
    $("progress-role").setAttribute("aria-valuenow", String(Math.round(p)));
    if (statusText !== undefined) {
      $("transfer-status").textContent = statusText;
      $("transfer-status").className = "transfer-status" + (mode ? " " + mode : "");
    }
    if (metricsText !== undefined) $("transfer-metrics").textContent = metricsText;
    if (metaText !== undefined) $("transfer-meta").textContent = metaText;
  }

  function setBusy(busy) {
    state.busy = !!busy;
    $("btn-fetch").disabled = state.busy;
    $("btn-fetch-label").textContent = state.busy ? "Fetching..." : "Fetch";
    $("btn-cancel").hidden = !state.busy;
    $("btn-cancel").disabled = false;
    $("btn-cancel").textContent = "Cancel";
    $("engine-dot").classList.toggle("busy", state.busy);
    $("engine-state").textContent = state.busy ? "Downloading" : "Ready";
  }

  function startFetch(overrideUrl, overrideQuality) {
    const url = (overrideUrl !== undefined ? overrideUrl : $("url-input").value).trim();
    const check = classifyUrl(url);
    if (!check.ok) {
      $("url-box").classList.add("error");
      $("url-status").textContent = "Enter a valid URL to start";
      $("url-status").className = "validation-pill invalid";
      $("url-input").focus();
      return;
    }
    const quality = overrideQuality || qualityLB.getValue();
    state.lastUrl = url;
    state.logHasContent = false;
    state.logCount = 0;
    $("console-log").innerHTML = "";
    appendLog(`Starting fetch (${quality}) -> ${url}`, "dim");
    setBusy(true);
    setProgressUI(0, "Resolving streams...", "0%", url, "");
    ipc("start_download", { url, quality, save_path: state.settings.save_path });
  }

  $("btn-fetch").addEventListener("click", () => startFetch());
  $("btn-cancel").addEventListener("click", () => {
    $("btn-cancel").disabled = true;
    $("btn-cancel").textContent = "Stopping...";
    ipc("cancel_download");
  });

  // Settings handlers
  document.querySelectorAll("[data-theme-choice]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const mode = btn.dataset.themeChoice;
      state.settings.theme = mode;
      applyTheme(mode);
      ipc("update_setting", { key: "theme", value: mode });
    });
  });

  document.querySelectorAll("[data-setting]").forEach((sw) => {
    sw.addEventListener("click", () => {
      const key = sw.dataset.setting;
      const next = sw.getAttribute("aria-checked") !== "true";
      sw.setAttribute("aria-checked", String(next));
      state.settings[key] = next;
      ipc("update_setting", { key, value: next });
    });
  });

  // External links & modal
  document.querySelectorAll("[data-open-url]").forEach((btn) => {
    btn.addEventListener("click", () => ipc("open_url", { url: btn.dataset.openUrl }));
  });
  $("btn-support").addEventListener("click", () => $("support-modal").classList.add("open"));
  $("btn-close-support").addEventListener("click", () => $("support-modal").classList.remove("open"));
  $("support-modal").addEventListener("click", (e) => {
    if (e.target === $("support-modal")) $("support-modal").classList.remove("open");
  });

  function closeUpdateModal() {
    $("update-modal").classList.remove("open");
  }
  $("btn-close-update").addEventListener("click", closeUpdateModal);
  $("btn-later-update").addEventListener("click", closeUpdateModal);
  $("btn-install-update").addEventListener("click", () => {
    if (!state.pendingUpdate) return;
    $("btn-install-update").disabled = true;
    $("btn-later-update").disabled = true;
    $("btn-close-update").disabled = true;
    $("update-progress-wrap").hidden = false;
    $("update-bar-fill").style.transform = "scaleX(0)";
    $("update-progress-text").textContent = "Starting download...";
    ipc("apply_update", state.pendingUpdate);
  });

  // Keyboard shortcuts
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape") {
      if ($("support-modal").classList.contains("open")) {
        $("support-modal").classList.remove("open");
        return;
      }
      closeAllListboxes();
    }
    if ((e.ctrlKey || e.metaKey) && e.key === "`") {
      e.preventDefault();
      setConsoleOpen(!state.consoleOpen);
    } else if ((e.ctrlKey || e.metaKey) && ["1", "2", "3", "4"].includes(e.key)) {
      e.preventDefault();
      switchNav(["download", "history", "settings", "about"][Number(e.key) - 1]);
    }
  });

  // History render
  function renderHistory() {
    $("history-count").textContent = String(state.history.length);
    const container = $("history-container");
    if (!state.history.length) {
      container.innerHTML = `
        <div class="empty-state">
          <svg class="icon" viewBox="0 0 24 24" aria-hidden="true"><path d="M12 3v12m0 0l-4-4m4 4l4-4M4 17v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-2"/></svg>
          <h3>No downloads yet</h3>
          <p>Completed and failed transfers appear here with quick actions to open the folder or retry.</p>
        </div>`;
      return;
    }

    const list = document.createElement("div");
    list.className = "history-list";
    state.history.forEach((item) => {
      const row = document.createElement("div");
      row.className = "history-item";

      const main = document.createElement("div");
      main.className = "history-main";

      const title = document.createElement("div");
      title.className = "history-title";
      title.textContent = item.title || item.url || "Untitled";
      title.title = item.title || item.url || "";

      const meta = document.createElement("div");
      meta.className = "history-meta";

      const statusChip = document.createElement("span");
      const ok = item.status === "completed";
      const err = item.status === "failed" || item.status === "cancelled";
      statusChip.className = "chip" + (ok ? " done" : err ? " error" : "");
      statusChip.textContent = ok ? "Completed" : item.status === "cancelled" ? "Cancelled" : "Failed";

      const fmtChip = document.createElement("span");
      fmtChip.className = "chip";
      fmtChip.textContent = item.quality || "";

      const dateSpan = document.createElement("span");
      dateSpan.textContent = item.timestamp || "";

      meta.append(statusChip, fmtChip, dateSpan);
      main.append(title, meta);

      const actions = document.createElement("div");
      actions.className = "history-actions";

      if (err && item.url) {
        const retryBtn = document.createElement("button");
        retryBtn.className = "btn btn-secondary";
        retryBtn.style.minHeight = "28px";
        retryBtn.style.padding = "0 10px";
        retryBtn.textContent = "Retry";
        retryBtn.addEventListener("click", () => {
          switchNav("download");
          $("url-input").value = item.url;
          updateUrlState();
          startFetch(item.url, item.quality);
        });
        actions.appendChild(retryBtn);
      }

      if (item.save_path) {
        const openBtn = document.createElement("button");
        openBtn.className = "btn btn-secondary";
        openBtn.style.minHeight = "28px";
        openBtn.style.padding = "0 10px";
        openBtn.textContent = "Open folder";
        openBtn.addEventListener("click", () => ipc("open_folder", { path: item.save_path }));
        actions.appendChild(openBtn);
      }

      row.append(main, actions);
      list.appendChild(row);
    });

    container.innerHTML = "";
    container.appendChild(list);
  }

  // Rust -> JS dispatcher
  window.__ffDispatch = function (msg) {
    if (!msg || !msg.type) return;
    switch (msg.type) {
      case "init": {
        Object.assign(state.settings, msg.settings || {});
        state.history = Array.isArray(msg.history) ? msg.history : [];
        state.appVersion = msg.app_version || "5.0.4";
        state.ytdlpVersion = msg.ytdlp_version || "--";
        state.ffmpegVersion = msg.ffmpeg_version || "--";

        applyTheme(state.settings.theme);
        $("app-ver-label").textContent = "v" + state.appVersion;
        $("about-version-chip").textContent = "v" + state.appVersion;
        $("ytdlp-ver-sidebar").textContent = state.ytdlpVersion;
        $("ffmpeg-ver-sidebar").textContent = state.ffmpegVersion;
        $("about-ytdlp-ver").textContent = state.ytdlpVersion;
        $("about-ffmpeg-ver").textContent = state.ffmpegVersion;

        $("save-path-display").textContent = state.settings.save_path || "";
        $("save-path-display").title = state.settings.save_path || "";

        qualityLB.select(state.settings.default_quality || "1080p 60fps", false);
        defaultQualityLB.select(state.settings.default_quality || "1080p 60fps", false);
        connLB.select(String(state.settings.max_connections || "5"), false);

        document.querySelectorAll("[data-setting]").forEach((sw) => {
          sw.setAttribute("aria-checked", String(!!state.settings[sw.dataset.setting]));
        });

        $("engine-dot").classList.toggle("err", !msg.engine_ready);
        $("engine-state").textContent = msg.engine_ready ? "Ready" : "Tools missing";
        renderHistory();
        break;
      }
      case "engine_status": {
        $("engine-state").textContent = msg.label || "Ready";
        $("engine-dot").className = "status-dot" + (msg.state === "busy" ? " busy" : msg.state === "err" ? " err" : "");
        if (msg.ytdlp_version) {
          $("ytdlp-ver-sidebar").textContent = msg.ytdlp_version;
          $("about-ytdlp-ver").textContent = msg.ytdlp_version;
        }
        if (msg.ffmpeg_version) {
          $("ffmpeg-ver-sidebar").textContent = msg.ffmpeg_version;
          $("about-ffmpeg-ver").textContent = msg.ffmpeg_version;
        }
        break;
      }
      case "clipboard": {
        if (msg.text) {
          $("url-input").value = msg.text.trim();
          updateUrlState();
          $("url-input").focus();
        }
        break;
      }
      case "folder_selected": {
        if (msg.path) {
          state.settings.save_path = msg.path;
          $("save-path-display").textContent = msg.path;
          $("save-path-display").title = msg.path;
        }
        break;
      }
      case "log": {
        appendLog(msg.line || "", msg.level || "info");
        break;
      }
      case "progress": {
        setProgressUI(msg.percent, msg.status, msg.metrics, msg.meta, "");
        break;
      }
      case "download_done": {
        setBusy(false);
        setProgressUI(100, "Completed", "100%", msg.title || "Saved to disk", "done");
        if (Array.isArray(msg.history)) {
          state.history = msg.history;
          renderHistory();
        }
        showToast("Download completed", "success");
        break;
      }
      case "download_cancelled": {
        setBusy(false);
        setProgressUI(0, "Cancelled", "Idle", "Transfer stopped", "");
        if (Array.isArray(msg.history)) {
          state.history = msg.history;
          renderHistory();
        }
        showToast("Download cancelled", "info");
        break;
      }
      case "download_error": {
        setBusy(false);
        setProgressUI(0, "Failed", "Error", msg.message || "Download failed", "error");
        if (Array.isArray(msg.history)) {
          state.history = msg.history;
          renderHistory();
        }
        showToast(msg.message || "Download failed", "error");
        break;
      }
      case "history_updated": {
        state.history = Array.isArray(msg.history) ? msg.history : [];
        renderHistory();
        break;
      }
      case "update_state": {
        $("btn-check-updates").disabled = !!msg.busy;
        $("update-btn-label").textContent = msg.label || "Check updates";
        break;
      }
      case "update_available": {
        state.pendingUpdate = {
          version: msg.version || "",
          download_url: msg.download_url || ""
        };
        const mb = msg.size ? ` (${(msg.size / (1024 * 1024)).toFixed(1)} MB)` : "";
        $("update-title").textContent = `FortyFetch v${msg.version} available`;
        $("update-summary").textContent = `Ready to download and install${mb}. FortyFetch will restart automatically.`;
        $("update-notes").textContent = msg.notes || "Bug fixes and improvements.";
        $("update-progress-wrap").hidden = true;
        $("btn-install-update").disabled = false;
        $("btn-later-update").disabled = false;
        $("btn-close-update").disabled = false;
        $("update-modal").classList.add("open");
        break;
      }
      case "update_progress": {
        const pct = Math.max(0, Math.min(100, Number(msg.percent) || 0));
        $("update-bar-fill").style.transform = `scaleX(${pct / 100})`;
        const doneMb = ((msg.downloaded || 0) / (1024 * 1024)).toFixed(1);
        const totalMb = msg.total ? ((msg.total || 0) / (1024 * 1024)).toFixed(1) : "?";
        $("update-progress-text").textContent = `Downloading update: ${Math.round(pct)}% (${doneMb} / ${totalMb} MB)`;
        break;
      }
      case "update_error": {
        $("btn-install-update").disabled = false;
        $("btn-later-update").disabled = false;
        $("btn-close-update").disabled = false;
        $("update-progress-text").textContent = msg.message || "Update failed.";
        showToast(msg.message || "Update failed", "error");
        break;
      }
      case "toast": {
        showToast(msg.message || "", msg.kind || "info");
        break;
      }
      default:
        break;
    }
  };

  // Notify Rust that WebView is ready
  window.addEventListener("DOMContentLoaded", () => {
    renderHistory();
    ipc("ready");
  });
})();
