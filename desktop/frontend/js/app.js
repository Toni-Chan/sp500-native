/**
 * SP500 Native — Main Frontier Darkroom Frontend Controller
 */

import { api, hasTauri, listen } from "./tauri-api.js";
import { drawHistogram } from "./histogram.js";
import { LoupeController } from "./loupe.js";
import { renderContactSheet, shortState, stateTone } from "./contact.js";
import { renderFilmstrip, scrollSelectedThumbIntoView } from "./filmstrip.js";

const $ = (id) => document.getElementById(id);

const ui = {
  // Topbar
  version: $("app-version"),
  btnMockOpts: $("btn-mock-opts"),
  btnConnect: $("btn-connect"),
  btnConnectLabel: $("btn-connect-label"),
  connLed: $("conn-led"),
  btnSafety: $("btn-safety"),
  safetyBadgeText: $("safety-badge-text"),
  btnToggleSidebar: $("btn-toggle-sidebar"),
  btnToggleDrawer: $("btn-toggle-drawer"),
  btnShortcuts: $("btn-shortcuts"),

  // Popovers
  safetyPopover: $("safety-popover"),
  mockPopover: $("mock-popover"),
  chkStartApp: $("chk-start-app"),
  chkAllowHw: $("chk-allow-hw"),
  chkPrescanForce: $("chk-prescan-force"),
  selMockScenario: $("sel-mock-scenario"),
  rngMockFine: $("rng-mock-fine"),
  lblMockFine: $("lbl-mock-fine"),

  // Sidebar & Job Config
  workbench: document.querySelector(".workbench"),
  jobLockBadge: $("job-lock-badge"),
  inpRoll: $("inp-roll"),
  lblFilenamePreview: $("lbl-filename-preview"),
  inpFrames: $("inp-frames"),
  selCarrier: $("sel-carrier"),
  selResolution: $("sel-resolution"),
  rowJpegQuality: $("row-jpeg-quality"),
  rngJpegQuality: $("rng-jpeg-quality"),
  lblJpegQuality: $("lbl-jpeg-quality"),
  chkAlsoRaw: $("chk-also-raw"),
  chkEject: $("chk-eject"),
  inpOutDir: $("inp-out-dir"),
  btnBrowseOut: $("btn-browse-out"),
  btnOpenOut: $("btn-open-out"),
  selPrescanKind: $("sel-prescan-kind"),
  chkCarrierInit: $("chk-carrier-init"),
  inpAfcFull: $("inp-afc-full"),
  inpAfcHalf: $("inp-afc-half"),
  btnLoadPayload: $("btn-load-payload"),
  btnClearPayload: $("btn-clear-payload"),
  lblPayloadStatus: $("lbl-payload-status"),

  // Hardware Card
  hwCard: $("hw-summary-card"),
  hwStage: $("hw-stage"),
  hwCarrier: $("hw-carrier"),
  hwSerial: $("hw-serial"),
  hwFilm: $("hw-film"),
  btnWatch: $("btn-watch"),
  btnHwDetails: $("btn-hw-details"),

  // Sidebar Actions
  readinessHints: $("readiness-hints"),
  btnStartRoll: $("btn-start-roll"),
  btnStartRollLabel: $("btn-start-roll-label"),
  activeRollActions: $("active-roll-actions"),
  btnAcceptAll: $("btn-accept-all"),
  btnCancelRoll: $("btn-cancel-roll"),
  btnNewRoll: $("btn-new-roll"),

  // Stage & Toolbar
  btnBeforeAfter: $("btn-before-after"),
  btnSplitView: $("btn-split-view"),
  btnClipping: $("btn-clipping"),
  btnRotateCcw: $("btn-rotate-ccw"),
  btnRotateCw: $("btn-rotate-cw"),
  workerBanner: $("worker-banner"),
  workerBannerDot: $("worker-banner-dot"),
  workerBannerText: $("worker-banner-text"),
  workerBannerActions: $("worker-banner-actions"),
  emptyStage: $("empty-stage"),
  btnEmptyConnect: $("btn-empty-connect"),
  loupeView: $("loupe-view"),
  contactView: $("contact-view"),
  contactRange: $("contact-range"),
  contactPageLabel: $("contact-page-label"),
  btnPagePrev: $("btn-page-prev"),
  btnPageNext: $("btn-page-next"),
  contactGrid: $("contact-grid"),

  // Filmstrip
  filmstripOrder: $("filmstrip-order"),
  filmstripCounts: $("filmstrip-counts"),
  miniProgressBar: $("mini-progress-bar"),
  filmstripRail: $("filmstrip-rail"),

  // Inspector
  inspFrameNum: $("insp-frame-num"),
  inspFrameOf: $("insp-frame-of"),
  inspFrameState: $("insp-frame-state"),
  inspLockNotice: $("insp-lock-notice"),
  histCanvas: $("hist-canvas"),
  clipShadowPill: $("clip-shadow-pill"),
  clipHighlightPill: $("clip-highlight-pill"),
  gradingCard: $("grading-card"),
  keypadCard: $("keypad-card"),
  btnResetFrame: $("btn-reset-frame"),
  drR: $("dr-r"),
  drG: $("dr-g"),
  drB: $("dr-b"),
  btnCopyAdj: $("btn-copy-adj"),
  btnPasteAdj: $("btn-paste-adj"),
  btnApplyRemaining: $("btn-apply-remaining"),
  clipboardHint: $("clipboard-hint"),
  btnConfirmFrame: $("btn-confirm-frame"),

  // Bottom Drawer
  drawer: $("drawer"),
  drawerBar: $("drawer-bar"),
  btnDrawerChevron: $("btn-drawer-chevron"),
  statusLed: $("status-led"),
  statusText: $("status-text"),
  tabLogCount: $("tab-log-count"),
  tabOutCount: $("tab-out-count"),
  inpLogSearch: $("inp-log-search"),
  lblLogPath: $("lbl-log-path"),
  btnOpenLogDir: $("btn-open-log-dir"),
  logStream: $("log-stream"),
  hwUsbSpeed: $("hw-usb-speed"),
  handshakeList: $("handshake-list"),
  unitIdBody: $("unit-id-body"),
  outputsSummary: $("outputs-summary"),
  btnOutputsOpenDir: $("btn-outputs-open-dir"),
  outputsList: $("outputs-list"),

  // Shortcuts Modal
  shortcutsDialog: $("shortcuts-dialog"),
  btnCloseShortcuts: $("btn-close-shortcuts"),
};

const appState = {
  snap: null,
  selectedFrame: null,
  viewMode: "loupe", // "loupe" | "contact"
  contactPage: 0,
  clipboard: null,
  drawerOpen: false,
  drawerTab: "log",
  logFilter: "all",
  logSearch: "",
  lastLogTotal: -1,
  lastPhase: "idle",
  thumbCache: new Map(),   // frame -> { key, data }
  neutralCache: new Map(), // frame -> { film, data }
  displayedKey: "",
  renderEpoch: 0,
};

const loupe = new LoupeController({
  hostEl: $("loupe-canvas-host"),
  canvasEl: $("loupe-canvas"),
  splitHandleEl: $("split-handle"),
  beforeBadgeEl: $("before-badge"),
  statusPillEl: $("loupe-status-pill"),
  metaPillEl: $("loupe-meta-pill"),
});

/* ---------------- Helpers ---------------- */

function clampAdj(v) {
  return Math.max(-10, Math.min(10, Math.round(v)));
}

function formatSigned(v) {
  return v > 0 ? `+${v}` : String(v);
}

function getSelectedFrameDto() {
  if (!appState.snap || !appState.selectedFrame) return null;
  return appState.snap.frames.find((f) => f.frame === appState.selectedFrame) || null;
}

function isFrameEditable(f) {
  return Boolean(f && (f.state === "prescanned" || f.state === "adjusting"));
}

function localDateStamp() {
  const d = new Date();
  const y = d.getFullYear();
  const m = String(d.getMonth() + 1).padStart(2, "0");
  const day = String(d.getDate()).padStart(2, "0");
  return `${y}${m}${day}`;
}

function formatExt(fmt) {
  if (fmt === "Tiff16") return "tif";
  if (fmt === "Png") return "png";
  return "jpg";
}

function positionPopover(popoverEl, anchorEl) {
  const r = anchorEl.getBoundingClientRect();
  const w = popoverEl.offsetWidth || 336;
  const left = Math.max(8, Math.min(window.innerWidth - w - 8, r.left));
  popoverEl.style.top = `${Math.round(r.bottom + 6)}px`;
  popoverEl.style.left = `${Math.round(left)}px`;
}

function flashKeycap(keyDigit) {
  const btn = document.querySelector(`.keycap[data-key="${keyDigit}"]`);
  if (!btn) return;
  btn.classList.add("pressed");
  window.setTimeout(() => btn.classList.remove("pressed"), 140);
}

/* ---------------- Config Sync ---------------- */

let configPatchTimer = null;

function readConfigFromDom() {
  const cur = appState.snap?.config;
  if (!cur) return null;
  return {
    ...cur,
    backend: document.querySelector('[data-backend][aria-checked="true"]')?.dataset.backend || cur.backend,
    mock_scenario: ui.selMockScenario.value,
    mock_fine_ms: Number(ui.rngMockFine.value),
    start_app: ui.chkStartApp.checked,
    allow_hw: ui.chkAllowHw.checked,
    prescan_force: ui.chkPrescanForce.checked,
    carrier_init: ui.chkCarrierInit.checked,
    carrier: ui.selCarrier.value,
    film: document.querySelector('[data-film][aria-checked="true"]')?.dataset.film || cur.film,
    resolution: ui.selResolution.value,
    format: document.querySelector('[data-format][aria-checked="true"]')?.dataset.format || cur.format,
    prescan_kind: ui.selPrescanKind.value,
    jpeg_quality: Number(ui.rngJpegQuality.value),
    also_raw: ui.chkAlsoRaw.checked,
    roll: ui.inpRoll.value,
    frames: Math.max(1, Math.min(40, Number(ui.inpFrames.value) || 6)),
    eject_at_end: ui.chkEject.checked,
    out_dir: ui.inpOutDir.value,
    afc_feed_full: Number(ui.inpAfcFull.value) || 3810,
    afc_feed_half: Number(ui.inpAfcHalf.value) || 1940,
  };
}

function pushConfigUpdate(immediate = false) {
  if (!hasTauri()) return;
  const send = async () => {
    const cfg = readConfigFromDom();
    if (!cfg) return;
    try {
      const snap = await api.updateConfig(cfg);
      applySnapshot(snap);
    } catch (err) {
      console.error("update_config failed:", err);
    }
  };
  if (immediate) {
    clearTimeout(configPatchTimer);
    send();
  } else {
    clearTimeout(configPatchTimer);
    configPatchTimer = setTimeout(send, 120);
  }
}

function frameCacheKey(film, adj) {
  return `${film}:${adj.c},${adj.m},${adj.y},${adj.d}`;
}

/* ---------------- Frame Image Rendering ---------------- */

async function ensureFrameRendered(frame, force = false) {
  const snap = appState.snap;
  const f = snap?.frames.find((x) => x.frame === frame);
  if (!f || !f.has_image) return null;

  const film = snap.config.film;
  const key = frameCacheKey(film, f.adjust);
  const cached = appState.thumbCache.get(frame);
  if (!force && cached && cached.key === key) {
    return cached.data;
  }
  try {
    const graded = await api.renderFrame(frame, f.adjust, false);
    appState.thumbCache.set(frame, { key, data: graded });
    const cachedNeutral = appState.neutralCache.get(frame);
    if (!cachedNeutral || cachedNeutral.film !== film) {
      const neutral = await api.renderFrame(frame, null, true);
      appState.neutralCache.set(frame, { film, data: neutral });
    }
    return graded;
  } catch (err) {
    console.error("render_frame_buffer failed:", err);
    return null;
  }
}

async function refreshSelectedFrameDisplay(forceRender = false) {
  const snap = appState.snap;
  const f = getSelectedFrameDto();

  if (!f || !f.has_image) {
    appState.displayedKey = "";
    drawHistogram(ui.histCanvas, null, ui.clipShadowPill, ui.clipHighlightPill);
    return;
  }

  const key = `${f.frame}|${frameCacheKey(snap.config.film, f.adjust)}|${f.state}|${loupe.showBefore}`;
  if (!forceRender && appState.displayedKey === key && appState.thumbCache.get(f.frame)?.key === frameCacheKey(snap.config.film, f.adjust)) {
    return;
  }

  const epoch = ++appState.renderEpoch;
  const graded = await ensureFrameRendered(f.frame, forceRender);
  if (epoch !== appState.renderEpoch || !graded) return;
  const neutral = appState.neutralCache.get(f.frame)?.data || graded;

  appState.displayedKey = key;
  loupe.setFrameData({ graded, neutral, frameMeta: f });
  drawHistogram(ui.histCanvas, loupe.showBefore && !loupe.splitMode ? neutral : graded, ui.clipShadowPill, ui.clipHighlightPill);
  renderFilmstripView();
  if (appState.viewMode === "contact") {
    renderContactView();
  }
}

async function renderAllStaleThumbs() {
  const snap = appState.snap;
  if (!snap) return;
  const film = snap.config.film;
  let changed = false;
  for (const f of snap.frames) {
    if (!f.has_image) continue;
    const key = frameCacheKey(film, f.adjust);
    const cached = appState.thumbCache.get(f.frame);
    if (!cached || cached.key !== key) {
      await ensureFrameRendered(f.frame, true);
      changed = true;
    }
  }
  if (changed) {
    renderFilmstripView();
    if (appState.viewMode === "contact") renderContactView();
  }
}

/* ---------------- Grading & Adjustments ---------------- */

async function applyAdjustToSelected(nextAdj) {
  const snap = appState.snap;
  const f = getSelectedFrameDto();
  if (!snap || !isFrameEditable(f)) return;

  const clamped = {
    c: clampAdj(nextAdj.c),
    m: clampAdj(nextAdj.m),
    y: clampAdj(nextAdj.y),
    d: clampAdj(nextAdj.d),
  };

  // Optimistic local state update for instant 60fps UI feedback
  const frameNum = f.frame;
  const film = snap.config.film;
  const key = frameCacheKey(film, clamped);
  f.adjust = clamped;
  f.state = "adjusting";
  f.state_label = "adjusting";
  updateInspectorControls(f);

  try {
    const [metrics, graded] = await Promise.all([
      api.setFrameAdjust(frameNum, clamped),
      api.renderFrame(frameNum, clamped, false),
    ]);
    // Only apply if this adjustment is still the latest requested for this frame
    const latest = appState.snap?.frames.find((x) => x.frame === frameNum);
    if (!latest || frameCacheKey(appState.snap.config.film, latest.adjust) !== key) {
      return;
    }
    latest.metrics = metrics;
    appState.thumbCache.set(frameNum, { key, data: graded });

    if (appState.selectedFrame === frameNum) {
      appState.displayedKey = `${frameNum}|${key}|${latest.state}|${loupe.showBefore}`;
      updateDensityReadout(metrics);
      const neutral = appState.neutralCache.get(frameNum)?.data || graded;
      loupe.setFrameData({ graded, neutral, frameMeta: latest });
      drawHistogram(ui.histCanvas, loupe.showBefore && !loupe.splitMode ? neutral : graded, ui.clipShadowPill, ui.clipHighlightPill);
    }
    renderFilmstripView();
    if (appState.viewMode === "contact") renderContactView();
  } catch (err) {
    console.error("set_frame_adjust failed:", err);
  }
}

function bumpChannel(chan, delta) {
  const f = getSelectedFrameDto();
  if (!isFrameEditable(f)) return;
  const next = { ...f.adjust, [chan]: clampAdj(f.adjust[chan] + delta) };
  applyAdjustToSelected(next);
}

function resetChannel(chan) {
  const f = getSelectedFrameDto();
  if (!isFrameEditable(f)) return;
  const next = { ...f.adjust, [chan]: 0 };
  applyAdjustToSelected(next);
}

async function confirmFrameByNum(frameNum) {
  try {
    const res = await api.confirmFrame(frameNum);
    if (res.confirmed && res.next_frame) {
      selectFrame(res.next_frame);
    }
  } catch (err) {
    console.error("confirm_frame failed:", err);
  }
}

function selectFrame(frameNum, openLoupe = false) {
  if (!appState.snap) return;
  const target = appState.snap.frames.find((f) => f.frame === frameNum);
  if (!target) return;
  appState.selectedFrame = frameNum;

  // Keep 6-up page synced with selected frame
  const revIdx = appState.snap.frames.length - frameNum;
  appState.contactPage = Math.floor(revIdx / 6);

  if (openLoupe) {
    setViewMode("loupe");
  }
  updateInspectorPanel();
  renderFilmstripView();
  scrollSelectedThumbIntoView(ui.filmstripRail, frameNum);
  if (appState.viewMode === "contact") {
    renderContactView();
  }
  refreshSelectedFrameDisplay(false);
}

function stepSelection(direction) {
  // Reverse scan order: Left = higher frame #, Right = lower frame #
  if (!appState.snap || appState.snap.frames.length === 0) return;
  const n = appState.snap.frames.length;
  const cur = appState.selectedFrame || n;
  const next = direction === "left" ? Math.min(n, cur + 1) : Math.max(1, cur - 1);
  if (next !== cur) selectFrame(next);
}

/* ---------------- UI Rendering ---------------- */

function setViewMode(mode) {
  appState.viewMode = mode;
  document.querySelectorAll("[data-view]").forEach((b) => {
    b.setAttribute("aria-checked", String(b.dataset.view === mode));
  });
  updateViewportVisibility();
  if (mode === "contact") {
    renderContactView();
  } else {
    loupe.render();
  }
}

function updateViewportVisibility() {
  const hasFrames = Boolean(appState.snap && appState.snap.frames.length > 0 && appState.snap.prescanned_count > 0);
  ui.emptyStage.classList.toggle("hidden", hasFrames);
  ui.loupeView.classList.toggle("hidden", !hasFrames || appState.viewMode !== "loupe");
  ui.contactView.classList.toggle("hidden", !hasFrames || appState.viewMode !== "contact");
}

function renderFilmstripView() {
  if (!appState.snap) return;
  renderFilmstrip({
    railEl: ui.filmstripRail,
    orderEl: ui.filmstripOrder,
    countsEl: ui.filmstripCounts,
    progressBarEl: ui.miniProgressBar,
    snap: appState.snap,
    selectedFrame: appState.selectedFrame,
    thumbCache: appState.thumbCache,
    onSelect: (f) => selectFrame(f),
  });
}

function renderContactView() {
  if (!appState.snap) return;
  appState.contactPage = renderContactSheet({
    gridEl: ui.contactGrid,
    rangeEl: ui.contactRange,
    pageLabelEl: ui.contactPageLabel,
    prevBtn: ui.btnPagePrev,
    nextBtn: ui.btnPageNext,
    frames: appState.snap.frames,
    selectedFrame: appState.selectedFrame,
    waitingFor: appState.snap.waiting_for,
    page: appState.contactPage,
    thumbCache: appState.thumbCache,
    onSelect: (f) => selectFrame(f),
    onOpenLoupe: (f) => selectFrame(f, true),
    onConfirm: (f) => confirmFrameByNum(f),
  });
}

function updateBipolarTrack(chan, val) {
  const row = document.querySelector(`.cmyd-row[data-chan="${chan}"]`);
  if (!row) return;
  const track = row.querySelector(".bipolar-track");
  const fill = row.querySelector(".track-fill");
  const thumb = row.querySelector(".track-thumb");
  const valEl = row.querySelector(".chan-val");

  const pct = ((val + 10) / 20) * 100;
  thumb.style.left = `${pct}%`;
  if (val >= 0) {
    fill.style.left = "50%";
    fill.style.width = `${(val / 10) * 50}%`;
  } else {
    fill.style.left = `${pct}%`;
    fill.style.width = `${(-val / 10) * 50}%`;
  }
  track.setAttribute("aria-valuenow", String(val));
  valEl.textContent = formatSigned(val);
  valEl.classList.toggle("nonzero", val !== 0);
}

function updateDensityReadout(metrics) {
  if (!metrics) {
    ui.drR.textContent = "R +0.000";
    ui.drG.textContent = "G +0.000";
    ui.drB.textContent = "B +0.000";
    return;
  }
  const fmt = (n) => `${n >= 0 ? "+" : ""}${n.toFixed(3)}`;
  ui.drR.textContent = `R ${fmt(metrics.density_rgb[0])}`;
  ui.drG.textContent = `G ${fmt(metrics.density_rgb[1])}`;
  ui.drB.textContent = `B ${fmt(metrics.density_rgb[2])}`;
}

function updateInspectorControls(f) {
  const adj = f ? f.adjust : { c: 0, m: 0, y: 0, d: 0 };
  updateBipolarTrack("c", adj.c);
  updateBipolarTrack("m", adj.m);
  updateBipolarTrack("y", adj.y);
  updateBipolarTrack("d", adj.d);
  updateDensityReadout(f?.metrics);
}

function updateInspectorPanel() {
  const snap = appState.snap;
  const f = getSelectedFrameDto();
  const n = snap?.frames.length || 0;

  if (!f) {
    ui.inspFrameNum.textContent = "—";
    ui.inspFrameOf.textContent = "";
    ui.inspFrameState.className = "pill pill-muted";
    ui.inspFrameState.textContent = "Idle";
    ui.inspLockNotice.classList.add("hidden");
    ui.gradingCard.classList.add("disabled");
    ui.keypadCard.classList.add("disabled");
    ui.btnConfirmFrame.disabled = true;
    updateInspectorControls(null);
    return;
  }

  ui.inspFrameNum.textContent = `F${String(f.frame).padStart(2, "0")}`;
  ui.inspFrameOf.textContent = `of ${String(n).padStart(2, "0")}`;
  ui.inspFrameState.className = `pill pill-${stateTone(f.state)}`;
  ui.inspFrameState.textContent = shortState(f.state);

  const inAdjustPhase = snap.phase === "adjusting";
  const editable = inAdjustPhase && isFrameEditable(f);
  const locked = inAdjustPhase && !editable && f.state !== "pending";

  ui.inspLockNotice.classList.toggle("hidden", !locked);
  ui.gradingCard.classList.toggle("disabled", !editable);
  ui.keypadCard.classList.toggle("disabled", !editable);
  ui.btnConfirmFrame.disabled = !editable;
  ui.btnPasteAdj.disabled = !editable || !appState.clipboard;

  updateInspectorControls(f);
}

function updateStepper(snap) {
  const steps = document.querySelectorAll(".stepper .step");
  const idxMap = { connect: 0, prescan: 1, adjust: 2, done: 3 };
  let current = 0;
  if (snap.phase === "finished") current = 3;
  else if (snap.phase === "adjusting") current = 2;
  else if (snap.phase === "prescanning") current = 1;
  else if (snap.connected) current = 1;

  steps.forEach((el) => {
    const i = idxMap[el.dataset.step];
    el.classList.remove("active", "done");
    if (snap.phase === "finished") {
      el.classList.add("done");
    } else if (i < current) {
      el.classList.add("done");
    } else if (i === current) {
      el.classList.add("active");
    }
  });
}

function updateWorkerBanner(snap) {
  const b = ui.workerBanner;
  ui.workerBannerActions.innerHTML = "";
  b.classList.remove("scanning", "waiting", "error", "hidden");

  if (snap.carrier_link_error) {
    b.classList.add("error");
    ui.workerBannerDot.className = "led led-error led-pulse";
    ui.workerBannerText.textContent =
      "Carrier serial-link error (0x14b4): switch scanner off, re-seat film carrier until latched, then reconnect.";
    return;
  }

  if (snap.phase === "adjusting" && snap.waiting_for) {
    const wf = snap.waiting_for;
    b.classList.add("waiting");
    ui.workerBannerDot.className = "led led-warn led-pulse";
    ui.workerBannerText.textContent = `Scanner worker is waiting for Frame F${String(wf).padStart(2, "0")} — confirm to resume fine scan.`;
    const jumpBtn = document.createElement("button");
    jumpBtn.type = "button";
    jumpBtn.className = "btn btn-subtle btn-xs";
    jumpBtn.textContent = `Jump to F${String(wf).padStart(2, "0")} (W)`;
    jumpBtn.addEventListener("click", () => selectFrame(wf));
    const confBtn = document.createElement("button");
    confBtn.type = "button";
    confBtn.className = "btn btn-primary btn-xs";
    confBtn.textContent = `Confirm F${String(wf).padStart(2, "0")} ↵`;
    confBtn.addEventListener("click", () => confirmFrameByNum(wf));
    ui.workerBannerActions.append(jumpBtn, confBtn);
    return;
  }

  if (snap.phase === "adjusting" && snap.scanning) {
    b.classList.add("scanning");
    ui.workerBannerDot.className = "led led-ok led-pulse";
    ui.workerBannerText.textContent = `Fine scanning Frame F${String(snap.scanning).padStart(2, "0")} in background while you grade remaining frames…`;
    return;
  }

  if (snap.phase === "prescanning") {
    b.classList.add("scanning");
    ui.workerBannerDot.className = "led led-ok led-pulse";
    ui.workerBannerText.textContent = `Phase 1: Prescanning roll forward (${snap.prescanned_count}/${snap.config.frames} frames)…`;
    return;
  }

  b.classList.add("hidden");
}

function updateHardwareTelemetry(snap) {
  ui.hwStage.textContent = snap.stage || "Unknown";
  ui.hwCard.classList.toggle("fault", snap.carrier_link_error);

  if (snap.carrier_link_error) {
    ui.hwCarrier.textContent = "Link Error (0x14b4)";
    ui.hwCarrier.style.color = "#fca5a5";
  } else if (snap.carrier?.ready) {
    ui.hwCarrier.textContent = snap.carrier.kind_name;
    ui.hwCarrier.style.color = "var(--accent-emerald)";
  } else if (snap.carrier && !snap.carrier.all_zero) {
    ui.hwCarrier.textContent = "Not ready";
    ui.hwCarrier.style.color = "#fbbf24";
  } else {
    ui.hwCarrier.textContent = "Not reported";
    ui.hwCarrier.style.color = "";
  }

  ui.hwSerial.textContent = snap.unit_id ? String(snap.unit_id.serial) : "—";
  ui.hwFilm.textContent = snap.film_detected || "—";
  ui.btnWatch.disabled = !snap.connected || snap.busy;

  // Drawer Hardware Tab
  ui.hwUsbSpeed.textContent = snap.usb_speed || "";
  if (snap.handshake_steps.length === 0) {
    ui.handshakeList.innerHTML = `<div class="empty-mini">Connect to run S3–S6 protocol handshake.</div>`;
  } else {
    ui.handshakeList.innerHTML = "";
    for (const st of snap.handshake_steps) {
      const row = document.createElement("div");
      row.className = "hs-item";
      const idEl = document.createElement("span");
      idEl.className = "mono";
      idEl.style.fontWeight = "700";
      idEl.textContent = st.id;
      const outEl = document.createElement("span");
      const tone = st.outcome === "OK" ? "emerald" : st.outcome === "FAILED" ? "crimson" : st.outcome === "PARTIAL" ? "amber" : "muted";
      outEl.className = `pill pill-${tone}`;
      outEl.textContent = st.outcome;
      const titleEl = document.createElement("span");
      titleEl.textContent = st.title;
      titleEl.title = st.detail || st.confidence;
      row.append(idEl, outEl, titleEl);
      ui.handshakeList.appendChild(row);
    }
  }

  // Unit ID + Carrier + Watch lines
  ui.unitIdBody.innerHTML = "";
  if (snap.unit_id) {
    const u = snap.unit_id;
    const grid = document.createElement("div");
    grid.className = "unit-kv-grid mono";
    const pairs = [
      ["Serial", `${u.serial} (${u.serial_hex})`],
      ["Ship Date", u.ship_date],
      ["Opt Mag", `${u.opt_mag.toFixed(3)}×`],
      ["LED R/G/B/IR", u.led_cur.slice(0, 4).join(" / ")],
      ["GrayPix", u.gray_pix_counts.join(" / ")],
      ["Profiles", `${u.has_nega_ffpf ? "Nega ✓" : "Nega —"} • ${u.has_posi_ffpf ? "Posi ✓" : "Posi —"}`],
      ["Error Log", `${u.error_count} entries`],
      ["Op Time", u.scan_ope_time.join(", ")],
      ["Set Date", u.set_date],
    ];
    for (const [k, v] of pairs) {
      const cell = document.createElement("div");
      cell.className = "unit-kv";
      const sm = document.createElement("small");
      sm.textContent = k;
      const sp = document.createElement("span");
      sp.textContent = v;
      cell.append(sm, sp);
      grid.appendChild(cell);
    }
    ui.unitIdBody.appendChild(grid);
  } else {
    const msg = document.createElement("div");
    msg.className = "empty-mini";
    msg.textContent = "Unit ID calibration (Luke_U_idfile.bin) decodes automatically during INITIALIZE (0x3128).";
    ui.unitIdBody.appendChild(msg);
  }

  if (snap.watch_lines.length > 0) {
    const pre = document.createElement("div");
    pre.className = "log-stream mono";
    pre.style.maxHeight = "90px";
    pre.style.marginTop = "6px";
    for (const l of snap.watch_lines) {
      const d = document.createElement("div");
      d.className = "log-line log-note";
      d.textContent = l;
      pre.appendChild(d);
    }
    ui.unitIdBody.appendChild(pre);
  }
}

function updateOutputsTab(snap) {
  const files = snap.saved_files || [];
  const mainCount = files.filter((f) => f.kind === "image" || f.kind === "bin").length;
  ui.tabOutCount.textContent = String(files.length);
  ui.outputsSummary.textContent =
    files.length > 0
      ? `${mainCount} frame image(s), ${files.length} total file(s) written to ${snap.config.out_dir}`
      : "No files written yet.";

  ui.outputsList.innerHTML = "";
  for (const f of [...files].reverse()) {
    const row = document.createElement("div");
    row.className = "out-row";
    const fn = document.createElement("span");
    fn.textContent = `F${String(f.frame).padStart(2, "0")}`;
    const badge = document.createElement("span");
    const tone = f.kind === "image" ? "emerald" : f.kind === "raw" ? "sky" : f.kind === "bin" ? "amber" : "muted";
    badge.className = `pill pill-${tone}`;
    badge.textContent = f.kind;
    const name = document.createElement("span");
    name.textContent = f.name;
    name.title = f.path;
    row.append(fn, badge, name);
    ui.outputsList.appendChild(row);
  }
}

async function refreshLogs() {
  if (!hasTauri()) return;
  try {
    const batch = await api.getLogs(500);
    ui.tabLogCount.textContent = String(batch.total);
    ui.lblLogPath.textContent = batch.path || "";
    const q = appState.logSearch.trim().toLowerCase();
    const filter = appState.logFilter;

    const atBottom =
      ui.logStream.scrollHeight - ui.logStream.scrollTop - ui.logStream.clientHeight < 28;

    ui.logStream.innerHTML = "";
    const frag = document.createDocumentFragment();
    for (const line of batch.lines) {
      const isNote = line.includes("\tNOTE\t");
      const isErr = line.includes("\tERR\t");
      const isDecode = line.includes("\tDECODE\t");
      const isHex = line.includes("\tOUT\t") || line.includes("\tIN\t");

      if (filter === "notes" && !(isNote || isErr)) continue;
      if (filter === "decode" && !isDecode) continue;
      if (filter === "hex" && !isHex) continue;
      if (q && !line.toLowerCase().includes(q)) continue;

      const div = document.createElement("div");
      div.className = "log-line";
      if (isErr) div.classList.add("log-err");
      else if (isDecode) div.classList.add("log-decode");
      else if (isNote) div.classList.add("log-note");
      div.textContent = line.length > 260 ? `${line.slice(0, 260)}…` : line;
      frag.appendChild(div);
    }
    ui.logStream.appendChild(frag);
    if (atBottom) ui.logStream.scrollTop = ui.logStream.scrollHeight;
  } catch (err) {
    console.error("get_logs failed:", err);
  }
}

/* ---------------- Master Snapshot Application ---------------- */

function syncFormFromConfig(cfg, lockedJob, busy) {
  // Backend & safety
  document.querySelectorAll("[data-backend]").forEach((b) => {
    b.setAttribute("aria-checked", String(b.dataset.backend === cfg.backend));
    b.disabled = busy;
  });
  ui.btnMockOpts.classList.toggle("hidden", cfg.backend !== "mock");
  ui.btnMockOpts.disabled = busy;

  ui.selMockScenario.value = cfg.mock_scenario;
  ui.selMockScenario.disabled = busy;
  ui.rngMockFine.value = String(cfg.mock_fine_ms);
  ui.rngMockFine.disabled = busy;
  ui.lblMockFine.textContent = `${cfg.mock_fine_ms} ms`;

  ui.chkStartApp.checked = cfg.start_app;
  ui.chkAllowHw.checked = cfg.allow_hw;
  ui.chkPrescanForce.checked = cfg.prescan_force;
  ui.chkStartApp.disabled = busy;
  ui.chkAllowHw.disabled = busy;
  ui.chkPrescanForce.disabled = busy;

  // Safety badge status
  ui.btnSafety.classList.remove("armed", "danger");
  if (cfg.prescan_force) {
    ui.btnSafety.classList.add("danger");
    ui.safetyBadgeText.textContent = "Force Armed";
  } else if (cfg.allow_hw || cfg.start_app) {
    ui.btnSafety.classList.add("armed");
    ui.safetyBadgeText.textContent = cfg.allow_hw ? "HW Armed" : "Boot Armed";
  } else {
    ui.safetyBadgeText.textContent = "Read-Only";
  }

  // Job fields (avoid clobbering active text input while user types)
  ui.jobLockBadge.classList.toggle("hidden", !lockedJob);
  if (document.activeElement !== ui.inpRoll) ui.inpRoll.value = cfg.roll;
  ui.inpRoll.disabled = lockedJob;
  if (document.activeElement !== ui.inpFrames) ui.inpFrames.value = String(cfg.frames);
  ui.inpFrames.disabled = lockedJob;
  document.querySelectorAll("[data-frames]").forEach((c) => {
    c.disabled = lockedJob;
    c.classList.toggle("active", Number(c.dataset.frames) === cfg.frames);
  });

  document.querySelectorAll("[data-film]").forEach((b) => {
    b.setAttribute("aria-checked", String(b.dataset.film === cfg.film));
    b.disabled = lockedJob;
  });
  ui.selCarrier.value = cfg.carrier;
  ui.selCarrier.disabled = lockedJob;
  ui.selResolution.value = cfg.resolution;
  ui.selResolution.disabled = lockedJob;

  document.querySelectorAll("[data-format]").forEach((b) => {
    b.setAttribute("aria-checked", String(b.dataset.format === cfg.format));
    b.disabled = lockedJob;
  });
  ui.rowJpegQuality.classList.toggle("hidden", cfg.format !== "Jpeg");
  ui.rngJpegQuality.value = String(cfg.jpeg_quality);
  ui.rngJpegQuality.disabled = lockedJob;
  ui.lblJpegQuality.textContent = `${cfg.jpeg_quality}%`;

  ui.chkAlsoRaw.checked = cfg.also_raw;
  ui.chkAlsoRaw.disabled = lockedJob;
  ui.chkEject.checked = cfg.eject_at_end;
  ui.chkEject.disabled = lockedJob;
  if (document.activeElement !== ui.inpOutDir) ui.inpOutDir.value = cfg.out_dir;
  ui.inpOutDir.disabled = lockedJob;
  ui.btnBrowseOut.disabled = lockedJob;

  ui.selPrescanKind.value = cfg.prescan_kind;
  ui.selPrescanKind.disabled = lockedJob;
  ui.chkCarrierInit.checked = cfg.carrier_init;
  ui.chkCarrierInit.disabled = busy;
  ui.inpAfcFull.value = String(cfg.afc_feed_full);
  ui.inpAfcFull.disabled = lockedJob;
  ui.inpAfcHalf.value = String(cfg.afc_feed_half);
  ui.inpAfcHalf.disabled = lockedJob;

  ui.btnLoadPayload.disabled = lockedJob;
  ui.btnClearPayload.classList.toggle("hidden", !cfg.payload_file);
  ui.lblPayloadStatus.textContent = cfg.payload_file
    ? `${cfg.payload_count} EC override(s) loaded`
    : "Using clean-room defaults";

  const cleanRoll = (cfg.roll || "roll").replace(/[^a-zA-Z0-9_-]/g, "_") || "roll";
  const rawPart = cfg.also_raw ? " + _raw.tif" : "";
  ui.lblFilenamePreview.textContent = `${cleanRoll}_${localDateStamp()}_F01.${formatExt(cfg.format)}${rawPart} + .json`;
}

function applySnapshot(snap) {
  const prevPhase = appState.lastPhase;
  const prevFilm = appState.snap?.config.film;
  appState.snap = snap;
  appState.lastPhase = snap.phase;

  // Clear cached images if film type changed or roll reset
  if (snap.frames.length === 0 || (prevFilm && prevFilm !== snap.config.film)) {
    appState.thumbCache.clear();
    appState.neutralCache.clear();
  }

  ui.version.textContent = `v${snap.version}`;

  const lockedJob = snap.busy || snap.phase === "adjusting";
  syncFormFromConfig(snap.config, lockedJob, snap.busy);

  // Connect button & LED
  ui.btnConnect.disabled = snap.busy;
  if (snap.busy && !snap.connected) {
    ui.connLed.className = "led led-info led-pulse";
    ui.btnConnectLabel.textContent = "Connecting…";
  } else if (snap.connected) {
    ui.connLed.className = snap.carrier_link_error ? "led led-error led-pulse" : "led led-ok";
    ui.btnConnectLabel.textContent = snap.busy ? "Connected" : "Disconnect";
  } else if (snap.stage === "Loader") {
    ui.connLed.className = "led led-warn";
    ui.btnConnectLabel.textContent = "Reconnect";
  } else {
    ui.connLed.className = "led led-off";
    ui.btnConnectLabel.textContent = "Connect";
  }

  // Empty welcome button copy
  ui.btnEmptyConnect.textContent =
    snap.connected
      ? "Start Prescan Roll"
      : snap.config.backend === "mock"
        ? "Connect Simulated Scanner"
        : "Connect SP500 (WinUSB)";
  ui.btnEmptyConnect.disabled = snap.busy;

  // Primary CTA & Readiness checklist
  const canStart =
    snap.connected &&
    !snap.busy &&
    snap.phase !== "adjusting" &&
    (snap.config.backend === "mock" || snap.config.allow_hw) &&
    !snap.carrier_link_error;

  ui.btnStartRoll.disabled = !canStart;
  ui.btnStartRoll.classList.toggle("hidden", snap.phase === "prescanning" || snap.phase === "adjusting");
  ui.btnStartRollLabel.textContent =
    snap.phase === "finished"
      ? `Scan Another Roll (${snap.config.frames} frames)`
      : `Prescan Roll (${snap.config.frames} frames)`;

  ui.activeRollActions.classList.toggle("hidden", !(snap.busy || snap.phase === "adjusting"));
  ui.btnAcceptAll.classList.toggle("hidden", snap.phase !== "adjusting");
  ui.btnCancelRoll.classList.toggle("hidden", !snap.busy);
  ui.btnNewRoll.classList.toggle("hidden", snap.phase !== "finished" || snap.busy);

  // Readiness pills
  ui.readinessHints.innerHTML = "";
  if (snap.phase === "idle" || snap.phase === "finished") {
    const addHint = (text, tone) => {
      const p = document.createElement("span");
      p.className = `pill pill-${tone}`;
      p.textContent = text;
      ui.readinessHints.appendChild(p);
    };
    addHint(snap.connected ? "✓ Connected" : "○ Connect first", snap.connected ? "emerald" : "muted");
    if (snap.config.backend === "usb") {
      addHint(snap.config.allow_hw ? "✓ HW Armed" : "○ Arm HW commands", snap.config.allow_hw ? "amber" : "muted");
    } else {
      addHint("Mock Safe Mode", "sky");
    }
  }

  // Bottom status bar
  ui.statusText.textContent = snap.status;
  ui.statusLed.className = `led led-${snap.status_kind === "ok" ? "ok" : snap.status_kind === "warn" ? "warn" : snap.status_kind === "error" ? "error" : "info"}${snap.busy ? " led-pulse" : ""}`;

  updateStepper(snap);
  updateWorkerBanner(snap);
  updateHardwareTelemetry(snap);
  updateOutputsTab(snap);

  // Smart frame selection on phase transitions
  if (snap.frames.length === 0) {
    appState.selectedFrame = null;
  } else if (prevPhase !== "adjusting" && snap.phase === "adjusting") {
    // Pick highest unconfirmed frame (handles both normal roll and SP500_GUI_AUTOSCAN)
    const firstEditable = [...snap.frames].reverse().find((f) => isFrameEditable(f));
    appState.selectedFrame = firstEditable ? firstEditable.frame : snap.frames.length;
  } else if (!appState.selectedFrame || appState.selectedFrame > snap.frames.length) {
    const latestReady = [...snap.frames].reverse().find((f) => f.has_image);
    appState.selectedFrame = latestReady ? latestReady.frame : snap.frames.length;
  }

  updateViewportVisibility();
  updateInspectorPanel();
  renderFilmstripView();
  if (appState.viewMode === "contact") renderContactView();

  // Render any newly available or stale prescans
  const film = snap.config.film;
  const hasStale = snap.frames.some((f) => {
    if (!f.has_image) return false;
    const c = appState.thumbCache.get(f.frame);
    return !c || c.key !== frameCacheKey(film, f.adjust);
  });
  if (hasStale) {
    renderAllStaleThumbs().then(() => refreshSelectedFrameDisplay(false));
  } else {
    refreshSelectedFrameDisplay(false);
  }

  // Refresh log drawer if log grew
  ui.tabLogCount.textContent = String(snap.log_total);
  if (snap.log_total !== appState.lastLogTotal) {
    appState.lastLogTotal = snap.log_total;
    if (appState.drawerOpen && appState.drawerTab === "log") {
      refreshLogs();
    }
  }
}

/* ---------------- Event Binding ---------------- */

function setDrawerOpen(open, tab = null) {
  appState.drawerOpen = open;
  ui.drawer.classList.toggle("collapsed", !open);
  ui.btnToggleDrawer.classList.toggle("active", open);
  if (tab) switchDrawerTab(tab);
  if (open && appState.drawerTab === "log") refreshLogs();
  window.setTimeout(() => loupe.render(), 170);
}

function switchDrawerTab(tab) {
  appState.drawerTab = tab;
  document.querySelectorAll(".drawer-tab").forEach((b) => {
    b.setAttribute("aria-selected", String(b.dataset.tab === tab));
  });
  document.querySelectorAll(".drawer-pane").forEach((p) => {
    p.classList.toggle("active", p.dataset.pane === tab);
  });
  if (tab === "log" && appState.drawerOpen) refreshLogs();
}

function bindBipolarSliders() {
  document.querySelectorAll(".bipolar-track").forEach((track) => {
    const chan = track.dataset.track;
    let dragging = false;

    const valueFromPointer = (clientX) => {
      const r = track.getBoundingClientRect();
      const t = Math.max(0, Math.min(1, (clientX - r.left) / Math.max(1, r.width)));
      return clampAdj(t * 20 - 10);
    };

    track.addEventListener("pointerdown", (e) => {
      dragging = true;
      track.setPointerCapture(e.pointerId);
      const f = getSelectedFrameDto();
      if (!isFrameEditable(f)) return;
      const v = valueFromPointer(e.clientX);
      if (v !== f.adjust[chan]) applyAdjustToSelected({ ...f.adjust, [chan]: v });
    });
    track.addEventListener("pointermove", (e) => {
      if (!dragging) return;
      const f = getSelectedFrameDto();
      if (!isFrameEditable(f)) return;
      const v = valueFromPointer(e.clientX);
      if (v !== f.adjust[chan]) applyAdjustToSelected({ ...f.adjust, [chan]: v });
    });
    track.addEventListener("pointerup", () => {
      dragging = false;
    });
    track.addEventListener("dblclick", () => resetChannel(chan));
    track.addEventListener("wheel", (e) => {
      e.preventDefault();
      bumpChannel(chan, e.deltaY < 0 ? 1 : -1);
    }, { passive: false });
    track.addEventListener("keydown", (e) => {
      if (e.key === "ArrowRight" || e.key === "ArrowUp") {
        e.preventDefault();
        bumpChannel(chan, 1);
      } else if (e.key === "ArrowLeft" || e.key === "ArrowDown") {
        e.preventDefault();
        bumpChannel(chan, -1);
      } else if (e.key === "0" || e.key === "Home") {
        e.preventDefault();
        resetChannel(chan);
      }
    });
  });

  // Stepper buttons & Keypad buttons
  document.querySelectorAll("[data-bump]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const [chan, delta] = btn.dataset.bump.split(",");
      bumpChannel(chan, Number(delta));
    });
  });
  document.querySelectorAll("[data-reset-chan]").forEach((btn) => {
    btn.addEventListener("click", () => resetChannel(btn.dataset.resetChan));
  });
}

function bindEvents() {
  // Position native popovers cleanly under their buttons
  ui.safetyPopover.addEventListener("toggle", (e) => {
    if (e.newState === "open") positionPopover(ui.safetyPopover, ui.btnSafety);
  });
  ui.mockPopover.addEventListener("toggle", (e) => {
    if (e.newState === "open") positionPopover(ui.mockPopover, ui.btnMockOpts);
  });

  // Backend toggle
  document.querySelectorAll("[data-backend]").forEach((btn) => {
    btn.addEventListener("click", () => {
      document.querySelectorAll("[data-backend]").forEach((b) =>
        b.setAttribute("aria-checked", String(b === btn))
      );
      pushConfigUpdate(true);
    });
  });

  // Film & Format segmented toggles
  document.querySelectorAll("[data-film]").forEach((btn) => {
    btn.addEventListener("click", () => {
      document.querySelectorAll("[data-film]").forEach((b) =>
        b.setAttribute("aria-checked", String(b === btn))
      );
      pushConfigUpdate(true);
    });
  });
  document.querySelectorAll("[data-format]").forEach((btn) => {
    btn.addEventListener("click", () => {
      document.querySelectorAll("[data-format]").forEach((b) =>
        b.setAttribute("aria-checked", String(b === btn))
      );
      pushConfigUpdate(true);
    });
  });

  // Quick frame count presets
  document.querySelectorAll("[data-frames]").forEach((chip) => {
    chip.addEventListener("click", () => {
      ui.inpFrames.value = chip.dataset.frames;
      pushConfigUpdate(true);
    });
  });

  // Form change bindings
  [
    ui.chkStartApp,
    ui.chkAllowHw,
    ui.chkPrescanForce,
    ui.selMockScenario,
    ui.selCarrier,
    ui.selResolution,
    ui.chkAlsoRaw,
    ui.chkEject,
    ui.selPrescanKind,
    ui.chkCarrierInit,
  ].forEach((el) => el.addEventListener("change", () => pushConfigUpdate(true)));

  [ui.inpRoll, ui.inpFrames, ui.inpOutDir, ui.inpAfcFull, ui.inpAfcHalf].forEach((el) =>
    el.addEventListener("input", () => pushConfigUpdate(false))
  );
  ui.rngJpegQuality.addEventListener("input", () => {
    ui.lblJpegQuality.textContent = `${ui.rngJpegQuality.value}%`;
    pushConfigUpdate(false);
  });
  ui.rngMockFine.addEventListener("input", () => {
    ui.lblMockFine.textContent = `${ui.rngMockFine.value} ms`;
    pushConfigUpdate(false);
  });

  // Connect / Disconnect
  ui.btnConnect.addEventListener("click", async () => {
    if (!appState.snap) return;
    if (appState.snap.connected) {
      const snap = await api.disconnect();
      applySnapshot(snap);
    } else {
      await api.connect();
    }
  });
  ui.btnEmptyConnect.addEventListener("click", async () => {
    if (!appState.snap) return;
    if (appState.snap.connected) {
      await api.startRoll();
    } else {
      await api.connect();
    }
  });

  // Roll Actions
  ui.btnStartRoll.addEventListener("click", () => api.startRoll());
  ui.btnAcceptAll.addEventListener("click", () => api.confirmAllRemaining());
  ui.btnCancelRoll.addEventListener("click", () => api.cancelRoll());
  ui.btnNewRoll.addEventListener("click", async () => {
    const snap = await api.resetRoll();
    applySnapshot(snap);
  });

  // Folder / Payload / Watch
  ui.btnBrowseOut.addEventListener("click", () => api.pickOutputFolder());
  ui.btnOpenOut.addEventListener("click", () => {
    if (appState.snap) api.openFolder(appState.snap.config.out_dir);
  });
  ui.btnOutputsOpenDir.addEventListener("click", () => {
    if (appState.snap) api.openFolder(appState.snap.config.out_dir);
  });
  ui.btnOpenLogDir.addEventListener("click", () => {
    if (appState.snap?.log_path) api.openFolder(appState.snap.log_path);
  });
  ui.btnLoadPayload.addEventListener("click", async () => {
    try {
      const snap = await api.pickPayloadFile();
      if (snap) applySnapshot(snap);
    } catch (err) {
      ui.statusText.textContent = `Payload load error: ${err}`;
    }
  });
  ui.btnClearPayload.addEventListener("click", async () => {
    const snap = await api.clearPayloadFile();
    applySnapshot(snap);
  });
  ui.btnWatch.addEventListener("click", () => {
    setDrawerOpen(true, "hardware");
    api.watchScanner(5000);
  });
  ui.btnHwDetails.addEventListener("click", () => setDrawerOpen(true, "hardware"));

  // Sidebar & Drawer Toggles
  ui.btnToggleSidebar.addEventListener("click", () => {
    const collapsed = ui.workbench.classList.toggle("sidebar-collapsed");
    ui.btnToggleSidebar.classList.toggle("active", !collapsed);
    window.setTimeout(() => loupe.render(), 40);
  });
  ui.btnToggleDrawer.addEventListener("click", () => setDrawerOpen(!appState.drawerOpen));
  ui.btnDrawerChevron.addEventListener("click", (e) => {
    e.stopPropagation();
    setDrawerOpen(!appState.drawerOpen);
  });
  ui.drawerBar.addEventListener("click", (e) => {
    if (e.target.closest(".drawer-tab")) return;
    setDrawerOpen(!appState.drawerOpen);
  });
  document.querySelectorAll(".drawer-tab").forEach((tabBtn) => {
    tabBtn.addEventListener("click", (e) => {
      e.stopPropagation();
      const target = tabBtn.dataset.tab;
      if (appState.drawerOpen && appState.drawerTab === target) {
        setDrawerOpen(false);
      } else {
        setDrawerOpen(true, target);
      }
    });
  });

  // Log filters
  document.querySelectorAll("#grp-log-filter .seg-btn").forEach((b) => {
    b.addEventListener("click", () => {
      document.querySelectorAll("#grp-log-filter .seg-btn").forEach((x) =>
        x.setAttribute("aria-checked", String(x === b))
      );
      appState.logFilter = b.dataset.filter;
      refreshLogs();
    });
  });
  ui.inpLogSearch.addEventListener("input", () => {
    appState.logSearch = ui.inpLogSearch.value;
    refreshLogs();
  });

  // Stage Toolbar Controls
  document.querySelectorAll("[data-view]").forEach((btn) => {
    btn.addEventListener("click", () => setViewMode(btn.dataset.view));
  });
  ui.btnBeforeAfter.addEventListener("click", () => {
    loupe.showBefore = !loupe.showBefore;
    if (loupe.showBefore) {
      loupe.splitMode = false;
      ui.btnSplitView.classList.remove("active");
    }
    ui.btnBeforeAfter.classList.toggle("active", loupe.showBefore);
    refreshSelectedFrameDisplay(false);
  });
  ui.btnSplitView.addEventListener("click", () => {
    loupe.splitMode = !loupe.splitMode;
    if (loupe.splitMode) {
      loupe.showBefore = false;
      ui.btnBeforeAfter.classList.remove("active");
    }
    ui.btnSplitView.classList.toggle("active", loupe.splitMode);
    loupe.render();
  });
  ui.btnClipping.addEventListener("click", () => {
    loupe.showClipping = !loupe.showClipping;
    ui.btnClipping.classList.toggle("active", loupe.showClipping);
    loupe.render();
  });
  document.querySelectorAll("[data-zoom]").forEach((btn) => {
    btn.addEventListener("click", () => {
      document.querySelectorAll("[data-zoom]").forEach((b) =>
        b.setAttribute("aria-checked", String(b === btn))
      );
      loupe.setZoom(btn.dataset.zoom === "fit" ? "fit" : Number(btn.dataset.zoom));
    });
  });
  ui.btnRotateCcw.addEventListener("click", () => loupe.rotate(-90));
  ui.btnRotateCw.addEventListener("click", () => loupe.rotate(90));

  document.querySelectorAll("[data-surround]").forEach((btn) => {
    btn.addEventListener("click", () => {
      document.querySelectorAll("[data-surround]").forEach((b) => b.classList.toggle("active", b === btn));
      document.body.dataset.surround = btn.dataset.surround;
    });
  });

  // Contact sheet paging
  ui.btnPagePrev.addEventListener("click", () => {
    appState.contactPage = Math.max(0, appState.contactPage - 1);
    renderContactView();
  });
  ui.btnPageNext.addEventListener("click", () => {
    appState.contactPage += 1;
    renderContactView();
  });

  // Inspector actions
  ui.btnResetFrame.addEventListener("click", () => {
    applyAdjustToSelected({ c: 0, m: 0, y: 0, d: 0 });
  });
  ui.btnCopyAdj.addEventListener("click", () => {
    const f = getSelectedFrameDto();
    if (!f) return;
    appState.clipboard = { ...f.adjust };
    ui.btnPasteAdj.disabled = !isFrameEditable(f);
    ui.clipboardHint.textContent = `Copied: C${formatSigned(f.adjust.c)} M${formatSigned(f.adjust.m)} Y${formatSigned(f.adjust.y)} D${formatSigned(f.adjust.d)}`;
    ui.clipboardHint.classList.remove("hidden");
  });
  ui.btnPasteAdj.addEventListener("click", () => {
    if (appState.clipboard) applyAdjustToSelected(appState.clipboard);
  });
  ui.btnApplyRemaining.addEventListener("click", async () => {
    const f = getSelectedFrameDto();
    if (!f) return;
    const count = await api.applyAdjustToRemaining(f.adjust);
    if (count > 0) {
      await renderAllStaleThumbs();
      refreshSelectedFrameDisplay(true);
    }
  });
  ui.btnConfirmFrame.addEventListener("click", () => {
    if (appState.selectedFrame) confirmFrameByNum(appState.selectedFrame);
  });

  // Shortcuts Modal
  ui.btnShortcuts.addEventListener("click", () => ui.shortcutsDialog.showModal());
  ui.btnCloseShortcuts.addEventListener("click", () => ui.shortcutsDialog.close());

  bindBipolarSliders();
  bindKeyboardShortcuts();
}

function bindKeyboardShortcuts() {
  let spaceHeld = false;

  window.addEventListener("keydown", (e) => {
    const tag = document.activeElement?.tagName;
    if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return;

    if (e.key === "?") {
      e.preventDefault();
      if (ui.shortcutsDialog.open) ui.shortcutsDialog.close();
      else ui.shortcutsDialog.showModal();
      return;
    }
    if (ui.shortcutsDialog.open) return;

    // Copy / Paste adjustment
    if ((e.metaKey || e.ctrlKey) && !window.getSelection()?.toString()) {
      if (e.key.toLowerCase() === "c") {
        e.preventDefault();
        ui.btnCopyAdj.click();
        return;
      }
      if (e.key.toLowerCase() === "v") {
        e.preventDefault();
        if (!ui.btnPasteAdj.disabled) ui.btnPasteAdj.click();
        return;
      }
    }
    if (e.metaKey || e.ctrlKey || e.altKey) return;

    // Legacy Frontier keypad (keyctrltbl.csv): works on top digits & Numpad
    const keypadMap = {
      Digit4: ["4", "c", 1], Numpad4: ["4", "c", 1],
      Digit7: ["7", "c", -1], Numpad7: ["7", "c", -1],
      Digit5: ["5", "m", 1], Numpad5: ["5", "m", 1],
      Digit8: ["8", "m", -1], Numpad8: ["8", "m", -1],
      Digit6: ["6", "y", 1], Numpad6: ["6", "y", 1],
      Digit9: ["9", "y", -1], Numpad9: ["9", "y", -1],
      Digit3: ["3", "d", 1], Numpad3: ["3", "d", 1],
      Digit1: ["1", "d", -1], Numpad1: ["1", "d", -1],
      Digit2: ["2", "d", 0], Numpad2: ["2", "d", 0],
    };

    if (keypadMap[e.code]) {
      e.preventDefault();
      const [digit, chan, delta] = keypadMap[e.code];
      flashKeycap(digit);
      if (delta === 0) resetChannel(chan);
      else bumpChannel(chan, delta);
      return;
    }

    if (e.key === "Enter") {
      if (appState.snap?.phase === "adjusting" && appState.selectedFrame) {
        e.preventDefault();
        confirmFrameByNum(appState.selectedFrame);
      }
      return;
    }

    if (e.key === "ArrowLeft") {
      e.preventDefault();
      stepSelection("left");
      return;
    }
    if (e.key === "ArrowRight") {
      e.preventDefault();
      stepSelection("right");
      return;
    }

    // Darkroom view hotkeys
    const k = e.key.toLowerCase();
    if (k === "l") { setViewMode("loupe"); return; }
    if (k === "g") { setViewMode("contact"); return; }
    if (k === "s") { ui.btnSplitView.click(); return; }
    if (k === "x") { ui.btnClipping.click(); return; }
    if (k === "\\") { ui.btnBeforeAfter.click(); return; }
    if (k === "r") { ui.btnResetFrame.click(); return; }
    if (k === "w" && appState.snap?.waiting_for) { selectFrame(appState.snap.waiting_for); return; }
    if (e.key === "[") { loupe.rotate(-90); return; }
    if (e.key === "]") { loupe.rotate(90); return; }
    if (e.key === "`") { setDrawerOpen(!appState.drawerOpen); return; }
    if (e.code === "Space" && !spaceHeld) {
      e.preventDefault();
      spaceHeld = true;
      loupe.showBefore = true;
      ui.btnBeforeAfter.classList.add("active");
      refreshSelectedFrameDisplay(false);
    }
  });

  window.addEventListener("keyup", (e) => {
    if (e.code === "Space" && spaceHeld) {
      spaceHeld = false;
      loupe.showBefore = false;
      ui.btnBeforeAfter.classList.remove("active");
      refreshSelectedFrameDisplay(false);
    }
  });
}

/* ---------------- Boot ---------------- */

async function init() {
  bindEvents();

  if (!hasTauri()) {
    ui.statusText.textContent = "Preview mode: launch via `cargo run` inside desktop/src-tauri to connect to sp500-core.";
    ui.statusLed.className = "led led-warn";
    return;
  }

  await listen("sp500:snapshot", (snap) => applySnapshot(snap));
  await listen("sp500:prescan-frame", async (frameNum) => {
    if (appState.snap?.phase === "prescanning") {
      appState.selectedFrame = frameNum;
    }
    await ensureFrameRendered(frameNum, true);
    renderFilmstripView();
    if (appState.viewMode === "contact") renderContactView();
    if (appState.selectedFrame === frameNum) refreshSelectedFrameDisplay(false);
  });

  const initial = await api.getSnapshot();
  applySnapshot(initial);
}

init();
