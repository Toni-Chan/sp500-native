/**
 * SP500 Native — Main Frontier Darkroom Frontend Controller
 */

import { api, hasTauri, listen } from "./tauri-api.js";
import { applyTranslations, getLang, setLang, t } from "./i18n.js";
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
  btnToggleDrawer: $("btn-toggle-drawer"),
  selLanguage: $("sel-language"),
  btnDebugMode: $("btn-debug-mode"),
  tabLogLabel: $("tab-log-label"),
  btnAuthor: $("btn-author"),
  authorDialog: $("author-dialog"),
  btnCloseAuthor: $("btn-close-author"),
  btnAuthorCancel: $("btn-author-cancel"),
  btnAuthorSave: $("btn-author-save"),
  inpAuthorName: $("inp-author-name"),
  inpAuthorCopyright: $("inp-author-copyright"),
  inpAuthorOutdir: $("inp-author-outdir"),
  btnAuthorBrowseOutdir: $("btn-author-browse-outdir"),
  selAuthorOrderDigits: $("sel-author-order-digits"),
  inpAuthorFolderTemplate: $("inp-author-folder-template"),
  btnAuthorResetFolderTemplate: $("btn-author-reset-folder-template"),
  lblAuthorFolderPreview: $("lbl-author-folder-preview"),
  selAuthorAfMode: $("sel-author-af-mode"),
  inpAuthorFocusOffset: $("inp-author-focus-offset"),
  inpAuthorMaskX: $("inp-author-mask-x"),
  inpAuthorMaskY: $("inp-author-mask-y"),
  inpAuthorAfcFull: $("inp-author-afc-full"),
  inpAuthorAfcHalf: $("inp-author-afc-half"),
  selAuthorFeedMode: $("sel-author-feed-mode"),
  settingsFormatsSection: $("settings-formats-section"),
  fmtManagerList: $("fmt-manager-list"),
  fmtManagerSummary: $("fmt-manager-summary"),
  btnFmtAdd: $("btn-fmt-add"),
  chkDeferredExport: $("chk-deferred-export"),
  chkUseFrontierTables: $("chk-use-frontier-tables"),
  frontierTablesStatus: $("frontier-tables-status"),
  btnImportFrontierTables: $("btn-import-frontier-tables"),
  btnClearFrontierTables: $("btn-clear-frontier-tables"),
  lblFrontierTablesDir: $("lbl-frontier-tables-dir"),
  chkCsEnabled: $("chk-cs-enabled"),
  csSettingsFields: $("cs-settings-fields"),
  selCsStyle: $("sel-cs-style"),
  inpCsAccentColor: $("inp-cs-accent-color"),
  inpCsAccent: $("inp-cs-accent"),
  inpCsTitle: $("inp-cs-title"),
  inpCsSubtitle: $("inp-cs-subtitle"),
  inpCsFooter: $("inp-cs-footer"),
  inpCsLogo: $("inp-cs-logo"),
  btnCsLogoBrowse: $("btn-cs-logo-browse"),
  btnCsLogoClear: $("btn-cs-logo-clear"),
  inpCsBg: $("inp-cs-bg"),
  btnCsBgBrowse: $("btn-cs-bg-browse"),
  btnCsBgClear: $("btn-cs-bg-clear"),
  csMiniPreview: $("cs-mini-preview"),
  csMiniBar: $("cs-mini-bar"),
  csMiniBadge: $("cs-mini-badge"),
  csMiniTitle: $("cs-mini-title"),
  csMiniSub: $("cs-mini-sub"),
  csMiniFoot: $("cs-mini-foot"),
  btnShortcuts: $("btn-shortcuts"),
  btnExit: $("btn-exit"),
  exitDialog: $("exit-dialog"),
  exitDialogDesc: $("exit-dialog-desc"),
  exitDialogWarn: $("exit-dialog-warn"),
  btnCloseExit: $("btn-close-exit"),
  btnExitCancel: $("btn-exit-cancel"),
  btnExitOnly: $("btn-exit-only"),
  btnExitPoweroff: $("btn-exit-poweroff"),

  // Popovers
  safetyPopover: $("safety-popover"),
  mockPopover: $("mock-popover"),
  chkStartApp: $("chk-start-app"),
  chkAllowHw: $("chk-allow-hw"),
  chkPrescanForce: $("chk-prescan-force"),
  selMockScenario: $("sel-mock-scenario"),
  rngMockFine: $("rng-mock-fine"),
  lblMockFine: $("lbl-mock-fine"),
  inpMockFrames: $("inp-mock-frames"),

  // Workbench & Migrated Config Controls
  workbench: document.querySelector(".workbench"),
  selCarrier: $("sel-carrier"),
  lblSetupSlideHint: $("lbl-setup-slide-hint"),
  chkSetupAutoExp: $("chk-setup-auto-exp"),
  chkSetupAlsoRaw: $("chk-setup-also-raw"),
  chkSetupEject: $("chk-setup-eject"),
  chkSetupManualAlign: $("chk-setup-manual-align"),
  rowSetupJpegQuality: $("row-setup-jpeg-quality"),
  rngSetupJpegQuality: $("rng-setup-jpeg-quality"),
  lblSetupJpegQuality: $("lbl-setup-jpeg-quality"),
  btnOpenOut: $("btn-open-out"),
  selPrescanKind: $("sel-prescan-kind"),
  chkCarrierInit: $("chk-carrier-init"),
  inpAfcFull: $("inp-afc-full"),
  inpAfcHalf: $("inp-afc-half"),
  btnLoadPayload: $("btn-load-payload"),
  btnClearPayload: $("btn-clear-payload"),
  lblPayloadStatus: $("lbl-payload-status"),

  // Under-Panel Hardware Telemetry Strip
  hwBar: $("hw-summary-bar"),
  hwStage: $("hw-stage"),
  hwCarrier: $("hw-carrier"),
  hwSerial: $("hw-serial"),
  hwFilm: $("hw-film"),
  btnCalibrate: $("btn-calibrate"),
  btnCalibrateLabel: $("btn-calibrate-label"),
  btnTopbarCalibrate: $("btn-topbar-calibrate"),
  btnTopbarCalibrateLabel: $("btn-topbar-calibrate-label"),
  btnSetupCalibrate: $("btn-setup-calibrate"),
  btnSetupCalibrateLabel: $("btn-setup-calibrate-label"),
  btnWatch: $("btn-watch"),

  // Right-Panel Roll & Hardware Actions
  activeRollActions: $("active-roll-actions"),
  btnAcceptAll: $("btn-accept-all"),
  btnPassAll: $("btn-pass-all"),
  btnCancelRoll: $("btn-cancel-roll"),
  btnEjectFilm: $("btn-eject-film"),
  btnFinishRoll: $("btn-finish-roll"),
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
  bgExportPill: $("bg-export-pill"),
  bgExportLed: $("bg-export-led"),
  bgExportText: $("bg-export-text"),
  bgExportActions: $("bg-export-actions"),

  // Stage 1: Init Screen
  initScreen: $("init-screen"),
  initStatusPill: $("init-status-pill"),
  initFaultCallout: $("init-fault-callout"),
  winDriverCard: $("win-driver-card"),
  winDriverLed: $("win-driver-led"),
  winDriverPill: $("win-driver-pill"),
  winDriverMsg: $("win-driver-msg"),
  winDriverDetail: $("win-driver-detail"),
  btnInstallWinDriver: $("btn-install-win-driver"),
  btnRefreshWinDriver: $("btn-refresh-win-driver"),
  safetyWinDriverRow: $("safety-win-driver-row"),
  btnSafetyRepairDriver: $("btn-safety-repair-driver"),
  initLedLink: $("init-led-link"),
  initDescLink: $("init-desc-link"),
  initBadgeLink: $("init-badge-link"),
  initMaskRow: $("init-mask-row"),
  initLedPrep: $("init-led-prep"),
  initDescPrep: $("init-desc-prep"),
  initBadgePrep: $("init-badge-prep"),
  initStepsStrip: $("init-steps-strip"),
  chkInitCalibrate: $("chk-init-calibrate"),
  btnInitPrimary: $("btn-init-primary"),
  btnInitPrimaryLabel: $("btn-init-primary-label"),
  btnInitDiagnostics: $("btn-init-diagnostics"),

  // Stage 2: Roll Setup & Insert Film
  rollSetupStage: $("roll-setup-stage"),
  setupConfigCard: $("setup-config-card"),
  setupReadyPill: $("setup-ready-pill"),
  setupErrorCallout: $("setup-error-callout"),
  carrierRecoveryCard: $("carrier-recovery-card"),
  carrierRecoveryLed: $("carrier-recovery-led"),
  carrierRecoveryTitle: $("carrier-recovery-title"),
  carrierRecoveryCode: $("carrier-recovery-code"),
  carrierRecoverySteps: $("carrier-recovery-steps"),
  carrierRecoveryAction: $("carrier-recovery-action"),
  btnReidentifyCalib: $("btn-reidentify-calib"),
  btnReidentifyOnly: $("btn-reidentify-only"),
  btnRecoveryMockRemove: $("btn-recovery-mock-remove"),
  btnRecoveryMockReinstall: $("btn-recovery-mock-reinstall"),
  btnMockCarrierRemove: $("btn-mock-carrier-remove"),
  btnMockCarrierJam: $("btn-mock-carrier-jam"),
  btnMockCarrierReinstall: $("btn-mock-carrier-reinstall"),
  setupMaskActivePill: $("setup-mask-active-pill"),
  setupMaskGrid: $("setup-mask-grid"),
  setupMaskNote: $("setup-mask-note"),
  lblMaskFullDims: $("lbl-mask-full-dims"),
  lblMaskHalfDims: $("lbl-mask-half-dims"),
  lblMaskXpanDims: $("lbl-mask-xpan-dims"),
  btnApplyMask: $("btn-apply-mask"),
  setupDefGrid: $("setup-def-grid"),
  btnSetupManageFormats: $("btn-setup-manage-formats"),
  btnSetupOpenSettings: $("btn-setup-open-settings"),
  lblSetupStorageSummary: $("lbl-setup-storage-summary"),
  setupNativeModeRow: $("setup-native-mode-row"),
  lblSetupOrderId: $("lbl-setup-order-id"),
  inpSetupOrderId: $("inp-setup-order-id"),
  inpSetupRequestUser: $("inp-setup-request-user"),
  inpSetupRoll: $("inp-setup-roll"),
  inpSetupCamera: $("inp-setup-camera"),
  inpSetupLens: $("inp-setup-lens"),
  inpSetupFilmStock: $("inp-setup-film-stock"),
  setupFilmBar: $("setup-film-bar"),
  setupFilmLed: $("setup-film-led"),
  setupFilmText: $("setup-film-text"),
  btnMockInsertFilm: $("btn-mock-insert-film"),
  btnCountdownPause: $("btn-countdown-pause"),
  btnSetupStart: $("btn-setup-start"),
  btnSetupStartLabel: $("btn-setup-start-label"),
  insertFilmCard: $("insert-film-card"),
  insertBeacon: $("insert-beacon"),
  insertEyebrow: $("insert-eyebrow"),
  insertTitle: $("insert-title"),
  insertPromptText: $("insert-prompt-text"),
  insertSummaryPills: $("insert-summary-pills"),
  btnInsertCancel: $("btn-insert-cancel"),
  alignFrameCard: $("align-frame-card"),
  alignEyebrow: $("align-eyebrow"),
  alignStatusPill: $("align-status-pill"),
  alignPromptText: $("align-prompt-text"),
  rtscanViewport: document.querySelector(".rtscan-viewport"),
  rtscanCanvas: $("rtscan-canvas"),
  btnShiftFrameBack: $("btn-shift-frame-back"),
  btnShiftMicroBack: $("btn-shift-micro-back"),
  btnShiftFineBack: $("btn-shift-fine-back"),
  btnShiftStop: $("btn-shift-stop"),
  btnShiftFineFwd: $("btn-shift-fine-fwd"),
  btnShiftMicroFwd: $("btn-shift-micro-fwd"),
  btnShiftFrameFwd: $("btn-shift-frame-fwd"),
  btnAlignPauseAuto: $("btn-align-pause-auto"),
  btnAlignConfirm: $("btn-align-confirm"),
  btnAlignConfirmLabel: $("btn-align-confirm-label"),
  btnFinishMfcRoll: $("btn-finish-mfc-roll"),
  btnAlignCancel: $("btn-align-cancel"),
  alignEyebrow: $("align-eyebrow"),
  alignTransport: document.querySelector(".align-transport"),

  loupeView: $("loupe-view"),
  contactView: $("contact-view"),
  contactRange: $("contact-range"),
  contactPageLabel: $("contact-page-label"),
  btnPagePrev: $("btn-page-prev"),
  btnPageNext: $("btn-page-next"),
  btnContactConfirmBatch: $("btn-contact-confirm-batch"),
  contactGrid: $("contact-grid"),

  // Filmstrip
  filmstripDxPill: $("filmstrip-dx-pill"),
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
  btnHoldGrade: $("btn-hold-grade"),
  holdGradeDot: $("hold-grade-dot"),
  btnApplyRemaining: $("btn-apply-remaining"),
  btnPassFrame: $("btn-pass-frame"),
  btnConfirmFrame: $("btn-confirm-frame"),

  // Phase C: Frontier Look & Tone Inspector
  frontierCard: $("frontier-card"),
  btnApplyLookAfter: $("btn-apply-look-after"),
  btnResetFrontier: $("btn-reset-frontier"),
  lblFrScene: $("lbl-fr-scene"),
  selFrTone: $("sel-fr-tone"),
  selFrChannel: $("sel-fr-channel"),
  rngFrHi: $("rng-fr-hi"),
  lblFrHi: $("lbl-fr-hi"),
  rngFrSh: $("rng-fr-sh"),
  lblFrSh: $("lbl-fr-sh"),
  rngFrSat: $("rng-fr-sat"),
  lblFrSat: $("lbl-fr-sat"),
  rngFrSharp: $("rng-fr-sharp"),
  lblFrSharp: $("lbl-fr-sharp"),
  selFrHt: $("sel-fr-ht"),
  selFrMono: $("sel-fr-mono"),
  chkFrAwbHigh: $("chk-fr-awb-high"),
  chkFrSkin: $("chk-fr-skin"),
  chkFrGreen: $("chk-fr-green"),
  lblFrRot: $("lbl-fr-rot"),
  btnFrRotCcw: $("btn-fr-rot-ccw"),
  btnFrRotCw: $("btn-fr-rot-cw"),
  btnFrRot180: $("btn-fr-rot-180"),
  btnFrRotAll: $("btn-fr-rot-all"),
  lblFrPos: $("lbl-fr-pos"),
  inpFrPosMm: $("inp-fr-pos-mm"),
  btnFrPosZ: $("btn-fr-pos-z"),
  btnFrPosX: $("btn-fr-pos-x"),
  btnFrPos0: $("btn-fr-pos-0"),
  btnFrPosC: $("btn-fr-pos-c"),
  btnFrPosV: $("btn-fr-pos-v"),
  btnFrPosAll: $("btn-fr-pos-all"),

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
  btnImportUnit: $("btn-import-unit"),
  lblUnitProfile: $("lbl-unit-profile"),
  outputsSummary: $("outputs-summary"),
  btnOutputsOpenDir: $("btn-outputs-open-dir"),
  outputsList: $("outputs-list"),

  // Shortcuts Modal
  shortcutsDialog: $("shortcuts-dialog"),
  btnCloseShortcuts: $("btn-close-shortcuts"),
  kbdAltF5: $("kbd-alt-f5"),
  shortcutsMacNote: $("shortcuts-mac-note"),
};

const appState = {
  snap: null,
  selectedFrame: null,
  viewMode: "loupe", // "loupe" | "contact"
  contactPage: 0,
  clipboard: null,
  batchPassSet: new Set(),
  draftFormatPresets: [],
  holdGrade: false,
  holdSyncTimer: null,
  holdSyncPending: null,
  stickyLook: null, // automatically held Look/Tone/Effects/Fuji Green carried onto next unedited frame
  autoStartSec: null,
  autoStartPaused: false,
  autoStartTimer: null,
  prevFilmDetected: false,
  alignAutoSec: null,
  alignAutoPaused: false,
  alignAutoTimer: null,
  prevAlignStage: false,
  nextRollSec: null,
  nextRollPaused: false,
  nextRollTimer: null,
  prevCompleteStage: false,
  reviewExportSec: null,
  reviewExportPaused: false,
  reviewExportTimer: null,
  prevReviewStage: false,
  prevFrontierTablesKey: "",
  drawerOpen: false,
  drawerTab: "log",
  logFilter: "all",
  logSearch: "",
  lastLogTotal: -1,
  lastPhase: "idle",
  thumbCache: new Map(),   // frame -> { key, thumbCanvas, contactCanvas } (tiny pre-scaled canvases!)
  loupeCache: new Map(),   // frame -> { key, data } (LRU of max 3 full-res renders)
  neutralCache: new Map(), // frame -> { film, data } (lazy — only fetched for Before/After or Split)
  staleRenderRunning: false,
  staleRenderQueued: false,
  displayedKey: "",
  renderEpoch: 0,
  adjustIpcInFlight: false,
  adjustIpcPending: null,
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

function defaultFrontier() {
  return {
    scene: "normal",
    tone: "standard",
    highlight: 0,
    shadow: 0,
    hypertone: "auto",
    sharpness: 0,
    grain_suppress: 2,
    saturation: 0,
    over_under: "normal",
    awb_high: false,
    skin_weight: true,
    green_shift: true,
    channel: "fuji",
    monotone: "off",
    rotate: 90,
  };
}

function getFrameFrontier(f) {
  return f && f.frontier ? { ...defaultFrontier(), ...f.frontier } : defaultFrontier();
}

function formatSharpness(v) {
  const n = Number(v) || 0;
  if (n <= -3) return "Off";
  if (n === 0) return "0";
  return n > 0 ? `+${n}` : String(n);
}

/** Clamp & round continuous linear CMYD slider value to 0.1 clicks in [-10, 10]. */
function clampAdjLinear(v) {
  const n = Number(v);
  if (!Number.isFinite(n)) return 0;
  const clamped = Math.max(-10, Math.min(10, n));
  const rounded = Math.round(clamped * 10) / 10;
  return rounded === 0 ? 0 : rounded;
}

function clampAdj(v) {
  return clampAdjLinear(v);
}

function formatSigned(v) {
  return v > 0 ? `+${v}` : String(v);
}

function formatAdjValue(v) {
  const n = Number(v) || 0;
  if (Math.abs(n) < 0.005) return "0";
  const sign = n > 0 ? "+" : "-";
  const abs = Math.abs(n);
  const body = Math.abs(abs - Math.round(abs)) < 0.005 ? String(Math.round(abs)) : abs.toFixed(1);
  return `${sign}${body}`;
}

function computeAdjustDensityRgb(adj) {
  const k = [
    8 * (Number(adj.c) || 0) + 15 * (Number(adj.d) || 0),
    8 * (Number(adj.m) || 0) + 15 * (Number(adj.d) || 0),
    8 * (Number(adj.y) || 0) + 15 * (Number(adj.d) || 0),
  ];
  const scale = -10000 / 4296 / 512;
  return [k[0] * scale, k[1] * scale, k[2] * scale];
}

function getSelectedFrameDto() {
  if (!appState.snap || appState.selectedFrame === null) return null;
  return appState.snap.frames.find((f) => f.frame === appState.selectedFrame) || null;
}

function isFrameEditable(f) {
  return isFramePositionEditable(f);
}

function isFramePositionEditable(f) {
  if (!f) return false;
  if (typeof f.position_editable === "boolean") return f.position_editable;
  return f.state === "prescanned" || f.state === "adjusting";
}

function isFrameToneEditable(f) {
  if (!f) return false;
  if (typeof f.tone_editable === "boolean") return f.tone_editable;
  return f.state === "prescanned" || f.state === "adjusting";
}

function isFramePassable(f) {
  if (!f) return false;
  if (typeof f.passable === "boolean") return f.passable;
  return isFramePositionEditable(f) || f.state === "passed";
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

function nextRollName(name) {
  const base = (name || "roll").trim() || "roll";
  const m = base.match(/^(.*?)(\d+)$/);
  if (m) {
    const prefix = m[1];
    const numStr = m[2];
    const nextNum = String(Number(numStr) + 1).padStart(numStr.length, "0");
    return `${prefix}${nextNum}`;
  }
  return `${base}_02`;
}

function resolutionLabel(res) {
  const map = {
    Mode0: "Mode 0 — Base",
    Mode1: "Mode 1 — Standard",
    Mode2: "Mode 2 — High",
    Mode3: "Mode 3 — Maximum",
  };
  return map[res] || res;
}

function physicalMask(m) {
  return m === "135xpan" ? "135f" : m;
}

function maskShortLabel(m) {
  if (m === "135h") return "135 Half";
  if (m === "135xpan") return "135 XPan";
  return "135 Full";
}

function nativeSensorDims(res, maskOrIsHalf, magPct = 100) {
  const isXpan = maskOrIsHalf === "135xpan";
  const isHalf = maskOrIsHalf === true || maskOrIsHalf === "135h";
  const mag = Math.max(50, Math.min(200, Number(magPct) || 100));
  const bw = isHalf ? 1704 : 1752;
  const bh = isHalf ? 612 : 1300;
  const cw = Math.max(240, Math.min(2016, Math.floor((Math.round((bw * 100) / mag) + 12) / 24) * 24));
  const ch = Math.max(120, Math.min(1504, Math.floor((Math.round((bh * 100) / mag) + 2) / 4) * 4));
  const ow = res === "Mode2" ? cw * 2 - 2 : cw - 1;
  let oh = res === "Mode0" ? ch * 2 - 1 : res === "Mode2" ? ch * 4 - 2 : ch * 2;
  if (isXpan) {
    if (mag >= 99) {
      oh = Math.round((ow * 65) / 24);
    } else {
      const yPxPerMm = 0.585 * 16.442016202236797 * (res === "Mode2" ? 16 : 8);
      oh = Math.round(oh + 29.0 * yPxPerMm);
    }
  }
  const longSide = Math.max(ow, oh);
  const shortSide = Math.min(ow, oh);
  return `${longSide}×${shortSide} · ${res}`;
}

function outputDefLabel(def, res, maskOrIsHalf, magPct = 100) {
  const isXpan = maskOrIsHalf === "135xpan";
  const isHalf = maskOrIsHalf === true || maskOrIsHalf === "135h";
  if (isXpan) {
    if (def === "1base") return "1-Base (1083×400 XPan)";
    if (def === "4base") return "4-Base (3337×1232 XPan)";
    if (def === "16base" || def === "8base") return "16-Base (6067×2240 XPan)";
    if (def === "10x15") return "10×15\" (8125×3000 XPan)";
    if (def === "12x18") return "Max 12×18\" (9750×3600 XPan)";
  } else {
    if (def === "1base") return isHalf ? "1-Base (600 px AA)" : "1-Base (600×400 AA)";
    if (def === "4base") return isHalf ? "4-Base (1840 px)" : "4-Base (1840×1232 AA)";
    if (def === "16base" || def === "8base") return isHalf ? "16-Base (3360 px AA)" : "16-Base (3360×2240 AA)";
    if (def === "10x15") return isHalf ? "10×15\" (native 135H)" : "10×15\" (4500×3000 AA)";
    if (def === "12x18") return isHalf ? "12×18\" (native 135H)" : "Max 12×18\" (5400×3600)";
  }
  const magSuffix = magPct && magPct !== 100 ? ` · ${magPct}%` : "";
  return `Native 1:1 (${resolutionLabel(res)}${magSuffix})`;
}

function filmLabel(film) {
  const map = {
    ColorNeg: "C-41 Negative",
    ColorPos: "Colour Slide",
    BwNeg: "B&W Negative",
  };
  return map[film] || film;
}

async function startNextRoll() {
  stopAutoStartCountdown();
  stopReviewExportCountdown();
  stopNextRollCountdown();
  setHoldGradeUi(false);
  appState.stickyLook = null;
  const prevName = appState.snap?.config?.roll || "roll";
  const snap = await api.resetRoll();
  applySnapshot(snap);
  // Keep Order ID prefix intact if bridge.rs already advanced it on Event::Done
  const curRoll = snap?.config?.roll || "";
  if (!/^\d{3,6}$/.test(curRoll)) {
    const bumped = nextRollName(prevName);
    if (ui.inpSetupRoll) ui.inpSetupRoll.value = bumped;
    pushConfigUpdate(true);
  }
}

function stopAutoStartCountdown() {
  if (appState.autoStartTimer !== null) {
    clearInterval(appState.autoStartTimer);
    appState.autoStartTimer = null;
  }
  appState.autoStartSec = null;
  appState.autoStartPaused = false;
}

function isCarrierLocked(snap) {
  if (!snap) return false;
  const st = snap.carrier_recovery_stage || "none";
  return Boolean(snap.carrier_locked_for_next_roll || snap.carrier_link_error || st !== "none");
}

function isCarrierHardBlocked(snap) {
  const st = snap?.carrier_recovery_stage || "none";
  return Boolean(snap?.carrier_link_error || st === "film_stuck" || st === "carrier_removed" || st === "syncing");
}

function startAutoStartCountdown(seconds = 10) {
  stopAutoStartCountdown();
  appState.autoStartSec = seconds;
  appState.autoStartPaused = false;
  appState.autoStartTimer = window.setInterval(() => {
    const snap = appState.snap;
    const eligible = Boolean(
      snap &&
      snap.connected &&
      snap.initialized &&
      !snap.busy &&
      snap.frames.length === 0 &&
      snap.roll_stage === "idle" &&
      !isCarrierLocked(snap) &&
      (snap.config.backend === "mock" || snap.config.allow_hw) &&
      snap.film_detected
    );
    if (!eligible) {
      stopAutoStartCountdown();
      if (snap) updateAutoStartUi(snap);
      return;
    }
    if (appState.autoStartPaused) return;
    if (appState.autoStartSec === null) return;
    appState.autoStartSec -= 1;
    if (appState.autoStartSec <= 0) {
      stopAutoStartCountdown();
      updateAutoStartUi(snap);
      api.startRoll();
    } else {
      updateAutoStartUi(snap);
    }
  }, 1000);
}

function resetAutoStartCountdownIfActive() {
  if (appState.autoStartTimer !== null && !appState.autoStartPaused) {
    appState.autoStartSec = 10;
    if (appState.snap) updateAutoStartUi(appState.snap);
  }
}

const ALIGN_AUTO_START_SECONDS = 5;
const DEFERRED_EXPORT_AUTO_SECONDS = 10;
const NEXT_ROLL_AUTO_SECONDS = 30;

function updateFinishRollButtonLabel() {
  if (!ui.btnFinishRoll) return;
  if (appState.reviewExportSec !== null && !appState.reviewExportPaused) {
    ui.btnFinishRoll.textContent = `${t("btn.finish_roll")} (${appState.reviewExportSec}s)`;
  } else {
    ui.btnFinishRoll.textContent = t("btn.finish_roll");
  }
}

function stopReviewExportCountdown() {
  if (appState.reviewExportTimer !== null) {
    clearInterval(appState.reviewExportTimer);
    appState.reviewExportTimer = null;
  }
  appState.reviewExportSec = null;
  appState.reviewExportPaused = false;
  updateFinishRollButtonLabel();
}

function startReviewExportCountdown(seconds = DEFERRED_EXPORT_AUTO_SECONDS) {
  stopReviewExportCountdown();
  appState.reviewExportSec = seconds;
  appState.reviewExportPaused = false;
  updateFinishRollButtonLabel();
  appState.reviewExportTimer = window.setInterval(() => {
    const snap = appState.snap;
    if (!snap || snap.roll_stage !== "reviewing" || snap.busy) {
      stopReviewExportCountdown();
      if (snap) updateWorkerBanner(snap);
      return;
    }
    if (
      appState.reviewExportPaused ||
      ui.authorDialog?.open ||
      ui.exitDialog?.open ||
      ui.shortcutsDialog?.open
    ) {
      return;
    }
    if (appState.reviewExportSec === null) return;
    appState.reviewExportSec -= 1;
    if (appState.reviewExportSec <= 0) {
      stopReviewExportCountdown();
      api.finishRoll();
    } else {
      updateFinishRollButtonLabel();
      updateWorkerBanner(snap);
    }
  }, 1000);
}

function resetReviewExportCountdownIfActive() {
  if (appState.reviewExportTimer !== null && !appState.reviewExportPaused) {
    appState.reviewExportSec = DEFERRED_EXPORT_AUTO_SECONDS;
    updateFinishRollButtonLabel();
    if (appState.snap) updateWorkerBanner(appState.snap);
  }
}

function stopNextRollCountdown() {
  if (appState.nextRollTimer !== null) {
    clearInterval(appState.nextRollTimer);
    appState.nextRollTimer = null;
  }
  appState.nextRollSec = null;
  appState.nextRollPaused = false;
}

function startNextRollCountdown(seconds = NEXT_ROLL_AUTO_SECONDS) {
  stopNextRollCountdown();
  appState.nextRollSec = seconds;
  appState.nextRollPaused = false;
  appState.nextRollTimer = window.setInterval(() => {
    const snap = appState.snap;
    if (!snap || snap.roll_stage !== "complete" || snap.busy || !snap.connected || !snap.initialized || isCarrierLocked(snap)) {
      stopNextRollCountdown();
      if (snap) {
        updateWorkerBanner(snap);
        updateAutoStartUi(snap);
      }
      return;
    }
    // Pause automatically while operator has a modal dialog open (e.g. User & Lab Settings)
    if (
      appState.nextRollPaused ||
      ui.authorDialog?.open ||
      ui.exitDialog?.open ||
      ui.shortcutsDialog?.open
    ) {
      return;
    }
    if (appState.nextRollSec === null) return;
    appState.nextRollSec -= 1;
    if (appState.nextRollSec <= 0) {
      stopNextRollCountdown();
      startNextRoll();
    } else {
      updateWorkerBanner(snap);
      updateAutoStartUi(snap);
    }
  }, 1000);
}

function formatShiftMm(shift001) {
  const v = Number(shift001 || 0) * 0.01;
  if (Math.abs(v) < 0.005) return "0.00 mm";
  return `${v > 0 ? "+" : ""}${v.toFixed(2)} mm`;
}

function updateFramePosControls(f = getSelectedFrameDto()) {
  const snap = appState.snap;
  const isMfc = Boolean(snap?.carrier?.is_mfc);
  const editable = Boolean(!isMfc && snap?.phase === "adjusting" && snap?.roll_stage === "adjusting" && isFramePositionEditable(f));
  const shiftVal = f ? (f.frame_shift || 0) : 0;
  if (ui.lblFrPos) {
    ui.lblFrPos.textContent = formatShiftMm(shiftVal);
  }
  if (ui.inpFrPosMm) {
    if (document.activeElement !== ui.inpFrPosMm) {
      ui.inpFrPosMm.value = (shiftVal * 0.01).toFixed(2);
    }
    ui.inpFrPosMm.disabled = !editable;
  }
  const btns = [ui.btnFrPosZ, ui.btnFrPosX, ui.btnFrPos0, ui.btnFrPosC, ui.btnFrPosV, ui.btnFrPosAll];
  for (const b of btns) {
    if (!b) continue;
    if (b === ui.btnFrPos0) {
      b.disabled = !editable || shiftVal === 0;
    } else {
      b.disabled = !editable;
    }
  }
}

async function nudgeSelectedFramePosition(action) {
  const snap = appState.snap;
  if (!snap || snap.phase !== "adjusting") return;
  const f = getSelectedFrameDto();
  if (!f || !isFrameEditable(f)) return;

  const maxShift = 30000;
  const cur = f.frame_shift || 0;
  let nextShift = cur;
  if (action === "frame_back") nextShift = Math.max(-maxShift, Math.min(maxShift, cur - 200));
  else if (action === "step1_back") nextShift = Math.max(-maxShift, Math.min(maxShift, cur - 100));
  else if (action === "micro_back") nextShift = Math.max(-maxShift, Math.min(maxShift, cur - 50));
  else if (action === "fine_back") nextShift = Math.max(-maxShift, Math.min(maxShift, cur - 10));
  else if (action === "fine_fwd") nextShift = Math.max(-maxShift, Math.min(maxShift, cur + 10));
  else if (action === "micro_fwd") nextShift = Math.max(-maxShift, Math.min(maxShift, cur + 50));
  else if (action === "step1_fwd") nextShift = Math.max(-maxShift, Math.min(maxShift, cur + 100));
  else if (action === "frame_fwd") nextShift = Math.max(-maxShift, Math.min(maxShift, cur + 200));
  else if (action === "reset") nextShift = 0;
  if (nextShift === cur) return;

  // Optimistic preview-only update: reflects shift immediately on the preview image at 60fps
  // without sending USB commands mid-roll. The stored offset is applied on the scanner only when
  // `fine_worker` actually fine-scans this frame (`FINESCAN_EXECUTION 0x3110 +0x10`).
  const frameNum = f.frame;
  const film = snap.config.film;
  const adj = f.adjust;
  const fp = getFrameFrontier(f);
  const key = frameCacheKey(film, adj, fp, Boolean(f.has_fine_image), nextShift);
  f.frame_shift = nextShift;
  f.state = "adjusting";
  f.state_label = "adjusting";
  updateFramePosControls(f);

  try {
    const neutralKey = `${film}:${fp.rotate}:${nextShift}:${Boolean(f.has_fine_image)}`;
    const needNeutral =
      (loupe.showBefore || loupe.splitMode) &&
      appState.neutralCache.get(frameNum)?.film !== neutralKey;
    const [savedShift, graded, neutral] = await Promise.all([
      api.nudgeFramePosition(frameNum, action),
      api.renderFrame(frameNum, adj, false, fp, nextShift),
      needNeutral ? api.renderFrame(frameNum, null, true, fp, nextShift) : Promise.resolve(null),
    ]);
    const latest = appState.snap?.frames.find((x) => x.frame === frameNum);
    if (!latest || frameCacheKey(appState.snap.config.film, latest.adjust, getFrameFrontier(latest), Boolean(latest.has_fine_image), latest.frame_shift || 0) !== key) {
      return;
    }
    latest.frame_shift = savedShift;
    storeRenderedFrame(frameNum, key, graded, frameNum === appState.selectedFrame);
    if (neutral) appState.neutralCache.set(frameNum, { film: neutralKey, data: neutral });

    if (appState.selectedFrame === frameNum) {
      appState.displayedKey = `${frameNum}|${key}|${latest.state}|${loupe.showBefore}|${loupe.splitMode}`;
      const curNeutral = (loupe.showBefore || loupe.splitMode)
        ? (appState.neutralCache.get(frameNum)?.data || graded)
        : graded;
      loupe.setFrameData({ graded, neutral: curNeutral, frameMeta: latest });
      drawHistogram(ui.histCanvas, loupe.showBefore && !loupe.splitMode ? curNeutral : graded, ui.clipShadowPill, ui.clipHighlightPill);
    }
    renderFilmstripView();
    if (appState.viewMode === "contact") renderContactView();
  } catch (err) {
    console.error("nudge_frame_position failed:", err);
  }
}

async function applyShiftToAllRemaining() {
  const snap = appState.snap;
  if (!snap || snap.phase !== "adjusting") return;
  const f = getSelectedFrameDto();
  if (!f || !isFrameEditable(f)) return;
  const maxShift = 30000;
  let shiftVal = f.frame_shift || 0;
  if (ui.inpFrPosMm) {
    const valMm = Number(ui.inpFrPosMm.value);
    if (Number.isFinite(valMm)) {
      shiftVal = Math.max(-maxShift, Math.min(maxShift, Math.round(valMm * 100)));
    }
  }
  for (const slot of snap.frames) {
    if (isFrameEditable(slot)) {
      slot.frame_shift = shiftVal;
      slot.state = "adjusting";
      slot.state_label = "adjusting";
    }
  }
  updateFramePosControls(f);
  try {
    if (hasTauri()) {
      await api.applyShiftToRemaining(shiftVal);
    }
    await renderAllStaleThumbs();
    refreshSelectedFrameDisplay(true);
    renderFilmstripView();
    if (appState.viewMode === "contact") renderContactView();
  } catch (err) {
    console.error("apply_shift_to_remaining failed:", err);
  }
}

function stopAlignAutoConfirm() {
  if (appState.alignAutoTimer !== null) {
    clearInterval(appState.alignAutoTimer);
    appState.alignAutoTimer = null;
  }
  appState.alignAutoSec = null;
  appState.alignAutoPaused = false;
}

function pauseAlignAutoConfirm() {
  if (appState.alignAutoTimer !== null || appState.alignAutoSec !== null) {
    appState.alignAutoPaused = true;
    if (appState.snap) updateAlignAutoUi(appState.snap);
  }
}

function startAlignAutoConfirm(seconds = ALIGN_AUTO_START_SECONDS) {
  stopAlignAutoConfirm();
  appState.alignAutoSec = seconds;
  appState.alignAutoPaused = false;
  appState.alignAutoTimer = window.setInterval(() => {
    const snap = appState.snap;
    if (!snap || snap.roll_stage !== "aligning_frame" || snap.align_auto_failed) {
      stopAlignAutoConfirm();
      if (snap) updateAlignAutoUi(snap);
      return;
    }
    if (appState.alignAutoPaused) return;
    if (appState.alignAutoSec === null) return;
    appState.alignAutoSec -= 1;
    if (appState.alignAutoSec <= 0) {
      stopAlignAutoConfirm();
      updateAlignAutoUi(snap);
      if (ui.alignFrameCard) ui.alignFrameCard.classList.add("hidden");
      api.confirmFirstFrame();
    } else {
      updateAlignAutoUi(snap);
    }
  }, 1000);
}

function updateAlignAutoUi(snap) {
  if (snap?.carrier?.is_mfc) {
    if (ui.btnAlignConfirmLabel) ui.btnAlignConfirmLabel.textContent = "Capture Frame";
    if (ui.btnAlignPauseAuto) ui.btnAlignPauseAuto.classList.add("hidden");
    return;
  }
  const isAlign = Boolean(snap && snap.roll_stage === "aligning_frame");
  const canAuto = isAlign && !snap.align_auto_failed;
  const countdownActive = canAuto && appState.alignAutoSec !== null && !appState.alignAutoPaused;
  if (ui.btnAlignConfirmLabel) {
    ui.btnAlignConfirmLabel.textContent = countdownActive
      ? t("align.confirm_countdown", { sec: appState.alignAutoSec })
      : t("align.confirm");
  }
  if (ui.btnAlignPauseAuto) {
    const showPause = canAuto && appState.alignAutoSec !== null;
    ui.btnAlignPauseAuto.classList.toggle("hidden", !showPause);
    ui.btnAlignPauseAuto.textContent = appState.alignAutoPaused
      ? t("align.resume_auto")
      : t("align.pause_auto");
  }
}

function updateAutoStartUi(snap) {
  const cfg = snap.config;
  const hasFilm = Boolean(snap.film_detected);
  const carrierLocked = isCarrierLocked(snap);
  const onSetupIdle =
    snap.connected &&
    snap.initialized &&
    !snap.busy &&
    snap.frames.length === 0 &&
    snap.roll_stage === "idle" &&
    !carrierLocked;
  const hwReady = cfg.backend === "mock" || cfg.allow_hw;
  const isMfc = Boolean(snap.carrier?.is_mfc);
  const mfcReady = isMfc && Boolean(snap.carrier?.mfc_scan_ready);
  const canStartNow = onSetupIdle && hwReady && (isMfc ? mfcReady : hasFilm);

  if (ui.btnSetupStart) {
    ui.btnSetupStart.disabled = !canStartNow;
  }
  if (ui.btnSetupStartLabel) {
    if (carrierLocked) {
      ui.btnSetupStartLabel.textContent = t("stage2.btn_insert_to_scan");
    } else if (isMfc) {
      ui.btnSetupStartLabel.textContent = mfcReady ? "Start Manual Scan (MFC-10AR)" : "Seat MFC Stage & Mask";
    } else if (!hasFilm) {
      ui.btnSetupStartLabel.textContent = t("stage2.btn_insert_to_scan");
    } else if (appState.autoStartSec !== null && !appState.autoStartPaused) {
      ui.btnSetupStartLabel.textContent = t("stage2.btn_start_now", { sec: appState.autoStartSec });
    } else {
      ui.btnSetupStartLabel.textContent = t("stage2.btn_start");
    }
  }
  if (ui.setupFilmBar && ui.setupFilmLed && ui.setupFilmText) {
    if (carrierLocked) {
      ui.setupFilmBar.classList.remove("film-in");
      ui.setupFilmLed.className = "led led-warn led-pulse";
      ui.setupFilmText.textContent = t("carrier.locked_bar");
    } else if (isMfc) {
      ui.setupFilmBar.classList.toggle("film-in", mfcReady);
      ui.setupFilmLed.className = mfcReady ? "led led-ok" : "led led-warn led-pulse";
      const maskTxt = snap.carrier?.mfc_mask_name || "No mask";
      const stageTxt = snap.carrier?.mfc_stage_seated ? "Stage Seated" : "Stage Pulled Out";
      ui.setupFilmText.textContent = mfcReady
        ? `MFC-10AR ready · ${maskTxt} · ${stageTxt} — click Start to open live gate.`
        : `MFC-10AR · ${maskTxt} · ${stageTxt} — install a valid mask and push stage in.`;
    } else {
      ui.setupFilmBar.classList.toggle("film-in", hasFilm);
      ui.setupFilmLed.className = hasFilm ? "led led-ok led-pulse" : "led led-off";
      if (hasFilm) {
        ui.setupFilmText.textContent =
          appState.autoStartSec !== null && !appState.autoStartPaused
            ? t("stage2.film_detected", { film: snap.film_detected, sec: appState.autoStartSec })
            : t("stage2.film_detected_paused", { film: snap.film_detected });
      } else {
        ui.setupFilmText.textContent = t("stage2.film_waiting");
      }
    }
  }
  if (ui.btnCountdownPause) {
    const showPause = !carrierLocked && canStartNow && appState.autoStartSec !== null;
    ui.btnCountdownPause.classList.toggle("hidden", !showPause);
    ui.btnCountdownPause.textContent = appState.autoStartPaused ? t("stage2.btn_resume") : t("stage2.btn_pause");
  }
  if (ui.btnMockInsertFilm) {
    const showMockInsert = onSetupIdle && Boolean(cfg.debug_mode) && cfg.backend === "mock" && !hasFilm;
    ui.btnMockInsertFilm.classList.toggle("hidden", !showMockInsert);
  }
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

const DEFAULT_FOLDER_TEMPLATE = "{ID}_{RequestUser}_{FilmType}_{Date}";

function clampOrderIdDigits(d) {
  const n = Math.trunc(Number(d));
  if (!Number.isFinite(n) || n <= 0) return 4;
  return Math.max(3, Math.min(6, n));
}

function getActiveOrderIdDigits(cfg = appState.snap?.config) {
  return clampOrderIdDigits(cfg?.order_id_digits ?? 4);
}

function formatOrderId(n, digits = getActiveOrderIdDigits()) {
  const d = clampOrderIdDigits(digits);
  const mod = 10 ** d;
  const v = Number.isFinite(n) ? ((Math.trunc(n) % mod) + mod) % mod : 1;
  return String(v).padStart(d, "0");
}

function parseOrderIdInput(val, fallback, digits = getActiveOrderIdDigits()) {
  const d = clampOrderIdDigits(digits);
  const mod = 10 ** d;
  const raw = String(val ?? "").replace(/\D/g, "");
  if (!raw) return fallback;
  return Number.parseInt(raw.slice(-d), 10) % mod;
}

function insertTemplateToken(inputEl, token) {
  if (!inputEl || inputEl.disabled) return;
  const val = inputEl.value || "";
  const start = typeof inputEl.selectionStart === "number" ? inputEl.selectionStart : val.length;
  const end = typeof inputEl.selectionEnd === "number" ? inputEl.selectionEnd : val.length;
  const before = val.slice(0, start);
  const after = val.slice(end);
  const needLeadSep = before.length > 0 && !/[_\-\s]$/.test(before);
  const needTrailSep = after.length > 0 && !/^[_\-\s]/.test(after);
  const inserted = `${needLeadSep ? "_" : ""}${token}${needTrailSep ? "_" : ""}`;
  inputEl.value = before + inserted + after;
  const caret = before.length + inserted.length;
  inputEl.focus();
  inputEl.setSelectionRange(caret, caret);
}

function readConfigFromDom() {
  const cur = appState.snap?.config;
  if (!cur) return null;
  const orderDigits = getActiveOrderIdDigits(cur);
  const parsedOrderId = ui.inpSetupOrderId
    ? parseOrderIdInput(ui.inpSetupOrderId.value, cur.roll_id ?? 1, orderDigits)
    : (cur.roll_id ?? 1);
  const activeMask = appState.snap?.carrier?.is_mfc
    ? (cur.mask || "135f")
    : (document.querySelector('[data-setup-mask][aria-checked="true"]')?.dataset.setupMask ||
      document.querySelector('[data-init-mask][aria-checked="true"]')?.dataset.initMask ||
      cur.mask ||
      "135f");
  const activeFilm =
    document.querySelector('[data-setup-film][aria-checked="true"]')?.dataset.setupFilm ||
    cur.film;
  const activeRes =
    document.querySelector('[data-setup-res][aria-checked="true"]')?.dataset.setupRes ||
    cur.resolution ||
    "Mode1";
  const activeFormat =
    document.querySelector('[data-setup-format][aria-checked="true"]')?.dataset.setupFormat ||
    cur.format;
  const activeIr =
    document.querySelector('[data-setup-ir][aria-checked="true"]')?.dataset.setupIr ||
    cur.ir_scratch ||
    "normal";
  const activeAf =
    document.querySelector('[data-setup-af][aria-checked="true"]')?.dataset.setupAf ||
    cur.af_mode ||
    "each-film";
  return {
    ...cur,
    backend:
      document.querySelector('[data-backend][aria-checked="true"]')?.dataset.backend ||
      document.querySelector('[data-init-backend][aria-checked="true"]')?.dataset.initBackend ||
      cur.backend,
    mock_scenario: ui.selMockScenario ? ui.selMockScenario.value : cur.mock_scenario,
    mock_fine_ms: ui.rngMockFine ? Number(ui.rngMockFine.value) : cur.mock_fine_ms,
    start_app: ui.chkStartApp ? ui.chkStartApp.checked : Boolean(cur.start_app),
    allow_hw: ui.chkAllowHw ? ui.chkAllowHw.checked : Boolean(cur.allow_hw),
    calibrate_on_connect: ui.chkInitCalibrate ? ui.chkInitCalibrate.checked : Boolean(cur.calibrate_on_connect),
    debug_mode: Boolean(cur.debug_mode),
    prescan_force: ui.chkPrescanForce ? ui.chkPrescanForce.checked : Boolean(cur.prescan_force),
    carrier_init: ui.chkCarrierInit ? ui.chkCarrierInit.checked : Boolean(cur.carrier_init),
    carrier: ui.selCarrier ? ui.selCarrier.value : cur.carrier,
    mask: activeMask,
    film: activeFilm,
    output_def: cur.output_def || "16base",
    resolution: activeRes,
    format: activeFormat,
    prescan_kind: ui.selPrescanKind ? ui.selPrescanKind.value : cur.prescan_kind,
    jpeg_quality: ui.rngSetupJpegQuality ? Number(ui.rngSetupJpegQuality.value) : (cur.jpeg_quality ?? 92),
    also_raw: ui.chkSetupAlsoRaw ? ui.chkSetupAlsoRaw.checked : Boolean(cur.also_raw),
    roll_id: parsedOrderId,
    order_id_str: formatOrderId(parsedOrderId, orderDigits),
    order_id_digits: orderDigits,
    roll: ui.inpSetupRoll ? ui.inpSetupRoll.value : cur.roll,
    request_user: ui.inpSetupRequestUser ? ui.inpSetupRequestUser.value : (cur.request_user || ""),
    camera: ui.inpSetupCamera ? ui.inpSetupCamera.value : (cur.camera || ""),
    lens: ui.inpSetupLens ? ui.inpSetupLens.value : (cur.lens || ""),
    film_stock: ui.inpSetupFilmStock ? ui.inpSetupFilmStock.value : (cur.film_stock || ""),
    folder_template: cur.folder_template || DEFAULT_FOLDER_TEMPLATE,
    af_mode: activeAf,
    focus_offset_001mm: cur.focus_offset_001mm || 0,
    active_format_id: cur.active_format_id || "16base",
    format_presets: cur.format_presets || [],
    mask_offset_x_001mm: cur.mask_offset_x_001mm || 0,
    mask_offset_y_001mm: cur.mask_offset_y_001mm || 0,
    roll_folder: cur.roll_folder || "",
    use_roll_subfolder: cur.use_roll_subfolder !== false,
    ir_scratch: activeIr,
    auto_lightexp: ui.chkSetupAutoExp ? ui.chkSetupAutoExp.checked : (cur.auto_lightexp !== false),
    manual_first_frame: ui.chkSetupManualAlign ? ui.chkSetupManualAlign.checked : Boolean(cur.manual_first_frame),
    frames: ui.inpMockFrames ? Math.max(1, Number(ui.inpMockFrames.value) || cur.frames || 6) : (cur.frames || 6),
    eject_at_end: ui.chkSetupEject ? ui.chkSetupEject.checked : Boolean(cur.eject_at_end),
    out_dir: cur.out_dir,
    afc_feed_full: ui.inpAfcFull ? (Number(ui.inpAfcFull.value) || 3810) : (cur.afc_feed_full || 3810),
    afc_feed_half: ui.inpAfcHalf ? (Number(ui.inpAfcHalf.value) || 1940) : (cur.afc_feed_half || 1940),
    fixed_feed_mode: Boolean(cur.fixed_feed_mode),
  };
}

function pushConfigUpdate(immediate = false) {
  if (!hasTauri()) return;
  resetAutoStartCountdownIfActive();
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

function frameCacheKey(film, adj, frontier = null, hasFine = false, frameShift = 0) {
  const fp = frontier ? { ...defaultFrontier(), ...frontier } : defaultFrontier();
  const c = (Number(adj.c) || 0).toFixed(2);
  const m = (Number(adj.m) || 0).toFixed(2);
  const y = (Number(adj.y) || 0).toFixed(2);
  const d = (Number(adj.d) || 0).toFixed(2);
  const cfgNow = appState.snap?.config;
  const geomTag = cfgNow
    ? `${cfgNow.mag_rate_pct || 100}%:${cfgNow.mask_offset_x_001mm || 0},${cfgNow.mask_offset_y_001mm || 0}`
    : "100%:0,0";
  return `${film}:${hasFine ? "H" : "P"}:${geomTag}:${frameShift || 0}:${c},${m},${y},${d}|${fp.scene},${fp.tone},${fp.highlight},${fp.shadow},${fp.hypertone},${fp.sharpness},${fp.grain_suppress},${fp.saturation},${fp.awb_high ? 1 : 0},${fp.skin_weight ? 1 : 0},${fp.green_shift ? 1 : 0},${fp.channel},${fp.monotone},${fp.rotate}`;
}

/* ---------------- Frame Image Rendering ---------------- */

function makeScaledCanvas(imageData, maxSide) {
  const src = document.createElement("canvas");
  src.width = imageData.width;
  src.height = imageData.height;
  src.getContext("2d").putImageData(imageData, 0, 0);

  const scale = Math.min(1, maxSide / Math.max(imageData.width, imageData.height));
  if (scale >= 0.99) return src;
  const dst = document.createElement("canvas");
  dst.width = Math.max(1, Math.round(imageData.width * scale));
  dst.height = Math.max(1, Math.round(imageData.height * scale));
  const ctx = dst.getContext("2d");
  ctx.imageSmoothingEnabled = true;
  ctx.imageSmoothingQuality = "medium";
  ctx.drawImage(src, 0, 0, dst.width, dst.height);
  return dst;
}

function storeRenderedFrame(frame, key, graded, keepFullInLoupe = true) {
  const thumbCanvas = makeScaledCanvas(graded.imageData, 220);
  const contactCanvas = makeScaledCanvas(graded.imageData, 960);
  appState.thumbCache.set(frame, { key, thumbCanvas, contactCanvas });
  if (keepFullInLoupe) {
    appState.loupeCache.delete(frame);
    appState.loupeCache.set(frame, { key, data: graded });
    // Keep at most 3 full-res frame buffers in RAM so hi-res 1440x960 scans stay snappy
    while (appState.loupeCache.size > 3) {
      const oldestKey = appState.loupeCache.keys().next().value;
      appState.loupeCache.delete(oldestKey);
    }
  }
}

async function ensureNeutralRendered(frame) {
  const snap = appState.snap;
  const f = snap?.frames.find((x) => x.frame === frame);
  if (!f || !f.has_image) return null;
  const film = snap.config.film;
  const fp = getFrameFrontier(f);
  const neutralKey = `${film}:${fp.rotate}:${f.frame_shift || 0}:${Boolean(f.has_fine_image)}`;
  const cachedNeutral = appState.neutralCache.get(frame);
  if (cachedNeutral && cachedNeutral.film === neutralKey) {
    return cachedNeutral.data;
  }
  try {
    const neutral = await api.renderFrame(frame, null, true, fp);
    appState.neutralCache.set(frame, { film: neutralKey, data: neutral });
    while (appState.neutralCache.size > 4) {
      const oldest = appState.neutralCache.keys().next().value;
      appState.neutralCache.delete(oldest);
    }
    return neutral;
  } catch (err) {
    console.error("render neutral failed:", err);
    return null;
  }
}

async function ensureFrameRendered(frame, force = false, needFullRes = false) {
  const snap = appState.snap;
  const f = snap?.frames.find((x) => x.frame === frame);
  if (!f || !f.has_image) return null;

  const film = snap.config.film;
  const fp = getFrameFrontier(f);
  const key = frameCacheKey(film, f.adjust, fp, Boolean(f.has_fine_image), f.frame_shift || 0);
  if (needFullRes) {
    const lc = appState.loupeCache.get(frame);
    if (!force && lc && lc.key === key) {
      return lc.data;
    }
  } else {
    const tc = appState.thumbCache.get(frame);
    if (!force && tc && tc.key === key) {
      return appState.loupeCache.get(frame)?.data || null;
    }
  }
  try {
    const graded = await api.renderFrame(frame, f.adjust, false, fp);
    storeRenderedFrame(frame, key, graded, needFullRes || frame === appState.selectedFrame);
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

  const fp = getFrameFrontier(f);
  const fKey = frameCacheKey(snap.config.film, f.adjust, fp, Boolean(f.has_fine_image), f.frame_shift || 0);
  const key = `${f.frame}|${fKey}|${f.state}|${loupe.showBefore}|${loupe.splitMode}`;
  if (!forceRender && appState.displayedKey === key && appState.loupeCache.get(f.frame)?.key === fKey) {
    return;
  }

  const epoch = ++appState.renderEpoch;
  const graded = await ensureFrameRendered(f.frame, forceRender, true);
  if (epoch !== appState.renderEpoch || !graded) return;
  let neutral = graded;
  if (loupe.showBefore || loupe.splitMode) {
    const fetchedNeutral = await ensureNeutralRendered(f.frame);
    if (epoch !== appState.renderEpoch) return;
    if (fetchedNeutral) neutral = fetchedNeutral;
  }

  appState.displayedKey = key;
  loupe.setFrameData({ graded, neutral, frameMeta: f });
  drawHistogram(ui.histCanvas, loupe.showBefore && !loupe.splitMode ? neutral : graded, ui.clipShadowPill, ui.clipHighlightPill);
  renderFilmstripView();
  if (appState.viewMode === "contact") {
    renderContactView();
  }
}

async function renderAllStaleThumbs() {
  if (appState.staleRenderRunning) {
    appState.staleRenderQueued = true;
    return;
  }
  appState.staleRenderRunning = true;
  try {
    do {
      appState.staleRenderQueued = false;
      const snap = appState.snap;
      if (!snap) break;
      const film = snap.config.film;
      // Render selected frame first, then remaining stale frames incrementally
      const frames = [...snap.frames];
      frames.sort((a, b) => (b.frame === appState.selectedFrame ? 1 : 0) - (a.frame === appState.selectedFrame ? 1 : 0));
      let changed = false;
      for (const f of frames) {
        if (!f.has_image) continue;
        const curSnap = appState.snap;
        if (!curSnap || curSnap.config.film !== film) break;
        const key = frameCacheKey(film, f.adjust, getFrameFrontier(f), Boolean(f.has_fine_image), f.frame_shift || 0);
        const cached = appState.thumbCache.get(f.frame);
        if (!cached || cached.key !== key) {
          await ensureFrameRendered(f.frame, true, f.frame === appState.selectedFrame);
          changed = true;
          // Paint progressively as each frame completes without blocking user input
          renderFilmstripView();
          if (appState.viewMode === "contact") renderContactView();
          if (f.frame === appState.selectedFrame) {
            refreshSelectedFrameDisplay(false);
          }
        }
      }
      if (changed) {
        renderFilmstripView();
        if (appState.viewMode === "contact") renderContactView();
      }
    } while (appState.staleRenderQueued);
  } finally {
    appState.staleRenderRunning = false;
  }
}

/* ---------------- Grading & Adjustments ---------------- */

function setHoldGradeUi(active) {
  appState.holdGrade = Boolean(active);
  if (ui.btnHoldGrade) {
    ui.btnHoldGrade.classList.toggle("active", appState.holdGrade);
    ui.btnHoldGrade.setAttribute("aria-pressed", String(appState.holdGrade));
  }
  if (ui.holdGradeDot) {
    ui.holdGradeDot.classList.toggle("hidden", !appState.holdGrade);
  }
  if (ui.gradingCard) {
    ui.gradingCard.classList.toggle("is-held", appState.holdGrade);
  }
}

async function flushHoldAdjustSync() {
  if (appState.holdSyncTimer !== null) {
    clearTimeout(appState.holdSyncTimer);
    appState.holdSyncTimer = null;
  }
  const pending = appState.holdSyncPending;
  appState.holdSyncPending = null;
  if (!pending) return;
  try {
    const count = await api.applyAdjustToAfter(pending.fromFrame, pending.adjust);
    if (count > 0) {
      renderAllStaleThumbs();
    }
  } catch (err) {
    console.error("apply_adjust_to_after failed:", err);
  }
}

function scheduleHoldAdjustSync(fromFrame, clamped, immediate = false) {
  // Optimistically mirror CMY/D onto subsequent tone-editable frames so badges & light table stay instant
  const snap = appState.snap;
  if (snap) {
    for (const slot of snap.frames) {
      if (slot.frame < fromFrame && isFrameToneEditable(slot)) {
        slot.adjust = { ...clamped };
        if (slot.state === "prescanned") {
          slot.state = "adjusting";
          slot.state_label = "adjusting";
        }
      }
    }
  }
  appState.holdSyncPending = { fromFrame, adjust: { ...clamped } };
  if (appState.holdSyncTimer !== null) {
    clearTimeout(appState.holdSyncTimer);
    appState.holdSyncTimer = null;
  }
  if (immediate) {
    return flushHoldAdjustSync();
  }
  appState.holdSyncTimer = window.setTimeout(() => {
    flushHoldAdjustSync();
  }, 80);
  return Promise.resolve();
}

async function flushAdjustIpcQueue() {
  if (appState.adjustIpcInFlight) return;
  appState.adjustIpcInFlight = true;
  try {
    while (appState.adjustIpcPending) {
      const { frameNum, clamped, fp, key } = appState.adjustIpcPending;
      appState.adjustIpcPending = null;
      const [metrics, graded] = await Promise.all([
        api.setFrameAdjust(frameNum, clamped),
        api.renderFrame(frameNum, clamped, false, fp),
      ]);
      const latest = appState.snap?.frames.find((x) => x.frame === frameNum);
      if (!latest) continue;
      latest.metrics = metrics;
      const latestKey = frameCacheKey(
        appState.snap.config.film,
        latest.adjust,
        getFrameFrontier(latest),
        Boolean(latest.has_fine_image),
        latest.frame_shift || 0
      );
      if (latestKey !== key) {
        continue;
      }
      storeRenderedFrame(frameNum, key, graded, frameNum === appState.selectedFrame);
      if (appState.selectedFrame === frameNum) {
        appState.displayedKey = `${frameNum}|${key}|${latest.state}|${loupe.showBefore}|${loupe.splitMode}`;
        updateDensityReadout(metrics);
        const neutral = (loupe.showBefore || loupe.splitMode)
          ? (appState.neutralCache.get(frameNum)?.data || graded)
          : graded;
        loupe.setFrameData({ graded, neutral, frameMeta: latest });
        drawHistogram(ui.histCanvas, loupe.showBefore && !loupe.splitMode ? neutral : graded, ui.clipShadowPill, ui.clipHighlightPill);
      }
      renderFilmstripView();
      if (appState.viewMode === "contact") renderContactView();
    }
  } catch (err) {
    console.error("set_frame_adjust failed:", err);
  } finally {
    appState.adjustIpcInFlight = false;
    if (appState.adjustIpcPending) {
      flushAdjustIpcQueue();
    }
  }
}

async function applyAdjustToSelected(nextAdj) {
  const snap = appState.snap;
  const f = getSelectedFrameDto();
  if (!snap || !isFrameToneEditable(f)) return;
  resetReviewExportCountdownIfActive();

  const clamped = {
    c: clampAdjLinear(nextAdj.c),
    m: clampAdjLinear(nextAdj.m),
    y: clampAdjLinear(nextAdj.y),
    d: clampAdjLinear(nextAdj.d),
  };

  // Optimistic local state update for instant 60fps smooth dragging
  const frameNum = f.frame;
  const film = snap.config.film;
  const fp = getFrameFrontier(f);
  const key = frameCacheKey(film, clamped, fp, Boolean(f.has_fine_image), f.frame_shift || 0);
  f.adjust = clamped;
  if (f.state === "prescanned") {
    f.state = "adjusting";
    f.state_label = "adjusting";
  }
  f.metrics = { ...(f.metrics || {}), density_rgb: computeAdjustDensityRgb(clamped) };
  updateInspectorControls(f);

  // When Hold is active, live-couple CMY/D edits onto all subsequent editable frames (`frame < frameNum`)
  if (appState.holdGrade) {
    scheduleHoldAdjustSync(frameNum, clamped, false);
  }

  // Coalesce continuous pointermove IPC calls so dragging never queues redundant renders
  appState.adjustIpcPending = { frameNum, clamped, fp, key };
  await flushAdjustIpcQueue();
}

async function applyFrontierToSelected(patch) {
  const snap = appState.snap;
  const f = getSelectedFrameDto();
  if (!snap || !isFrameToneEditable(f)) return;
  resetReviewExportCountdownIfActive();

  const nextFp = { ...getFrameFrontier(f), ...patch };
  // Automatically hold Contrast, Saturation, Effects & Fuji Green settings for the next frame!
  const patchKeys = Object.keys(patch);
  if (patchKeys.some((k) => k !== "rotate")) {
    const { rotate: _ignoredRot, ...lookOnly } = nextFp;
    appState.stickyLook = lookOnly;
  }
  const frameNum = f.frame;
  const film = snap.config.film;
  const adj = f.adjust;
  const key = frameCacheKey(film, adj, nextFp, Boolean(f.has_fine_image), f.frame_shift || 0);
  f.frontier = nextFp;
  if (f.state === "prescanned") {
    f.state = "adjusting";
    f.state_label = "adjusting";
  }
  updateFrontierControls(f);

  try {
    const neutralKey = `${film}:${nextFp.rotate}:${f.frame_shift || 0}:${Boolean(f.has_fine_image)}`;
    const needNeutral =
      (loupe.showBefore || loupe.splitMode) &&
      appState.neutralCache.get(frameNum)?.film !== neutralKey;
    const [savedFp, graded, neutral] = await Promise.all([
      api.setFrameFrontier(frameNum, nextFp),
      api.renderFrame(frameNum, adj, false, nextFp),
      needNeutral ? api.renderFrame(frameNum, null, true, nextFp) : Promise.resolve(null),
    ]);
    const latest = appState.snap?.frames.find((x) => x.frame === frameNum);
    if (!latest || frameCacheKey(appState.snap.config.film, latest.adjust, getFrameFrontier(latest), Boolean(latest.has_fine_image), latest.frame_shift || 0) !== key) {
      return;
    }
    latest.frontier = savedFp;
    storeRenderedFrame(frameNum, key, graded, frameNum === appState.selectedFrame);
    if (neutral) appState.neutralCache.set(frameNum, { film: neutralKey, data: neutral });

    if (appState.selectedFrame === frameNum) {
      appState.displayedKey = `${frameNum}|${key}|${latest.state}|${loupe.showBefore}|${loupe.splitMode}`;
      const curNeutral = (loupe.showBefore || loupe.splitMode)
        ? (appState.neutralCache.get(frameNum)?.data || graded)
        : graded;
      loupe.setFrameData({ graded, neutral: curNeutral, frameMeta: latest });
      drawHistogram(ui.histCanvas, loupe.showBefore && !loupe.splitMode ? curNeutral : graded, ui.clipShadowPill, ui.clipHighlightPill);
    }
    renderFilmstripView();
    if (appState.viewMode === "contact") renderContactView();
  } catch (err) {
    console.error("set_frame_frontier failed:", err);
  }
}

function rotateSelectedFrame(deltaDeg) {
  const f = getSelectedFrameDto();
  if (!isFrameToneEditable(f)) {
    // Fallback to client-side view rotation if frame is already locked
    loupe.rotate(deltaDeg);
    return;
  }
  const fp = getFrameFrontier(f);
  const nextDeg = ((fp.rotate + deltaDeg) % 360 + 360) % 360;
  applyFrontierToSelected({ rotate: nextDeg });
}

function bumpChannel(chan, delta) {
  const f = getSelectedFrameDto();
  if (!isFrameToneEditable(f)) return;
  const next = { ...f.adjust, [chan]: clampAdj(f.adjust[chan] + delta) };
  applyAdjustToSelected(next);
}

function resetChannel(chan) {
  const f = getSelectedFrameDto();
  if (!isFrameToneEditable(f)) return;
  const next = { ...f.adjust, [chan]: 0 };
  applyAdjustToSelected(next);
}

async function carryLookToNextFrame(nextFrameNum) {
  const nxt = appState.snap?.frames.find((x) => x.frame === nextFrameNum);
  if (!nxt || !isFrameEditable(nxt)) return;

  // Carry sticky Look/Tone/Effects/Fuji Green onto the next untouched frame (`prescanned`),
  // preserving its individual orientation and CMY/D! Never overwrite singularly adjusted frames.
  if (appState.stickyLook && nxt.state === "prescanned") {
    const curFp = getFrameFrontier(nxt);
    const mergedFp = { ...curFp, ...appState.stickyLook, rotate: curFp.rotate };
    await api.setFrameFrontier(nextFrameNum, mergedFp);
    nxt.frontier = mergedFp;
    nxt.state = "adjusting";
    nxt.state_label = "adjusting";
    updateInspectorPanel();
    refreshSelectedFrameDisplay(true);
  }
}

async function confirmFrameByNum(frameNum) {
  try {
    // Flush any pending debounced Hold propagation from prior CMY/D edits before confirming,
    // but NEVER supersede the next frame's (or any singularly adjusted frame's) settings on Enter.
    await flushHoldAdjustSync();

    const res = await api.confirmFrame(frameNum);
    if (res.confirmed && res.next_frame !== null && res.next_frame !== undefined) {
      selectFrame(res.next_frame);
      await carryLookToNextFrame(res.next_frame);
    }
  } catch (err) {
    console.error("confirm_frame failed:", err);
  }
}

async function passFrameByNum(frameNum) {
  try {
    resetReviewExportCountdownIfActive();
    const f = appState.snap?.frames?.find((x) => x.frame === frameNum);
    if (f && f.state === "passed") {
      await api.unpassFrame(frameNum);
      return;
    }
    const res = await api.passFrame(frameNum);
    if (res.confirmed && res.next_frame !== null && res.next_frame !== undefined) {
      selectFrame(res.next_frame);
      await carryLookToNextFrame(res.next_frame);
    }
  } catch (err) {
    console.error("pass_frame failed:", err);
  }
}

function getCurrentContactPageFrames() {
  const frames = appState.snap?.frames || [];
  const ordered = [...frames].reverse();
  const pageSize = 6;
  const totalPages = Math.max(1, Math.ceil(ordered.length / pageSize));
  const clampedPage = Math.max(0, Math.min(appState.contactPage, totalPages - 1));
  return {
    slice: ordered.slice(clampedPage * pageSize, (clampedPage + 1) * pageSize),
    page: clampedPage,
    totalPages,
  };
}

function toggleBatchPassFrame(frameNum) {
  const f = appState.snap?.frames?.find((x) => x.frame === frameNum);
  if (!f || f.state === "skipped") return;
  if (f.state === "passed") {
    resetReviewExportCountdownIfActive();
    api.unpassFrame(frameNum).catch((err) => console.error("unpass_frame failed:", err));
    return;
  }
  if (f.state === "done" || f.state === "queued" || f.state === "scanning") {
    if (isFramePassable(f)) {
      passFrameByNum(frameNum);
    }
    return;
  }
  if (appState.batchPassSet.has(frameNum)) {
    appState.batchPassSet.delete(frameNum);
  } else {
    appState.batchPassSet.add(frameNum);
  }
  renderContactView();
}

function toggleBatchPassPage() {
  const { slice } = getCurrentContactPageFrames();
  const editable = slice.filter((f) => isFrameEditable(f));
  if (editable.length === 0) return;
  const allStaged = editable.every((f) => appState.batchPassSet.has(f.frame));
  for (const f of editable) {
    if (allStaged) appState.batchPassSet.delete(f.frame);
    else appState.batchPassSet.add(f.frame);
  }
  renderContactView();
}

async function confirmCurrentContactBatch() {
  try {
    await flushHoldAdjustSync();
    const { slice, page, totalPages } = getCurrentContactPageFrames();
    const items = [];
    for (const f of slice) {
      if (isFrameEditable(f) || f.state === "passed") {
        items.push({
          frame: f.frame,
          pass: appState.batchPassSet.has(f.frame) || f.state === "passed",
        });
      }
    }
    if (items.length === 0) return;
    await api.confirmBatchFrames(items);
    for (const it of items) {
      appState.batchPassSet.delete(it.frame);
    }
    if (page < totalPages - 1) {
      appState.contactPage = page + 1;
    }
    renderContactView();
  } catch (err) {
    console.error("confirm_batch_frames failed:", err);
  }
}

async function rotateAllRemainingFrames(deltaDeg = 90) {
  try {
    resetReviewExportCountdownIfActive();
    const count = await api.rotateAllRemaining(deltaDeg);
    if (count > 0) {
      await renderAllStaleThumbs();
      refreshSelectedFrameDisplay(true);
    }
  } catch (err) {
    console.error("rotate_all_remaining failed:", err);
  }
}

function selectNextEditableFrame() {
  const snap = appState.snap;
  if (!snap || snap.frames.length === 0) return;
  if (snap.waiting_for) {
    selectFrame(snap.waiting_for);
    return;
  }
  const ordered = [...snap.frames].reverse();
  const curIdx = ordered.findIndex((f) => f.frame === appState.selectedFrame);
  for (let i = 1; i <= ordered.length; i++) {
    const cand = ordered[(Math.max(0, curIdx) + i) % ordered.length];
    if (isFrameEditable(cand)) {
      selectFrame(cand.frame);
      return;
    }
  }
}

function cycleSharpness() {
  const f = getSelectedFrameDto();
  if (!isFrameToneEditable(f)) return;
  const order = [0, 1, 2, 3, -3, -2, -1];
  const cur = getFrameFrontier(f).sharpness || 0;
  const idx = order.indexOf(cur);
  const next = order[(idx >= 0 ? idx + 1 : 0) % order.length];
  applyFrontierToSelected({ sharpness: next });
}

function cycleMonotone() {
  const f = getSelectedFrameDto();
  if (!isFrameToneEditable(f)) return;
  const order = ["off", "bw", "sepia1", "sepia2"];
  const cur = getFrameFrontier(f).monotone || "off";
  const next = order[(order.indexOf(cur) + 1) % order.length];
  applyFrontierToSelected({ monotone: next });
}

function cycleTonePreset() {
  const f = getSelectedFrameDto();
  if (!isFrameToneEditable(f)) return;
  const order = ["standard", "soft", "hard", "highlight-soft", "shadow-soft", "rp-tone"];
  const cur = getFrameFrontier(f).tone || "standard";
  const next = order[(order.indexOf(cur) + 1) % order.length];
  applyFrontierToSelected({ tone: next });
}

async function resetFullAutoCorrection() {
  const f = getSelectedFrameDto();
  if (!isFrameToneEditable(f)) return;
  await applyAdjustToSelected({ c: 0, m: 0, y: 0, d: 0 });
  await applyFrontierToSelected(defaultFrontier());
}

function selectFrame(frameNum, openLoupe = false) {
  if (!appState.snap) return;
  const target = appState.snap.frames.find((f) => f.frame === frameNum);
  if (!target) return;
  appState.selectedFrame = frameNum;

  // Keep 6-up page synced with selected frame (works for arbitrary frame numbers)
  const ordered = [...appState.snap.frames].reverse();
  const revIdx = ordered.findIndex((f) => f.frame === frameNum);
  appState.contactPage = revIdx >= 0 ? Math.floor(revIdx / 6) : 0;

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
  // Reverse scan order: Left = previous in reverse list (higher frame #), Right = next (lower frame #)
  if (!appState.snap || appState.snap.frames.length === 0) return;
  const ordered = [...appState.snap.frames].reverse();
  const curIdx = ordered.findIndex((f) => f.frame === appState.selectedFrame);
  const idx = curIdx >= 0 ? curIdx : 0;
  const nextIdx = direction === "left" ? Math.max(0, idx - 1) : Math.min(ordered.length - 1, idx + 1);
  if (nextIdx !== idx) selectFrame(ordered[nextIdx].frame);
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
  const snap = appState.snap;
  const hasFrames = Boolean(snap && snap.frames.length > 0 && snap.prescanned_count > 0);
  const isAligningNow = Boolean(snap && snap.roll_stage === "aligning_frame");
  const showInit = Boolean(!snap || (!snap.initialized && !hasFrames));
  const showSetup = Boolean(snap && snap.initialized && (!hasFrames || isAligningNow));

  ui.initScreen.classList.toggle("hidden", !showInit);
  ui.rollSetupStage.classList.toggle("hidden", !showSetup);
  ui.loupeView.classList.toggle("hidden", !hasFrames || isAligningNow || appState.viewMode !== "loupe");
  ui.contactView.classList.toggle("hidden", !hasFrames || isAligningNow || appState.viewMode !== "contact");

  if (showSetup && snap) {
    const isAligning = snap.roll_stage === "aligning_frame";
    const waitingOrIntaking =
      snap.roll_stage === "waiting_for_film" ||
      snap.roll_stage === "film_in" ||
      snap.roll_stage === "prescanning";
    ui.setupConfigCard.classList.toggle("hidden", waitingOrIntaking || isAligning);
    ui.insertFilmCard.classList.toggle("hidden", !waitingOrIntaking);
    if (ui.alignFrameCard) {
      ui.alignFrameCard.classList.toggle("hidden", !isAligning);
    }
  }
}

function renderFilmstripView() {
  const snap = appState.snap;
  if (!snap) return;
  if (ui.filmstripDxPill) {
    const dxBadge = snap.roll_dx?.badge ? snap.roll_dx.badge : "";
    if (dxBadge) {
      ui.filmstripDxPill.textContent = dxBadge;
      ui.filmstripDxPill.classList.remove("hidden");
    } else {
      ui.filmstripDxPill.classList.add("hidden");
    }
  }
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
    batchPassSet: appState.batchPassSet,
    onSelect: (f) => selectFrame(f),
    onOpenLoupe: (f) => selectFrame(f, true),
    onConfirm: (f) => confirmFrameByNum(f),
    onPass: (f) => passFrameByNum(f),
    onUnpass: (f) => api.unpassFrame(f),
    onToggleBatchPass: (f) => toggleBatchPassFrame(f),
  });
}

function updateBipolarTrack(chan, val) {
  const row = document.querySelector(`.cmyd-row[data-chan="${chan}"]`);
  if (!row) return;
  const track = row.querySelector(".bipolar-track");
  const fill = row.querySelector(".track-fill");
  const thumb = row.querySelector(".track-thumb");
  const valEl = row.querySelector(".chan-val");

  const n = Number(val) || 0;
  const pct = ((n + 10) / 20) * 100;
  thumb.style.left = `${pct}%`;
  if (n >= 0) {
    fill.style.left = "50%";
    fill.style.width = `${(n / 10) * 50}%`;
  } else {
    fill.style.left = `${pct}%`;
    fill.style.width = `${(-n / 10) * 50}%`;
  }
  track.dataset.sign = n < -0.005 ? "neg" : n > 0.005 ? "pos" : "zero";
  track.setAttribute("aria-valuenow", String(n));
  valEl.textContent = formatAdjValue(n);
  valEl.classList.toggle("nonzero", Math.abs(n) >= 0.005);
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

function updateFrontierControls(f) {
  if (!ui.frontierCard) return;
  const fp = getFrameFrontier(f);
  if (ui.lblFrScene) ui.lblFrScene.textContent = fp.scene;
  document.querySelectorAll("[data-fr-scene]").forEach((b) => {
    b.setAttribute("aria-checked", String(b.dataset.frScene === fp.scene));
  });
  if (ui.selFrTone) ui.selFrTone.value = fp.tone;
  if (ui.selFrChannel) ui.selFrChannel.value = fp.channel;
  if (ui.rngFrHi) ui.rngFrHi.value = String(fp.highlight);
  if (ui.lblFrHi) ui.lblFrHi.textContent = formatSigned(fp.highlight);
  if (ui.rngFrSh) ui.rngFrSh.value = String(fp.shadow);
  if (ui.lblFrSh) ui.lblFrSh.textContent = formatSigned(fp.shadow);
  if (ui.rngFrSat) ui.rngFrSat.value = String(fp.saturation);
  if (ui.lblFrSat) ui.lblFrSat.textContent = formatSigned(fp.saturation);
  if (ui.rngFrSharp) ui.rngFrSharp.value = String(fp.sharpness);
  if (ui.lblFrSharp) ui.lblFrSharp.textContent = formatSharpness(fp.sharpness);
  if (ui.selFrHt) ui.selFrHt.value = fp.hypertone;
  if (ui.selFrMono) ui.selFrMono.value = fp.monotone;
  if (ui.chkFrAwbHigh) ui.chkFrAwbHigh.checked = Boolean(fp.awb_high);
  if (ui.chkFrSkin) ui.chkFrSkin.checked = fp.skin_weight !== false;
  if (ui.chkFrGreen) ui.chkFrGreen.checked = fp.green_shift !== false;
  if (ui.lblFrRot) ui.lblFrRot.textContent = `${fp.rotate || 0}°`;
  updateFramePosControls(f);
}

function updateInspectorControls(f) {
  const adj = f ? f.adjust : { c: 0, m: 0, y: 0, d: 0 };
  updateBipolarTrack("c", adj.c);
  updateBipolarTrack("m", adj.m);
  updateBipolarTrack("y", adj.y);
  updateBipolarTrack("d", adj.d);
  updateDensityReadout(f?.metrics);
  updateFrontierControls(f);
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
    if (ui.frontierCard) ui.frontierCard.classList.add("disabled");
    ui.keypadCard.classList.add("disabled");
    ui.btnConfirmFrame.disabled = true;
    if (ui.btnPassFrame) ui.btnPassFrame.disabled = true;
    updateInspectorControls(null);
    return;
  }

  ui.inspFrameNum.textContent = `F${String(f.frame).padStart(2, "0")}`;
  const fnsPart = f.fns_label ? `#${f.fns_label} · ` : "";
  if (snap.discovered_frames !== null && snap.discovered_frames !== undefined) {
    const pos = [...snap.frames].reverse().findIndex((x) => x.frame === f.frame) + 1;
    ui.inspFrameOf.textContent = `(${fnsPart}${pos} of ${n} found)`;
  } else {
    ui.inspFrameOf.textContent = f.fns_label ? `(#${f.fns_label} · prescanning…)` : "(prescanning…)";
  }
  ui.inspFrameState.className = `pill pill-${stateTone(f.state)}`;
  ui.inspFrameState.textContent = shortState(f.state);

  const inAdjustPhase = snap.phase === "adjusting" && snap.roll_stage !== "exporting";
  const toneEditable = inAdjustPhase && isFrameToneEditable(f);
  const posEditable = inAdjustPhase && snap.roll_stage === "adjusting" && isFramePositionEditable(f);
  const canPass = inAdjustPhase && isFramePassable(f) && f.state !== "passed";
  const canUnpass = inAdjustPhase && f.state === "passed" && isFramePassable(f);
  const showNotice = inAdjustPhase && !posEditable && f.state !== "pending";

  ui.inspLockNotice.classList.toggle("hidden", !showNotice);
  if (ui.inspLockNotice && showNotice) {
    if (toneEditable) {
      ui.inspLockNotice.textContent = t("insp.tone_only_notice");
      ui.inspLockNotice.title = t("insp.tone_only_notice_tip");
    } else {
      ui.inspLockNotice.textContent =
        f.state === "passed"
          ? "Passed (reversible) — Space to undo."
          : f.state === "skipped"
            ? "Skipped — scanner has passed this frame."
            : "Confirmed & locked for fine scan.";
      ui.inspLockNotice.title =
        f.state === "passed"
          ? "Passed (reversible) — press Space or Undo PASS to restore before export."
          : f.state === "skipped"
            ? "Skipped — scanner has passed this frame."
            : "Confirmed & locked for fine scan. Select an unconfirmed frame to adjust.";
    }
  }
  ui.gradingCard.classList.toggle("disabled", !toneEditable);
  if (ui.frontierCard) ui.frontierCard.classList.toggle("disabled", !toneEditable);
  ui.keypadCard.classList.toggle("disabled", !toneEditable && !canUnpass);
  ui.btnConfirmFrame.disabled = !posEditable;
  if (ui.btnPassFrame) {
    ui.btnPassFrame.disabled = !(canPass || canUnpass);
    ui.btnPassFrame.classList.toggle("is-unpass", canUnpass);
    const lbl = ui.btnPassFrame.querySelector("span");
    if (lbl) lbl.textContent = canUnpass ? "Undo PASS" : t("insp.pass");
  }
  ui.btnPasteAdj.disabled = !toneEditable || !appState.clipboard;

  updateInspectorControls(f);
}

function updateStepper(snap) {
  const steps = document.querySelectorAll(".stepper .step");
  const idxMap = { init: 0, setup: 1, adjust: 2, done: 3 };
  let current = 0;
  if (snap.roll_stage === "complete" || (snap.phase === "finished" && snap.done_count > 0)) {
    current = 3;
  } else if (
    snap.phase === "adjusting" ||
    snap.roll_stage === "adjusting" ||
    snap.roll_stage === "reviewing" ||
    snap.roll_stage === "exporting"
  ) {
    current = 2;
  } else if (snap.initialized) {
    current = 1;
  } else {
    current = 0;
  }

  steps.forEach((el) => {
    const i = idxMap[el.dataset.step];
    el.classList.remove("active", "done");
    if (current === 3) {
      el.classList.add("done");
    } else if (i < current) {
      el.classList.add("done");
    } else if (i === current) {
      el.classList.add("active");
    }
  });
}

function updateInitScreen(snap) {
  const cfg = snap.config;
  const isUsb = cfg.backend === "usb";
  const hwReady = !isUsb || cfg.allow_hw;

  // Sync init backend selector & startup calibration toggle
  document.querySelectorAll("[data-init-backend]").forEach((b) => {
    b.setAttribute("aria-checked", String(b.dataset.initBackend === cfg.backend));
    b.disabled = snap.busy;
  });
  if (ui.chkInitCalibrate) {
    ui.chkInitCalibrate.checked = Boolean(cfg.calibrate_on_connect);
    ui.chkInitCalibrate.disabled = snap.busy;
  }

  // Overall status pill
  if (snap.carrier_link_error) {
    ui.initStatusPill.className = "pill pill-crimson";
    ui.initStatusPill.textContent = t("status.carrier_fault");
  } else if (snap.initialized) {
    ui.initStatusPill.className = "pill pill-emerald";
    ui.initStatusPill.textContent = snap.resumed_session ? t("status.session_resumed") : t("status.scanner_ready");
  } else if (snap.busy) {
    ui.initStatusPill.className = "pill pill-amber";
    ui.initStatusPill.textContent = t("status.starting");
  } else if (snap.connected) {
    ui.initStatusPill.className = "pill pill-sky";
    ui.initStatusPill.textContent = t("safety.readonly");
  } else if (snap.stage === "Loader") {
    ui.initStatusPill.className = "pill pill-amber";
    ui.initStatusPill.textContent = "Loader";
  } else {
    ui.initStatusPill.className = "pill pill-muted";
    ui.initStatusPill.textContent = t("status.disconnected");
  }

  // Fault / error callout
  if (snap.carrier_link_error) {
    ui.initFaultCallout.textContent =
      "Carrier serial-link error (0x14b4): remove and firmly re-seat the film carrier until latched, then reconnect.";
    ui.initFaultCallout.classList.remove("hidden");
  } else if (!snap.busy && snap.status_kind === "error") {
    ui.initFaultCallout.textContent = snap.status;
    ui.initFaultCallout.classList.remove("hidden");
  } else {
    ui.initFaultCallout.classList.add("hidden");
  }

  // Windows-only one-click WinUSB driver card
  if (ui.safetyWinDriverRow) {
    ui.safetyWinDriverRow.classList.toggle("hidden", snap.platform !== "windows");
  }
  if (ui.btnSafetyRepairDriver) {
    ui.btnSafetyRepairDriver.disabled = snap.busy;
  }
  if (ui.winDriverCard) {
    const drv = snap.platform === "windows" && isUsb ? snap.driver_status : null;
    const isConnectErr = !snap.connected && !snap.busy && snap.status_kind === "error";
    const showCard = Boolean(
      drv && !snap.connected && (drv.state !== "ready" || isConnectErr)
    );
    ui.winDriverCard.classList.toggle("hidden", !showCard);
    if (showCard && drv) {
      const ready = drv.state === "ready";
      const installing = drv.state === "installing";
      ui.winDriverCard.classList.toggle("ready", ready);
      ui.winDriverLed.className = installing
        ? "led led-info led-pulse"
        : ready
          ? "led led-ok"
          : "led led-warn";
      ui.winDriverPill.className = installing
        ? "pill pill-sky"
        : ready
          ? "pill pill-emerald"
          : "pill pill-amber";
      ui.winDriverPill.textContent = installing
        ? "Installing…"
        : ready
          ? "WinUSB Ready"
          : drv.state === "wrong_driver"
            ? "Driver Override"
            : "Setup Needed";
      ui.winDriverMsg.textContent = drv.message || "";
      if (drv.detail) {
        ui.winDriverDetail.textContent = drv.detail;
        ui.winDriverDetail.classList.remove("hidden");
      } else {
        ui.winDriverDetail.textContent = "";
        ui.winDriverDetail.classList.add("hidden");
      }
      ui.btnInstallWinDriver.disabled = snap.busy || installing || !drv.installer_available;
      ui.btnInstallWinDriver.textContent = installing
        ? t("stage1.btn_installing_driver")
        : ready
          ? t("stage1.btn_repair_driver")
          : t("stage1.btn_install_driver");
      ui.btnRefreshWinDriver.disabled = snap.busy || installing;
    }
  }

  if (ui.initMaskRow) {
    ui.initMaskRow.classList.toggle("hidden", Boolean(snap?.carrier?.is_mfc));
  }
  // Row 1: Link & State Check
  if (snap.connected) {
    ui.initLedLink.className = "led led-ok";
    ui.initBadgeLink.className = "pill pill-emerald";
    ui.initBadgeLink.textContent = snap.resumed_session ? "Resumed" : "OK";
    ui.initDescLink.textContent = snap.usb_speed
      ? `Application running (${snap.usb_speed}).`
      : "Application firmware online.";
  } else if (snap.busy) {
    ui.initLedLink.className = "led led-info led-pulse";
    ui.initBadgeLink.className = "pill pill-sky";
    ui.initBadgeLink.textContent = "Running…";
    ui.initDescLink.textContent = snap.status;
  } else if (snap.stage === "Loader") {
    ui.initLedLink.className = "led led-warn";
    ui.initBadgeLink.className = "pill pill-amber";
    ui.initBadgeLink.textContent = "Loader";
    ui.initDescLink.textContent =
      "Scanner is in Loader stage; enable auto-boot in Safety popover or reconnect.";
  } else {
    ui.initLedLink.className = "led led-off";
    ui.initBadgeLink.className = "pill pill-muted";
    ui.initBadgeLink.textContent = "Ready";
    ui.initDescLink.textContent = isUsb
      ? `Opens SP500 over ${snap.usb_label || "USB"} (04CB:6121), boots firmware if needed, and checks live state.`
      : "Connects to the simulated SP500 scanner to test the full darkroom workflow.";
  }

  // Row 2: Initialize / Resume & Optional Calibration
  if (snap.carrier_link_error) {
    ui.initLedPrep.className = "led led-error led-pulse";
    ui.initBadgePrep.className = "pill pill-crimson";
    ui.initBadgePrep.textContent = "Link Error";
    ui.initDescPrep.textContent = "Carrier link error (0x14b4) blocked initialization.";
  } else if (snap.initialized) {
    ui.initLedPrep.className = "led led-ok";
    ui.initBadgePrep.className = "pill pill-emerald";
    ui.initBadgePrep.textContent = snap.calibrated_this_session ? "Calibrated ✓" : "Ready";
    const cName = snap.carrier?.ready ? snap.carrier.kind_name : "Scanner";
    ui.initDescPrep.textContent = snap.resumed_session
      ? `${cName} resumed from active session without re-initializing.`
      : `${cName} initialized${snap.calibrated_this_session ? " & white-calibrated" : ""}.`;
  } else if (snap.busy) {
    ui.initLedPrep.className = "led led-info led-pulse";
    ui.initBadgePrep.className = "pill pill-amber";
    ui.initBadgePrep.textContent = "Running…";
    ui.initDescPrep.textContent = snap.status;
  } else if (snap.connected && !hwReady) {
    ui.initLedPrep.className = "led led-warn";
    ui.initBadgePrep.className = "pill pill-amber";
    ui.initBadgePrep.textContent = "Read-Only";
    ui.initDescPrep.textContent = "Connected in read-only mode. Enable “Allow hardware commands” in the Safety popover to initialize.";
  } else {
    ui.initLedPrep.className = "led led-off";
    ui.initBadgePrep.className = "pill pill-muted";
    ui.initBadgePrep.textContent = cfg.calibrate_on_connect ? "+ Calibrate" : "Automatic";
    ui.initDescPrep.textContent = cfg.calibrate_on_connect
      ? "Initializes or resumes the scanner, then runs White Calibration (0x311a)."
      : "Resumes seamlessly if already powered on, or powers on carrier & initializes from scratch.";
  }

  // Live startup step pills (shown ONLY in Debug Mode)
  const isDebug = Boolean(snap.config.debug_mode);
  const steps = snap.handshake_steps || [];
  ui.initStepsStrip.classList.toggle("hidden", !isDebug || steps.length === 0);
  if (isDebug && steps.length > 0) {
    ui.initStepsStrip.innerHTML = "";
    for (const st of steps) {
      const tone =
        st.outcome === "OK"
          ? "emerald"
          : st.outcome === "FAILED"
            ? "crimson"
            : st.outcome === "PARTIAL"
              ? "amber"
              : "muted";
      const pill = document.createElement("span");
      pill.className = `pill pill-${tone} mono`;
      pill.textContent = `${st.id} ${st.outcome}`;
      pill.title = `${st.title}${st.detail ? `\n${st.detail}` : ""}`;
      ui.initStepsStrip.appendChild(pill);
    }
  }

  // Single unified primary action button
  if (snap.busy) {
    ui.btnInitPrimary.disabled = true;
    ui.btnInitPrimaryLabel.textContent = t("stage1.btn_connecting");
  } else if (snap.connected && !snap.initialized && hwReady) {
    ui.btnInitPrimary.disabled = false;
    ui.btnInitPrimaryLabel.textContent = t("stage1.btn_connect");
  } else {
    ui.btnInitPrimary.disabled = false;
    ui.btnInitPrimaryLabel.textContent = t("stage1.btn_connect");
  }
}

function updateRollSetupStage(snap) {
  const cfg = snap.config;
  const locked = Boolean(snap.roll_settings_locked) || snap.busy || snap.phase === "adjusting";

  // Ready badge (reflects session resume / calibration state cleanly)
  if (snap.resumed_session && snap.calibrated_this_session) {
    ui.setupReadyPill.className = "pill pill-emerald";
    ui.setupReadyPill.textContent = "Resumed • Calibrated ✓";
  } else if (snap.resumed_session) {
    ui.setupReadyPill.className = "pill pill-sky";
    ui.setupReadyPill.textContent = "Session Resumed ✓";
  } else if (snap.calibrated_this_session) {
    ui.setupReadyPill.className = "pill pill-emerald";
    ui.setupReadyPill.textContent = "Ready • Calibrated ✓";
  } else if (snap.calib_requested) {
    ui.setupReadyPill.className = "pill pill-amber";
    ui.setupReadyPill.textContent = "Ready (Calibration Suggested)";
  } else if (snap.carrier?.is_mfc) {
    const mName = snap.carrier.mfc_mask_name || "No mask";
    const sTxt = snap.carrier.mfc_stage_seated ? "Stage Seated" : "Stage Pulled Out";
    ui.setupReadyPill.className = snap.carrier.mfc_scan_ready ? "pill pill-emerald" : "pill pill-amber";
    ui.setupReadyPill.textContent = `MFC-10AR · ${mName} · ${sTxt}`;
  } else if (snap.carrier?.ready) {
    ui.setupReadyPill.className = "pill pill-emerald";
    ui.setupReadyPill.textContent = `${snap.carrier.kind_name} Ready`;
  } else {
    ui.setupReadyPill.className = "pill pill-emerald";
    ui.setupReadyPill.textContent = "Scanner Ready";
  }

  // Error callout if a previous attempt timed out / refused
  if (!snap.busy && snap.status_kind === "error" && snap.roll_stage === "idle" && !isCarrierLocked(snap)) {
    ui.setupErrorCallout.textContent = snap.status;
    ui.setupErrorCallout.classList.remove("hidden");
  } else {
    ui.setupErrorCallout.classList.add("hidden");
  }

  // Live Carrier Health & Jam Recovery Card
  const activeErrors = snap.active_errors || [];
  const topErr = activeErrors.length > 0 ? activeErrors[activeErrors.length - 1] : null;
  const recStage = snap.carrier_recovery_stage || "none";
  const hardBlocked = isCarrierHardBlocked(snap);
  const showRecovery = recStage !== "none" || Boolean(topErr);
  if (ui.carrierRecoveryCard) {
    ui.carrierRecoveryCard.classList.toggle("hidden", !showRecovery);
    if (showRecovery) {
      ui.carrierRecoveryCard.classList.remove("state-error", "state-sync", "state-ready");
      if (ui.carrierRecoverySteps) {
        ui.carrierRecoverySteps.classList.toggle("hidden", recStage === "none");
        const activeStep =
          recStage === "film_stuck"
            ? 1
            : recStage === "carrier_removed"
              ? 2
              : recStage === "syncing"
                ? 3
                : recStage === "ready_to_confirm"
                  ? 4
                  : 0;
        ui.carrierRecoverySteps.querySelectorAll("[data-rec-step]").forEach((el) => {
          const n = Number(el.dataset.recStep || 0);
          el.classList.toggle("done", activeStep > 0 && n < activeStep);
          el.classList.toggle("active", activeStep > 0 && n === activeStep);
        });
      }
      const maskLabel = cfg.mask === "135h" ? t("mask.half_card") : cfg.mask === "135xpan" ? t("mask.xpan_card") : t("mask.full_card");
      if (recStage === "syncing") {
        ui.carrierRecoveryCard.classList.add("state-sync");
        ui.carrierRecoveryLed.className = "led led-info led-pulse";
        ui.carrierRecoveryCode.className = "pill pill-sky mono";
        ui.carrierRecoveryCode.textContent = topErr ? topErr.error_id : "I-SP-7214";
        ui.carrierRecoveryTitle.textContent = t("carrier.syncing_title");
        ui.carrierRecoveryAction.textContent = t("carrier.syncing_action");
      } else if (recStage === "film_stuck") {
        ui.carrierRecoveryCard.classList.add("state-error");
        ui.carrierRecoveryLed.className = "led led-error led-pulse";
        ui.carrierRecoveryCode.className = "pill pill-crimson mono";
        ui.carrierRecoveryCode.textContent = topErr ? `${topErr.error_id} (${topErr.code_hex})` : "W-SP-7040 (0x13ee)";
        ui.carrierRecoveryTitle.textContent = t("carrier.stuck_title");
        ui.carrierRecoveryAction.textContent = topErr ? `${topErr.title} — ${t("carrier.stuck_action")}` : t("carrier.stuck_action");
      } else if (recStage === "carrier_removed") {
        ui.carrierRecoveryCard.classList.add("state-error");
        ui.carrierRecoveryLed.className = "led led-error led-pulse";
        ui.carrierRecoveryCode.className = "pill pill-crimson mono";
        ui.carrierRecoveryCode.textContent = topErr ? `${topErr.error_id} (${topErr.code_hex})` : "E-SP-7074 (0x14b4)";
        ui.carrierRecoveryTitle.textContent = topErr ? topErr.title : t("carrier.removed_title");
        ui.carrierRecoveryAction.textContent = topErr ? topErr.action : t("carrier.removed_action");
      } else if (recStage === "ready_to_confirm") {
        ui.carrierRecoveryCard.classList.add("state-ready");
        ui.carrierRecoveryLed.className = "led led-ok";
        ui.carrierRecoveryCode.className = "pill pill-emerald mono";
        ui.carrierRecoveryCode.textContent = "0xb105 READY";
        ui.carrierRecoveryTitle.textContent = t("carrier.ready_title");
        ui.carrierRecoveryAction.textContent = t("carrier.ready_action", { mask: maskLabel });
      } else if (topErr) {
        ui.carrierRecoveryCard.classList.add("state-error");
        ui.carrierRecoveryLed.className = "led led-warn";
        ui.carrierRecoveryCode.className = "pill pill-amber mono";
        ui.carrierRecoveryCode.textContent = `${topErr.error_id} (${topErr.code_hex})`;
        ui.carrierRecoveryTitle.textContent = topErr.title;
        ui.carrierRecoveryAction.textContent = topErr.action;
      }
      const isMfcRec = Boolean(snap.carrier?.is_mfc);
      const blockReidentify = snap.busy || Boolean(snap.film_detected) || recStage === "film_stuck" || recStage === "syncing";
      if (ui.btnReidentifyCalib) {
        ui.btnReidentifyCalib.disabled = blockReidentify || (isMfcRec && !snap.carrier?.mfc_calib_ready);
      }
      if (ui.btnReidentifyOnly) {
        ui.btnReidentifyOnly.textContent =
          recStage === "carrier_removed"
            ? t("carrier.wait_reidentify")
            : recStage !== "none"
              ? t("carrier.confirm_normal")
              : t("carrier.reidentify_only");
        ui.btnReidentifyOnly.disabled = blockReidentify;
      }
      const mockDebug = cfg.backend === "mock" && Boolean(cfg.debug_mode);
      if (ui.btnRecoveryMockRemove) {
        ui.btnRecoveryMockRemove.classList.toggle("hidden", !mockDebug || recStage !== "film_stuck");
        ui.btnRecoveryMockRemove.disabled = snap.busy;
      }
      if (ui.btnRecoveryMockReinstall) {
        ui.btnRecoveryMockReinstall.classList.toggle("hidden", !mockDebug || recStage !== "carrier_removed");
        ui.btnRecoveryMockReinstall.disabled = snap.busy;
      }
    }
  }

  // Sync Stage 2 Scanning Mask tiles + dynamic resolution labels
  const isMfc = Boolean(snap.carrier?.is_mfc);
  const selMask = cfg.mask || "135f";
  const activeMask = snap.active_mask || "135f";
  const isHalf = selMask === "135h";
  const isXpan = selMask === "135xpan";
  const maskNeedsApply = !isMfc && physicalMask(selMask) !== physicalMask(activeMask);
  if (ui.setupMaskGrid) {
    ui.setupMaskGrid.classList.toggle("hidden", isMfc);
  }
  document.querySelectorAll("[data-setup-mask]").forEach((b) => {
    b.setAttribute("aria-checked", String(b.dataset.setupMask === selMask));
    b.disabled = locked || isMfc;
  });
  if (ui.setupMaskActivePill) {
    if (isMfc) {
      ui.setupMaskActivePill.textContent = `MFC-10AR: ${snap.carrier.mfc_mask_name || "No mask"}`;
      ui.setupMaskActivePill.className = snap.carrier.mfc_scan_ready ? "pill pill-emerald mono" : "pill pill-amber mono";
    } else {
      ui.setupMaskActivePill.textContent = `Scanner: ${maskShortLabel(activeMask)}`;
      ui.setupMaskActivePill.className = maskNeedsApply ? "pill pill-amber mono" : "pill pill-emerald mono";
    }
  }
  if (ui.setupMaskNote) {
    if (snap.carrier?.is_mfc) {
      ui.setupMaskNote.textContent = snap.carrier.mfc_calib_ready
        ? `MFC-10AR ready for white calibration (mode 2, holder removed / cal plate installed).`
        : `MFC-10AR auto-detects mask (${snap.carrier.mfc_mask_name || "unknown"}). To calibrate, remove the film holder (or insert the calibration plate).`;
    } else {
      ui.setupMaskNote.textContent = maskNeedsApply
        ? `Selected ${maskShortLabel(selMask)} requires physical ${physicalMask(selMask) === "135h" ? "135 Half" : "135 Full"} mask (scanner calibrated for ${maskShortLabel(activeMask)}). Keep carrier empty and click Apply Mask & Calibrate.`
        : isXpan
          ? "Active mode: 135 XPan (65×24 mm, 2× 135F stitched) using calibrated 135F physical mask."
          : `Active mask: ${isHalf ? "135 Half" : "135 Full"}`;
    }
  }
  if (ui.btnApplyMask) {
    if (snap.carrier?.is_mfc) {
      ui.btnApplyMask.disabled = locked || snap.busy || !snap.carrier.mfc_calib_ready || isCarrierHardBlocked(snap);
      ui.btnApplyMask.classList.toggle("btn-primary", false);
      ui.btnApplyMask.classList.toggle("btn-subtle", true);
      ui.btnApplyMask.textContent = t("btn.calibrate");
    } else {
      ui.btnApplyMask.disabled = locked || snap.busy || Boolean(snap.film_detected) || isCarrierHardBlocked(snap);
      ui.btnApplyMask.classList.toggle("btn-primary", maskNeedsApply);
      ui.btnApplyMask.classList.toggle("btn-subtle", !maskNeedsApply);
      ui.btnApplyMask.textContent = maskNeedsApply
        ? `Apply ${physicalMask(selMask) === "135h" ? "135 Half" : "135 Full"} & Calibrate`
        : t("btn.calibrate");
    }
  }
  const selDef = cfg.output_def || "16base";
  const nativeRes = cfg.resolution || "Mode1";
  const activeMag = cfg.mag_rate_pct || 100;
  const nativeDimsText = nativeSensorDims(nativeRes, selMask, activeMag);
  if (ui.lblMaskFullDims) {
    ui.lblMaskFullDims.textContent = `Prescan 241×384 · Fine ${nativeSensorDims("Mode2", "135f", activeMag).split(" · ")[0]}`;
  }
  if (ui.lblMaskHalfDims) {
    ui.lblMaskHalfDims.textContent = `Prescan 241×212 · Fine ${nativeSensorDims("Mode2", "135h", activeMag).split(" · ")[0]}`;
  }
  if (ui.lblMaskXpanDims) {
    ui.lblMaskXpanDims.textContent = `2× 135F stitched · Fine ${nativeSensorDims("Mode2", "135xpan", activeMag).split(" · ")[0]}`;
  }
  if (ui.lblSetupSlideHint) {
    ui.lblSetupSlideHint.classList.toggle("hidden", cfg.film !== "ColorPos");
  }

  const FALLBACK_FORMAT_PRESETS = [
    { id: "16base", label: "16-Base", output_def: "16base", scan_mode: "Mode2", target_short: 2240, target_long: 3360, mag_rate_pct: 100, auto_center: false, visible: true, builtin: true },
    { id: "4base", label: "4-Base", output_def: "4base", scan_mode: "Mode1", target_short: 1232, target_long: 1840, mag_rate_pct: 100, auto_center: false, visible: true, builtin: true },
    { id: "10x15", label: "10×15\"", output_def: "10x15", scan_mode: "Mode2", target_short: 3000, target_long: 4500, mag_rate_pct: 100, auto_center: false, visible: true, builtin: true },
    { id: "12x18", label: "Max 12×18\"", output_def: "12x18", scan_mode: "Mode2", target_short: 3600, target_long: 5400, mag_rate_pct: 100, auto_center: false, visible: true, builtin: true },
    { id: "bobach_85", label: "Full Border / Bobach (85%)", output_def: "native", scan_mode: "Mode2", target_short: 0, target_long: 0, mag_rate_pct: 85, auto_center: true, visible: true, builtin: true },
    { id: "native", label: "Native 1:1", output_def: "native", scan_mode: "Mode2", target_short: 0, target_long: 0, mag_rate_pct: 100, auto_center: false, visible: true, builtin: true },
  ];

  function renderSetupDefGrid(cfg, locked, mask) {
    if (!ui.setupDefGrid) return;
    const isXpan = mask === "135xpan";
    const isHalf = mask === true || mask === "135h";
    const presets = Array.isArray(cfg.format_presets) && cfg.format_presets.length > 0
      ? cfg.format_presets
      : FALLBACK_FORMAT_PRESETS;
    const visible = presets.filter((p) => p.visible !== false);
    const activeId = cfg.active_format_id || cfg.output_def || "16base";
    ui.setupDefGrid.innerHTML = "";
    for (const p of visible) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "opt-tile";
      btn.dataset.setupFormatId = p.id;
      btn.setAttribute("aria-checked", String(p.id === activeId));
      btn.disabled = locked;
      const title = document.createElement("strong");
      title.textContent = p.label;
      const sub = document.createElement("small");
      const dimTxt = p.target_long > 0 && p.target_short > 0
        ? (isXpan
          ? `${Math.max(p.target_long, Math.round((p.target_short * 65) / 24))} px`
          : isHalf
            ? `${p.target_long} px`
            : `${p.target_long}×${p.target_short}`)
        : nativeSensorDims(p.scan_mode || cfg.resolution || "Mode1", mask, p.mag_rate_pct || 100).split(" · ")[0];
      const magTxt = (p.mag_rate_pct && p.mag_rate_pct !== 100) ? ` · ${p.mag_rate_pct}%` : "";
      sub.textContent = `${dimTxt} · ${p.scan_mode || "Mode2"}${magTxt}`;
      btn.append(title, sub);
      btn.addEventListener("click", async () => {
        if (locked || !hasTauri()) return;
        clearTimeout(configPatchTimer);
        try {
          const snap = await api.selectFormatPreset(p.id);
          applySnapshot(snap);
        } catch (err) {
          console.error("select_format_preset failed:", err);
        }
      });
      ui.setupDefGrid.appendChild(btn);
    }
  }

  // Sync setup output definition, native scan mode & film tiles + inputs
  renderSetupDefGrid(cfg, locked, selMask);
  const activePreset = (cfg.format_presets || []).find((p) => p.id === cfg.active_format_id);
  if (ui.setupNativeModeRow) {
    const isNativePreset = activePreset
      ? !(activePreset.target_long > 0 && activePreset.target_short > 0)
      : selDef === "native";
    ui.setupNativeModeRow.classList.toggle("hidden", !isNativePreset);
  }
  document.querySelectorAll("[data-setup-res]").forEach((b) => {
    b.setAttribute("aria-checked", String(b.dataset.setupRes === nativeRes));
    b.disabled = locked;
  });
  document.querySelectorAll("[data-setup-film]").forEach((b) => {
    b.setAttribute("aria-checked", String(b.dataset.setupFilm === cfg.film));
    b.disabled = locked;
  });
  document.querySelectorAll("[data-setup-af]").forEach((b) => {
    b.setAttribute("aria-checked", String(b.dataset.setupAf === (cfg.af_mode || "each-film")));
    b.disabled = locked;
  });
  const orderDigits = getActiveOrderIdDigits(cfg);
  const orderIdStr = cfg.order_id_str || formatOrderId(cfg.roll_id ?? 1, orderDigits);
  if (ui.lblSetupOrderId) {
    ui.lblSetupOrderId.textContent = t("lbl.order_id_range", {
      min: "0".repeat(orderDigits),
      max: "9".repeat(orderDigits),
    });
  }
  if (ui.inpSetupOrderId) {
    ui.inpSetupOrderId.placeholder = formatOrderId(1, orderDigits);
    if (document.activeElement !== ui.inpSetupOrderId) ui.inpSetupOrderId.value = orderIdStr;
    ui.inpSetupOrderId.disabled = locked;
  }
  if (ui.inpSetupRequestUser) {
    if (document.activeElement !== ui.inpSetupRequestUser) ui.inpSetupRequestUser.value = cfg.request_user || "";
    ui.inpSetupRequestUser.disabled = locked;
  }
  if (document.activeElement !== ui.inpSetupRoll) ui.inpSetupRoll.value = cfg.roll;
  ui.inpSetupRoll.disabled = locked;
  if (ui.inpSetupCamera) {
    if (document.activeElement !== ui.inpSetupCamera) ui.inpSetupCamera.value = cfg.camera || "";
    ui.inpSetupCamera.disabled = locked;
  }
  if (ui.inpSetupLens) {
    if (document.activeElement !== ui.inpSetupLens) ui.inpSetupLens.value = cfg.lens || "";
    ui.inpSetupLens.disabled = locked;
  }
  if (ui.inpSetupFilmStock) {
    if (document.activeElement !== ui.inpSetupFilmStock) ui.inpSetupFilmStock.value = cfg.film_stock || "";
    ui.inpSetupFilmStock.disabled = locked;
  }
  if (ui.lblSetupStorageSummary) {
    const tpl = cfg.folder_template || DEFAULT_FOLDER_TEMPLATE;
    ui.lblSetupStorageSummary.textContent = `${cfg.out_dir || ""} / ${cfg.roll_folder || tpl}`;
  }
  if (ui.btnSetupOpenSettings) ui.btnSetupOpenSettings.disabled = locked;
  if (ui.btnSetupManageFormats) ui.btnSetupManageFormats.disabled = locked;
  if (ui.chkSetupAutoExp) {
    ui.chkSetupAutoExp.checked = cfg.auto_lightexp !== false;
    ui.chkSetupAutoExp.disabled = locked;
  }
  if (ui.chkSetupAlsoRaw) {
    ui.chkSetupAlsoRaw.checked = Boolean(cfg.also_raw);
    ui.chkSetupAlsoRaw.disabled = locked;
  }
  if (ui.chkSetupEject) {
    ui.chkSetupEject.checked = Boolean(cfg.eject_at_end);
    ui.chkSetupEject.disabled = locked;
  }
  if (ui.chkSetupManualAlign) {
    ui.chkSetupManualAlign.checked = Boolean(cfg.manual_first_frame);
    ui.chkSetupManualAlign.disabled = locked;
  }
  document.querySelectorAll("[data-setup-format]").forEach((b) => {
    b.setAttribute("aria-checked", String(b.dataset.setupFormat === cfg.format));
    b.disabled = locked;
  });
  document.querySelectorAll("[data-setup-ir]").forEach((b) => {
    b.setAttribute("aria-checked", String(b.dataset.setupIr === (cfg.ir_scratch || "normal")));
    b.disabled = locked || cfg.film === "BwNeg";
  });
  if (ui.rowSetupJpegQuality) {
    ui.rowSetupJpegQuality.classList.toggle("hidden", cfg.format !== "Jpeg");
  }
  if (ui.rngSetupJpegQuality) {
    ui.rngSetupJpegQuality.value = String(cfg.jpeg_quality ?? 92);
    ui.rngSetupJpegQuality.disabled = locked;
  }
  if (ui.lblSetupJpegQuality) {
    ui.lblSetupJpegQuality.textContent = `${cfg.jpeg_quality ?? 92}%`;
  }

  updateAutoStartUi(snap);

  // Insert Film / Intake sub-card
  const isWaiting = snap.roll_stage === "waiting_for_film";
  ui.insertBeacon.classList.toggle("intaking", !isWaiting);
  ui.insertEyebrow.textContent = isWaiting
    ? "CARRIER READY • GREEN LIGHT"
    : "FILM DETECTED • LOW-RES PRESCAN";
  ui.insertTitle.textContent = isWaiting ? "Insert Film Now" : "Intake Prescan Starting…";
  ui.insertPromptText.textContent = isWaiting
    ? snap.insert_prompt ||
    "Insert the film strip into the carrier now. Low-resolution intake prescan starts automatically when film is detected."
    : "Film detected in carrier. Pulling low-resolution prescan frames as they are detected…";

  ui.insertSummaryPills.innerHTML = "";
  const maskInsert = cfg.mask || "135f";
  const insertDefText = (() => {
    if (activePreset && activePreset.target_long > 0 && activePreset.target_short > 0) {
      const shortEdge = Math.min(activePreset.target_short, activePreset.target_long);
      const longEdge = Math.max(activePreset.target_short, activePreset.target_long);
      const dimTxt = maskInsert === "135xpan"
        ? `${Math.max(longEdge, Math.round((shortEdge * 65) / 24))} px`
        : maskInsert === "135h"
          ? `${longEdge} px`
          : `${longEdge}×${shortEdge}`;
      const magPct = activePreset.mag_rate_pct || cfg.mag_rate_pct || 100;
      const magSuffix = magPct !== 100 ? ` · ${magPct}%` : "";
      const modeTxt = activePreset.scan_mode || cfg.effective_resolution || cfg.resolution;
      return `${activePreset.label || activePreset.id} (${dimTxt} · ${modeTxt}${magSuffix})`;
    }
    return outputDefLabel(cfg.output_def || "16base", cfg.effective_resolution || cfg.resolution, maskInsert, cfg.mag_rate_pct || 100);
  })();
  const pills = [
    insertDefText,
    filmLabel(cfg.film),
    cfg.format,
    cfg.roll || "roll",
  ];
  for (const text of pills) {
    const p = document.createElement("span");
    p.className = "pill pill-muted mono";
    p.textContent = text;
    ui.insertSummaryPills.appendChild(p);
  }

  // Manual First-Frame Alignment sub-card (0xb440 + live RTSCAN, or MFC-10AR live gate)
  if (snap.roll_stage === "aligning_frame" && ui.alignPromptText) {
    const isMfcAlign = Boolean(snap.carrier?.is_mfc);
    if (ui.alignTransport) {
      ui.alignTransport.classList.toggle("hidden", isMfcAlign);
    }
    if (ui.btnFinishMfcRoll) {
      ui.btnFinishMfcRoll.classList.toggle("hidden", !isMfcAlign);
    }
    if (ui.btnAlignConfirm) {
      ui.btnAlignConfirm.disabled = Boolean(isMfcAlign && !snap.carrier?.mfc_scan_ready);
    }
    if (ui.alignEyebrow) {
      ui.alignEyebrow.textContent = isMfcAlign
        ? "MFC-10AR LIVE GATE • MANUAL TRANSPORT"
        : t("align.eyebrow");
    }
    const alignHeading = ui.alignFrameCard?.querySelector("h2");
    if (alignHeading) {
      alignHeading.textContent = isMfcAlign ? "Position Frame in Gate" : t("align.title");
    }
    ui.alignPromptText.textContent =
      snap.align_prompt ||
      (isMfcAlign
        ? "Slide the film frame into the MFC-10AR gate, then press Enter to capture (or Finish Roll when done)."
        : "Inspect Frame 1 in the live horizontal gate. Adjust with SP500 keys Z / X / C / V (or arrow keys), or press Enter to start prescan.");
    if (ui.alignStatusPill) {
      if (isMfcAlign) {
        ui.alignStatusPill.textContent = snap.carrier?.mfc_mask_name || "MFC-10AR";
        ui.alignStatusPill.className = snap.carrier?.mfc_scan_ready ? "pill pill-emerald" : "pill pill-amber";
      } else if (snap.align_auto_failed) {
        ui.alignStatusPill.textContent = "Auto-Find Missed";
        ui.alignStatusPill.className = "pill pill-warn";
      } else if (appState.alignAutoSec !== null && !appState.alignAutoPaused) {
        ui.alignStatusPill.textContent = `Auto-Start ${appState.alignAutoSec}s`;
        ui.alignStatusPill.className = "pill pill-info";
      } else if (appState.alignAutoPaused) {
        ui.alignStatusPill.textContent = t("align.auto_paused");
        ui.alignStatusPill.className = "pill pill-muted";
      } else {
        ui.alignStatusPill.textContent = "Manual Align";
        ui.alignStatusPill.className = "pill pill-info";
      }
    }
    updateAlignAutoUi(snap);
  }
}

let rtscanRenderBusy = false;
async function refreshRtScanCanvas() {
  if (rtscanRenderBusy || !ui.rtscanCanvas || appState.snap?.roll_stage !== "aligning_frame") return;
  rtscanRenderBusy = true;
  try {
    const res = await api.getRtScanFrame();
    // Raw RTSCAN strip is 121 (gate height) x 181 (135F) or 97 (135H) film length;
    // rotate 90° CW to display upright & horizontal, matching default 90° CW color orientation.
    const tmp = document.createElement("canvas");
    tmp.width = res.width;
    tmp.height = res.height;
    tmp.getContext("2d").putImageData(res.imageData, 0, 0);

    const scale = 2;
    const canvas = ui.rtscanCanvas;
    canvas.width = res.height * scale;
    canvas.height = res.width * scale;
    if (ui.rtscanViewport) {
      ui.rtscanViewport.style.aspectRatio = `${res.height} / ${res.width}`;
    }
    const ctx = canvas.getContext("2d");
    ctx.imageSmoothingEnabled = true;
    ctx.imageSmoothingQuality = "high";
    ctx.save();
    ctx.translate(canvas.width, 0);
    ctx.rotate(Math.PI / 2);
    ctx.scale(scale, scale);
    ctx.drawImage(tmp, 0, 0);
    ctx.restore();

    // Subtle dashed center crosshair overlay to aid manual gate framing
    ctx.save();
    ctx.strokeStyle = "rgba(34, 211, 238, 0.5)";
    ctx.lineWidth = 1;
    ctx.setLineDash([4, 4]);
    ctx.beginPath();
    ctx.moveTo(canvas.width / 2, 0);
    ctx.lineTo(canvas.width / 2, canvas.height);
    ctx.moveTo(0, canvas.height / 2);
    ctx.lineTo(canvas.width, canvas.height / 2);
    ctx.stroke();
    ctx.restore();
  } catch (_) {
    // Live strip frame not ready yet
  } finally {
    rtscanRenderBusy = false;
  }
}

function updateWorkerBanner(snap) {
  const b = ui.workerBanner;
  ui.workerBannerActions.innerHTML = "";
  b.classList.remove("scanning", "waiting", "error", "complete", "idle", "af-active");

  if (snap.af_active) {
    b.classList.add("af-active");
    ui.workerBannerDot.className = "led led-info led-pulse";
    ui.workerBannerText.textContent = "Auto-focusing film plane (AF_EXECUTION 0x3106)…";
    return;
  }

  const recStage = snap.carrier_recovery_stage || "none";
  if (recStage === "film_stuck") {
    b.classList.add("error");
    ui.workerBannerDot.className = "led led-error led-pulse";
    const err = (snap.active_errors || []).slice(-1)[0];
    const code = err ? `${err.error_id} (${err.code_hex})` : "W-SP-7040 (0x13ee)";
    ui.workerBannerText.textContent = `[${code}] ${t("carrier.stuck_title")} — ${t("carrier.stuck_action")}`;
    if (snap.config.backend === "mock" && snap.config.debug_mode && !snap.busy) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "btn btn-subtle btn-xs";
      btn.textContent = t("carrier.mock_remove");
      btn.addEventListener("click", () => api.simulateMockCarrierEvent("remove"));
      ui.workerBannerActions.appendChild(btn);
    }
    return;
  }

  if (recStage === "carrier_removed") {
    b.classList.add("error");
    ui.workerBannerDot.className = "led led-error led-pulse";
    const err = (snap.active_errors || []).slice(-1)[0];
    const code = err ? `${err.error_id} (${err.code_hex})` : "E-SP-7074 (0x14b4)";
    ui.workerBannerText.textContent = err
      ? `[${code}] ${err.title} — ${t("carrier.removed_action")}`
      : `[${code}] ${t("carrier.removed_title")} — ${t("carrier.removed_action")}`;
    if (snap.initialized && !snap.busy && !snap.film_detected) {
      const waitBtn = document.createElement("button");
      waitBtn.type = "button";
      waitBtn.className = "btn btn-subtle btn-xs";
      waitBtn.textContent = t("carrier.wait_reidentify");
      waitBtn.addEventListener("click", () => api.reidentifyCarrier(snap.config.mask || "135f", false));
      ui.workerBannerActions.appendChild(waitBtn);
      const calibBtn = document.createElement("button");
      calibBtn.type = "button";
      calibBtn.className = "btn btn-primary btn-xs";
      calibBtn.textContent = t("carrier.reidentify_calib");
      calibBtn.addEventListener("click", () => api.reidentifyCarrier(snap.config.mask || "135f", true));
      ui.workerBannerActions.appendChild(calibBtn);
    }
    if (snap.config.backend === "mock" && snap.config.debug_mode && !snap.busy) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "btn btn-subtle btn-xs";
      btn.textContent = t("carrier.mock_reinstall");
      btn.addEventListener("click", () => api.simulateMockCarrierEvent("reinstall"));
      ui.workerBannerActions.appendChild(btn);
    }
    return;
  }

  if (recStage === "syncing") {
    b.classList.add("waiting");
    ui.workerBannerDot.className = "led led-info led-pulse";
    ui.workerBannerText.textContent = `${t("carrier.syncing_title")} ${t("carrier.syncing_action")}`;
    return;
  }

  if (recStage === "ready_to_confirm") {
    b.classList.add("waiting");
    ui.workerBannerDot.className = "led led-ok";
    const maskLabel = snap.config.mask === "135h" ? t("mask.half_card") : snap.config.mask === "135xpan" ? t("mask.xpan_card") : t("mask.full_card");
    ui.workerBannerText.textContent = `${t("carrier.ready_title")} — ${t("carrier.ready_action", { mask: maskLabel })}`;
    if (snap.initialized && !snap.busy) {
      const confirmBtn = document.createElement("button");
      confirmBtn.type = "button";
      confirmBtn.className = "btn btn-subtle btn-xs";
      confirmBtn.textContent = t("carrier.confirm_normal");
      confirmBtn.addEventListener("click", () => api.reidentifyCarrier(snap.config.mask || "135f", false));
      ui.workerBannerActions.appendChild(confirmBtn);
      const calibBtn = document.createElement("button");
      calibBtn.type = "button";
      calibBtn.className = "btn btn-primary btn-xs";
      calibBtn.textContent = t("carrier.reidentify_calib");
      calibBtn.addEventListener("click", () => api.reidentifyCarrier(snap.config.mask || "135f", true));
      ui.workerBannerActions.appendChild(calibBtn);
    }
    return;
  }

  if (snap.roll_stage === "exporting") {
    b.classList.add("scanning");
    ui.workerBannerDot.className = "led led-info led-pulse";
    ui.workerBannerText.textContent = t("banner.exporting", {
      done: snap.export_done || 0,
      total: snap.export_total || snap.done_count || 0,
    });
    return;
  }

  if (snap.roll_stage === "reviewing") {
    b.classList.add("complete");
    ui.workerBannerDot.className = "led led-ok";
    const activeCount = (snap.frames || []).filter((f) => f.state === "done").length;
    if (appState.reviewExportSec !== null && !appState.reviewExportPaused) {
      ui.workerBannerText.textContent = t("banner.reviewing_countdown", {
        count: activeCount,
        sec: appState.reviewExportSec,
      });
    } else {
      ui.workerBannerText.textContent = t("banner.reviewing", { count: activeCount });
    }
    const discardBtn = document.createElement("button");
    discardBtn.type = "button";
    discardBtn.className = "btn btn-subtle btn-xs";
    discardBtn.textContent = t("btn.discard_roll");
    discardBtn.addEventListener("click", () => {
      if (window.confirm(t("dlg.discard_confirm"))) {
        stopReviewExportCountdown();
        startNextRoll();
      }
    });
    const pauseBtn = document.createElement("button");
    pauseBtn.type = "button";
    pauseBtn.className = "btn btn-subtle btn-xs";
    pauseBtn.textContent = appState.reviewExportPaused ? t("btn.resume_auto_save") : t("btn.pause_auto_save");
    pauseBtn.addEventListener("click", () => {
      appState.reviewExportPaused = !appState.reviewExportPaused;
      if (!appState.reviewExportPaused && appState.reviewExportSec === null) {
        appState.reviewExportSec = DEFERRED_EXPORT_AUTO_SECONDS;
      }
      updateFinishRollButtonLabel();
      updateWorkerBanner(snap);
    });
    const finishBtn = document.createElement("button");
    finishBtn.type = "button";
    finishBtn.className = "btn btn-primary btn-xs";
    finishBtn.textContent =
      appState.reviewExportSec !== null && !appState.reviewExportPaused
        ? `${t("btn.finish_roll")} (${appState.reviewExportSec}s)`
        : t("btn.finish_roll");
    finishBtn.addEventListener("click", () => {
      stopReviewExportCountdown();
      api.finishRoll();
    });
    ui.workerBannerActions.append(discardBtn, pauseBtn, finishBtn);
    return;
  }

  if (snap.roll_stage === "complete" && snap.last_roll_summary) {
    const sum = snap.last_roll_summary;
    b.classList.add("complete");
    ui.workerBannerDot.className = "led led-ok";
    const ejectNote = sum.ejected ? " • film ejected" : "";
    const csNote = sum.contact_sheet_path ? " • contact sheet saved" : "";
    const autoNote =
      appState.nextRollSec !== null && !appState.nextRollPaused
        ? ` • next roll in ${appState.nextRollSec}s`
        : appState.nextRollPaused
          ? " • auto-next paused"
          : "";
    ui.workerBannerText.textContent = `Roll “${sum.roll}” complete — ${sum.saved} frame(s) (${sum.file_count} files) saved to ${sum.out_dir}${csNote}${ejectNote}${autoNote}`;
    const openBtn = document.createElement("button");
    openBtn.type = "button";
    openBtn.className = "btn btn-subtle btn-xs";
    openBtn.textContent = "Open Folder";
    openBtn.addEventListener("click", () => api.openFolder(sum.out_dir));
    const actions = [openBtn];
    if (appState.nextRollSec !== null) {
      const pauseBtn = document.createElement("button");
      pauseBtn.type = "button";
      pauseBtn.className = "btn btn-subtle btn-xs";
      pauseBtn.textContent = appState.nextRollPaused ? t("done.resume_auto") : t("done.pause_auto");
      pauseBtn.addEventListener("click", () => {
        appState.nextRollPaused = !appState.nextRollPaused;
        updateWorkerBanner(snap);
        updateAutoStartUi(snap);
      });
      actions.push(pauseBtn);
    }
    const nextBtn = document.createElement("button");
    nextBtn.type = "button";
    nextBtn.className = "btn btn-primary btn-xs";
    nextBtn.textContent =
      appState.nextRollSec !== null && !appState.nextRollPaused
        ? `Next Roll (${appState.nextRollSec}s) →`
        : "Start Next Roll →";
    nextBtn.addEventListener("click", () => startNextRoll());
    actions.push(nextBtn);
    ui.workerBannerActions.append(...actions);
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
    const passBtn = document.createElement("button");
    passBtn.type = "button";
    passBtn.className = "btn btn-subtle btn-xs";
    passBtn.textContent = `PASS F${String(wf).padStart(2, "0")} (Space)`;
    passBtn.addEventListener("click", () => passFrameByNum(wf));
    const confBtn = document.createElement("button");
    confBtn.type = "button";
    confBtn.className = "btn btn-primary btn-xs";
    confBtn.textContent = `Confirm F${String(wf).padStart(2, "0")} ↵`;
    confBtn.addEventListener("click", () => confirmFrameByNum(wf));
    ui.workerBannerActions.append(jumpBtn, passBtn, confBtn);
    return;
  }

  if (snap.phase === "adjusting" && snap.scanning) {
    b.classList.add("scanning");
    ui.workerBannerDot.className = "led led-ok led-pulse";
    ui.workerBannerText.textContent = `Fine scanning Frame F${String(snap.scanning).padStart(2, "0")} in background while you grade remaining frames…`;
    return;
  }

  if (snap.phase === "prescanning" && snap.prescanned_count > 0) {
    b.classList.add("scanning");
    ui.workerBannerDot.className = "led led-ok led-pulse";
    const resTxt = snap.prescan_resolution ? ` • ${snap.prescan_resolution} low-res` : "";
    ui.workerBannerText.textContent = `Intake prescan forward: ${snap.prescanned_count} frame(s) found${resTxt}…`;
    return;
  }

  if (snap.calib_requested && !snap.busy) {
    b.classList.add("waiting");
    ui.workerBannerDot.className = "led led-warn";
    ui.workerBannerText.textContent = "White calibration recommended (0x311a) — remove film before calibrating.";
    return;
  }

  const bgJobs = snap.bg_exports || [];
  if (bgJobs.length > 0) {
    const errJob = bgJobs.find((j) => j.status === "error");
    const activeJob = bgJobs.find((j) => j.status === "exporting") || bgJobs.find((j) => j.status === "queued");
    const queuedCount = bgJobs.filter((j) => j.status === "queued" || j.status === "exporting").length;
    const lastDone = [...bgJobs].reverse().find((j) => j.status === "done");
    if (errJob) {
      b.classList.add("error");
      ui.workerBannerDot.className = "led led-error led-pulse";
      ui.workerBannerText.textContent = t("bg_export.banner_failed", {
        roll: errJob.roll,
        err: errJob.error || "Unknown error",
      });
      const retryBtn = document.createElement("button");
      retryBtn.type = "button";
      retryBtn.className = "btn btn-primary btn-xs";
      retryBtn.textContent = t("bg_export.retry");
      retryBtn.addEventListener("click", () => api.retryBgExport(errJob.job_id));
      const dismissBtn = document.createElement("button");
      dismissBtn.type = "button";
      dismissBtn.className = "btn btn-subtle btn-xs";
      dismissBtn.textContent = t("bg_export.dismiss");
      dismissBtn.addEventListener("click", () => api.dismissBgExport(errJob.job_id));
      ui.workerBannerActions.append(retryBtn, dismissBtn);
      return;
    }
    if (activeJob) {
      b.classList.add("scanning");
      ui.workerBannerDot.className = "led led-info led-pulse";
      ui.workerBannerText.textContent = queuedCount > 1
        ? t("bg_export.banner_saving_queued", {
            roll: activeJob.roll,
            done: activeJob.done || 0,
            total: activeJob.total || 0,
            queued: queuedCount - 1,
          })
        : t("bg_export.banner_saving", {
            roll: activeJob.roll,
            done: activeJob.done || 0,
            total: activeJob.total || 0,
          });
      return;
    }
    if (lastDone) {
      b.classList.add("complete");
      ui.workerBannerDot.className = "led led-ok";
      ui.workerBannerText.textContent = t("bg_export.banner_saved", {
        roll: lastDone.roll,
        count: lastDone.saved || 0,
      });
      const openBtn = document.createElement("button");
      openBtn.type = "button";
      openBtn.className = "btn btn-subtle btn-xs";
      openBtn.textContent = t("bg_export.open_folder");
      openBtn.addEventListener("click", () => api.openFolder(lastDone.out_dir));
      const dismissBtn = document.createElement("button");
      dismissBtn.type = "button";
      dismissBtn.className = "btn btn-subtle btn-xs";
      dismissBtn.textContent = t("bg_export.dismiss");
      dismissBtn.addEventListener("click", () => api.dismissBgExport(lastDone.job_id));
      ui.workerBannerActions.append(openBtn, dismissBtn);
      return;
    }
  }

  b.classList.add("idle");
}

function updateBgExportUi(snap) {
  const pill = ui.bgExportPill;
  if (!pill) return;
  const jobs = snap?.bg_exports || [];
  ui.bgExportActions.innerHTML = "";
  pill.classList.remove("done", "error");
  pill.title = "";
  if (jobs.length === 0) {
    pill.classList.add("hidden");
    return;
  }
  const errJob = jobs.find((j) => j.status === "error");
  const activeJob = jobs.find((j) => j.status === "exporting") || jobs.find((j) => j.status === "queued");
  const queuedCount = jobs.filter((j) => j.status === "queued" || j.status === "exporting").length;
  const lastDone = [...jobs].reverse().find((j) => j.status === "done");

  pill.classList.remove("hidden");
  if (errJob) {
    pill.classList.add("error");
    pill.title = errJob.error || "";
    ui.bgExportLed.className = "led led-error led-pulse";
    ui.bgExportText.textContent = t("bg_export.failed", { roll: errJob.roll });
    const retryBtn = document.createElement("button");
    retryBtn.type = "button";
    retryBtn.className = "btn btn-primary btn-2xs";
    retryBtn.textContent = t("bg_export.retry");
    retryBtn.addEventListener("click", () => api.retryBgExport(errJob.job_id));
    const closeBtn = document.createElement("button");
    closeBtn.type = "button";
    closeBtn.className = "btn btn-subtle btn-2xs";
    closeBtn.textContent = "×";
    closeBtn.title = t("bg_export.dismiss");
    closeBtn.addEventListener("click", () => api.dismissBgExport(errJob.job_id));
    ui.bgExportActions.append(retryBtn, closeBtn);
  } else if (activeJob) {
    ui.bgExportLed.className = "led led-info led-pulse";
    ui.bgExportText.textContent = queuedCount > 1
      ? t("bg_export.saving_queued", {
          roll: activeJob.roll,
          done: activeJob.done || 0,
          total: activeJob.total || 0,
          queued: queuedCount - 1,
        })
      : t("bg_export.saving", {
          roll: activeJob.roll,
          done: activeJob.done || 0,
          total: activeJob.total || 0,
        });
  } else if (lastDone) {
    pill.classList.add("done");
    ui.bgExportLed.className = "led led-ok";
    ui.bgExportText.textContent = t("bg_export.saved", {
      roll: lastDone.roll,
      count: lastDone.saved || 0,
    });
    const openBtn = document.createElement("button");
    openBtn.type = "button";
    openBtn.className = "btn btn-subtle btn-2xs";
    openBtn.textContent = t("bg_export.open_folder");
    openBtn.addEventListener("click", () => api.openFolder(lastDone.out_dir));
    const closeBtn = document.createElement("button");
    closeBtn.type = "button";
    closeBtn.className = "btn btn-subtle btn-2xs";
    closeBtn.textContent = "×";
    closeBtn.title = t("bg_export.dismiss");
    closeBtn.addEventListener("click", () => api.dismissBgExport(lastDone.job_id));
    ui.bgExportActions.append(openBtn, closeBtn);
  } else {
    pill.classList.add("hidden");
  }
}

function updateCalibrateButtons(snap) {
  const hwAllowed = snap.config.backend === "mock" || snap.config.allow_hw;
  const hardBlocked = isCarrierHardBlocked(snap);
  const hasFilm = Boolean(snap.film_detected);
  const mfcBlocksCalib = Boolean(snap.carrier?.is_mfc && !snap.carrier.mfc_calib_ready);
  const calibDisabled =
    !snap.connected || !snap.initialized || snap.busy || !hwAllowed || hardBlocked || hasFilm || mfcBlocksCalib;
  const recStage = snap.carrier_recovery_stage || "none";
  const calibAttention =
    !calibDisabled && (Boolean(snap.calib_requested) || recStage === "ready_to_confirm");
  const calibTip = hardBlocked
    ? t("btn.calibrate_tip_locked")
    : mfcBlocksCalib
      ? "Remove MFC-10AR film mask holder (or insert calibration plate) to calibrate."
      : hasFilm
        ? t("btn.calibrate_tip_film")
        : t("btn.calibrate_tip_ready");
  const suffix = snap.calibrated_this_session ? " ✓" : snap.calib_requested ? " *" : "";

  if (ui.btnTopbarCalibrate) {
    ui.btnTopbarCalibrate.classList.toggle("hidden", !snap.connected || !snap.initialized);
    ui.btnTopbarCalibrate.disabled = calibDisabled;
    ui.btnTopbarCalibrate.classList.toggle("calib-requested", calibAttention);
    ui.btnTopbarCalibrate.title = calibTip;
  }
  if (ui.btnTopbarCalibrateLabel) {
    ui.btnTopbarCalibrateLabel.textContent = `${t("btn.recalibrate_short")}${suffix}`;
  }
  if (ui.btnSetupCalibrate) {
    ui.btnSetupCalibrate.disabled = calibDisabled;
    ui.btnSetupCalibrate.classList.toggle("calib-requested", calibAttention);
    ui.btnSetupCalibrate.title = calibTip;
  }
  if (ui.btnSetupCalibrateLabel) {
    ui.btnSetupCalibrateLabel.textContent = `${t("btn.recalibrate_debris")}${suffix}`;
  }
  if (ui.btnCalibrate) {
    ui.btnCalibrate.disabled = calibDisabled;
    ui.btnCalibrate.classList.toggle("calib-requested", calibAttention);
    ui.btnCalibrate.title = calibTip;
  }
  if (ui.btnCalibrateLabel) {
    ui.btnCalibrateLabel.textContent = `${t("btn.calibrate")}${suffix}`;
  }
}

function updateHardwareTelemetry(snap) {
  if (ui.hwStage) ui.hwStage.textContent = snap.stage || "Unknown";
  if (ui.hwBar) ui.hwBar.classList.toggle("fault", Boolean(snap.carrier_link_error));

  if (ui.hwCarrier) {
    if (snap.carrier_link_error) {
      ui.hwCarrier.textContent = "Link Error (0x14b4)";
      ui.hwCarrier.style.color = "#fca5a5";
    } else if (snap.carrier?.is_mfc) {
      const mName = snap.carrier.mfc_mask_name || "No mask";
      const sTxt = snap.carrier.mfc_stage_seated ? "Stage Seated" : "Stage Pulled Out";
      ui.hwCarrier.textContent = `MFC-10AR · ${mName} (${sTxt})`;
      ui.hwCarrier.style.color = snap.carrier.mfc_scan_ready ? "var(--accent-emerald)" : "#fbbf24";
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
  }

  if (ui.hwSerial) ui.hwSerial.textContent = snap.unit_id ? String(snap.unit_id.serial) : "—";
  if (ui.hwFilm) ui.hwFilm.textContent = snap.film_detected || "—";
  const hwAllowed = snap.config.backend === "mock" || snap.config.allow_hw;
  updateCalibrateButtons(snap);
  if (ui.btnEjectFilm) {
    ui.btnEjectFilm.disabled = !snap.connected || !snap.initialized || snap.busy || !hwAllowed || isCarrierHardBlocked(snap);
  }
  if (ui.btnWatch) ui.btnWatch.disabled = !snap.connected || snap.busy;

  // Drawer Hardware Tab
  ui.hwUsbSpeed.textContent = snap.usb_speed || "";
  if (snap.handshake_steps.length === 0) {
    ui.handshakeList.innerHTML = `<div class="empty-mini">Connect to start the SP500 scanner.</div>`;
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
  if (ui.btnImportUnit) ui.btnImportUnit.disabled = snap.busy;
  if (ui.lblUnitProfile) {
    const up = snap.unit_profile;
    ui.lblUnitProfile.textContent = !up
      ? t("unit.none")
      : up.changes.length > 0
        ? t("unit.differs", { serial: up.serial, changes: up.changes.join("; ") })
        : t("unit.using", { serial: up.serial, date: up.set_date });
  }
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

function renderFrontierTablesStatus(ft) {
  if (!ui.frontierTablesStatus) return;
  ui.frontierTablesStatus.innerHTML = "";
  const st = ft || {};
  const loaded = Number(st.loaded_count || 0);
  if (ui.lblFrontierTablesDir) {
    ui.lblFrontierTablesDir.textContent = st.data_dir || "";
  }
  if (ui.btnClearFrontierTables) {
    ui.btnClearFrontierTables.disabled = loaded === 0;
  }
  if (loaded === 0) {
    const pill = document.createElement("span");
    pill.className = "pill pill-muted";
    pill.textContent = t("dlg.frontier_tables_none");
    ui.frontierTablesStatus.appendChild(pill);
    return;
  }
  const items = [
    ["ColorData", Boolean(st.has_colordata)],
    ["FS3D", Boolean(st.has_fs3d)],
    ["NegaRef", Boolean(st.has_negaref)],
    ["NegaAe", Boolean(st.has_negaae)],
  ];
  const summary = document.createElement("span");
  summary.className = `pill ${st.active ? "pill-emerald" : "pill-muted"} mono`;
  summary.textContent = t("dlg.frontier_tables_loaded", {
    count: loaded,
    state: st.active ? "ON" : "OFF",
  });
  ui.frontierTablesStatus.appendChild(summary);
  for (const [label, ok] of items) {
    const chip = document.createElement("span");
    chip.className = `pill ${ok ? "pill-sky" : "pill-muted"} mono`;
    chip.textContent = `${ok ? "✓" : "–"} ${label}`;
    ui.frontierTablesStatus.appendChild(chip);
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
      const isWarn = line.includes("\tWARN\t");
      const isErr = line.includes("\tERR\t");
      const isDecode = line.includes("\tDECODE\t");
      const isHex = line.includes("\tOUT\t") || line.includes("\tIN\t");

      if (filter === "notes" && !(isNote || isWarn || isErr)) continue;
      if (filter === "decode" && !isDecode) continue;
      if (filter === "hex" && !isHex) continue;
      if (q && !line.toLowerCase().includes(q)) continue;

      const div = document.createElement("div");
      div.className = "log-line";
      if (isErr || isWarn) div.classList.add("log-err");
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
  // Debug Mode gating (regular mode hides mock, USB hex/decode filters, refined init steps, JSON sidecar)
  const isDebug = Boolean(cfg.debug_mode);
  document.body.dataset.debug = String(isDebug);
  if (ui.btnDebugMode) {
    ui.btnDebugMode.setAttribute("aria-pressed", String(isDebug));
  }
  if (ui.tabLogLabel) {
    ui.tabLogLabel.textContent = isDebug ? t("drawer.log_debug") : t("drawer.log");
  }
  if (!isDebug && (appState.logFilter === "decode" || appState.logFilter === "hex")) {
    appState.logFilter = "all";
    document.querySelectorAll("#grp-log-filter .seg-btn").forEach((x) =>
      x.setAttribute("aria-checked", String(x.dataset.filter === "all"))
    );
  }

  if (ui.btnAuthor) {
    const hasAuthor = Boolean((cfg.author || "").trim() || (cfg.copyright || "").trim());
    ui.btnAuthor.classList.toggle("active", hasAuthor);
  }

  // Backend & safety
  document.querySelectorAll("[data-backend]").forEach((b) => {
    b.setAttribute("aria-checked", String(b.dataset.backend === cfg.backend));
    b.disabled = busy;
  });
  ui.btnMockOpts.classList.toggle("hidden", !isDebug || cfg.backend !== "mock");
  ui.btnMockOpts.disabled = busy;

  ui.selMockScenario.value = cfg.mock_scenario;
  ui.selMockScenario.disabled = busy;
  ui.rngMockFine.value = String(cfg.mock_fine_ms);
  ui.rngMockFine.disabled = busy;
  ui.lblMockFine.textContent = `${cfg.mock_fine_ms} ms`;
  if (document.activeElement !== ui.inpMockFrames) ui.inpMockFrames.value = String(cfg.frames);
  ui.inpMockFrames.disabled = lockedJob;

  ui.chkStartApp.checked = cfg.start_app;
  ui.chkAllowHw.checked = cfg.allow_hw;
  ui.chkPrescanForce.checked = cfg.prescan_force;
  ui.chkStartApp.disabled = busy;
  ui.chkAllowHw.disabled = busy;
  ui.chkPrescanForce.disabled = busy;

  // Safety badge status
  if (ui.btnSafety) {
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
  }

  // Init mask selector & debug/protocol overrides (left sidebar removed)
  const selMask = cfg.mask || "135f";
  document.querySelectorAll("[data-init-mask]").forEach((b) => {
    b.setAttribute("aria-checked", String(b.dataset.initMask === selMask));
    b.disabled = busy || lockedJob;
  });
  document.querySelectorAll(".token-chip").forEach((b) => {
    b.disabled = lockedJob;
  });
  if (ui.selCarrier) {
    ui.selCarrier.value = cfg.carrier;
    ui.selCarrier.disabled = lockedJob;
  }
  if (ui.selPrescanKind) {
    ui.selPrescanKind.value = cfg.prescan_kind;
    ui.selPrescanKind.disabled = lockedJob;
  }
  if (ui.chkCarrierInit) {
    ui.chkCarrierInit.checked = cfg.carrier_init;
    ui.chkCarrierInit.disabled = busy;
  }
  if (ui.inpAfcFull) {
    ui.inpAfcFull.value = String(cfg.afc_feed_full);
    ui.inpAfcFull.disabled = lockedJob;
  }
  if (ui.inpAfcHalf) {
    ui.inpAfcHalf.value = String(cfg.afc_feed_half);
    ui.inpAfcHalf.disabled = lockedJob;
  }
  if (ui.btnLoadPayload) ui.btnLoadPayload.disabled = lockedJob;
  if (ui.btnClearPayload) ui.btnClearPayload.classList.toggle("hidden", !cfg.payload_file);
  if (ui.lblPayloadStatus) {
    ui.lblPayloadStatus.textContent = cfg.payload_file
      ? `${cfg.payload_count} EC override(s) loaded`
      : "Using clean-room defaults";
  }
}

let platformUiApplied = null;
function syncPlatformUi(snap) {
  const plat = snap?.platform || "";
  if (!plat || plat === platformUiApplied) return;
  platformUiApplied = plat;
  document.body.dataset.platform = plat;

  const isMac = plat === "macos";
  const isWin = plat === "windows";
  const shortUsb = snap.usb_label || (isWin ? "WinUSB" : "USB");
  const fullUsb = isMac ? "SP500 via USB (IOKit)" : isWin ? "SP500 via WinUSB" : "SP500 via USB";

  document.querySelectorAll('[data-backend="usb"]').forEach((b) => {
    b.textContent = shortUsb;
  });
  document.querySelectorAll('[data-init-backend="usb"]').forEach((b) => {
    b.textContent = fullUsb;
  });
  if (ui.kbdAltF5) ui.kbdAltF5.textContent = isMac ? "⌥+F5" : "Alt+F5";
  if (ui.shortcutsMacNote) ui.shortcutsMacNote.classList.toggle("hidden", !isMac);
  if (ui.btnCopyAdj) ui.btnCopyAdj.title = isMac ? "Copy frame grade (⌘C)" : "Copy frame grade (Ctrl+C)";
  if (ui.btnPasteAdj) ui.btnPasteAdj.title = isMac ? "Paste copied grade (⌘V)" : "Paste copied grade (Ctrl+V)";
}

function applySnapshot(snap) {
  const prevPhase = appState.lastPhase;
  const prevFilm = appState.snap?.config.film;
  const prevFrameCount = appState.snap?.frames?.length || 0;
  appState.snap = snap;
  appState.lastPhase = snap.phase;
  syncPlatformUi(snap);

  // During live prescanning, track newly arriving frames immediately so the filmstrip and
  // loupe display each frame in real time as the scanner advances through the roll.
  if (snap.phase === "prescanning" && snap.frames.length > prevFrameCount) {
    appState.selectedFrame = snap.frames[snap.frames.length - 1].frame;
  }

  // Clear cached images if film type changed, roll reset, or whole-roll BaseDensity just finalized after prescan
  const ftSt = snap.config?.frontier_tables_status;
  const ftKey = `${Boolean(ftSt?.active)}:${ftSt?.loaded_count || 0}`;
  const ftChanged = Boolean(appState.prevFrontierTablesKey) && appState.prevFrontierTablesKey !== ftKey;
  appState.prevFrontierTablesKey = ftKey;
  const prescanJustFinished = prevPhase === "prescanning" && snap.phase === "adjusting";
  if (snap.frames.length === 0 || (prevFilm && prevFilm !== snap.config.film) || prescanJustFinished || ftChanged) {
    appState.thumbCache.clear();
    appState.loupeCache.clear();
    appState.neutralCache.clear();
  }
  if (snap.frames.length === 0) {
    appState.stickyLook = null;
    appState.batchPassSet.clear();
    if (appState.holdGrade) setHoldGradeUi(false);
  }
  const isAlignNow = snap.roll_stage === "aligning_frame";
  if (isAlignNow) {
    if (snap.carrier?.is_mfc) {
      stopAlignAutoConfirm();
    } else if (!appState.prevAlignStage && !snap.align_auto_failed) {
      startAlignAutoConfirm(ALIGN_AUTO_START_SECONDS);
    } else if (snap.align_auto_failed) {
      stopAlignAutoConfirm();
    }
    updateAlignAutoUi(snap);
    refreshRtScanCanvas();
  } else {
    stopAlignAutoConfirm();
  }
  appState.prevAlignStage = isAlignNow;

  // 10-second auto-export countdown when deferred roll finishes fine scanning
  const isReviewNow = snap.roll_stage === "reviewing" && !snap.busy;
  if (isReviewNow) {
    if (!appState.prevReviewStage && appState.reviewExportTimer === null) {
      startReviewExportCountdown(DEFERRED_EXPORT_AUTO_SECONDS);
    }
  } else {
    stopReviewExportCountdown();
  }
  appState.prevReviewStage = isReviewNow;

  // 30-second auto-next-roll countdown when a roll finishes
  const isCompleteNow =
    snap.roll_stage === "complete" &&
    snap.connected &&
    snap.initialized &&
    !snap.busy &&
    !isCarrierLocked(snap);
  if (isCompleteNow) {
    if (!appState.prevCompleteStage && appState.nextRollTimer === null) {
      startNextRollCountdown(NEXT_ROLL_AUTO_SECONDS);
    }
  } else {
    stopNextRollCountdown();
  }
  appState.prevCompleteStage = isCompleteNow;

  // Track film insert/removal on Stage 2 for 10-second auto-start countdown
  const onSetupIdle =
    snap.connected &&
    snap.initialized &&
    !snap.busy &&
    snap.frames.length === 0 &&
    snap.roll_stage === "idle" &&
    !isCarrierLocked(snap) &&
    (snap.config.backend === "mock" || snap.config.allow_hw);
  const hasFilmNow = Boolean(snap.film_detected);
  if (onSetupIdle && hasFilmNow) {
    if (!appState.prevFilmDetected && appState.autoStartTimer === null) {
      startAutoStartCountdown(10);
    }
  } else {
    stopAutoStartCountdown();
  }
  appState.prevFilmDetected = onSetupIdle && hasFilmNow;

  ui.version.textContent = `v${snap.version}`;

  const lockedJob = Boolean(snap.roll_settings_locked) || snap.busy || snap.phase === "adjusting";
  syncFormFromConfig(snap.config, lockedJob, snap.busy);

  // Connect button & LED
  ui.btnConnect.disabled = snap.busy;
  if (snap.busy && !snap.connected) {
    ui.connLed.className = "led led-info led-pulse";
    ui.btnConnectLabel.textContent = t("btn.connecting");
  } else if (snap.connected) {
    ui.connLed.className = snap.carrier_link_error ? "led led-error led-pulse" : "led led-ok";
    ui.btnConnectLabel.textContent = snap.busy ? t("btn.connecting") : t("btn.disconnect");
  } else if (snap.stage === "Loader") {
    ui.connLed.className = "led led-warn";
    ui.btnConnectLabel.textContent = t("btn.connect");
  } else {
    ui.connLed.className = "led led-off";
    ui.btnConnectLabel.textContent = t("btn.connect");
  }

  if (ui.activeRollActions) {
    ui.activeRollActions.classList.toggle("hidden", snap.roll_stage !== "adjusting");
  }
  if (ui.btnAcceptAll) ui.btnAcceptAll.classList.toggle("hidden", snap.roll_stage !== "adjusting");
  if (ui.btnPassAll) ui.btnPassAll.classList.toggle("hidden", snap.roll_stage !== "adjusting");
  if (ui.btnCancelRoll) {
    ui.btnCancelRoll.disabled = !snap.busy || snap.roll_stage === "exporting";
  }
  if (ui.btnFinishRoll) {
    ui.btnFinishRoll.classList.toggle("hidden", snap.roll_stage !== "reviewing" || snap.busy);
    updateFinishRollButtonLabel();
  }
  if (ui.btnNewRoll) {
    ui.btnNewRoll.classList.toggle("hidden", snap.roll_stage !== "complete" || snap.busy || isCarrierLocked(snap));
  }

  // Bottom status bar
  ui.statusText.textContent = snap.status;
  ui.statusLed.className = `led led-${snap.status_kind === "ok" ? "ok" : snap.status_kind === "warn" ? "warn" : snap.status_kind === "error" ? "error" : "info"}${snap.busy ? " led-pulse" : ""}`;

  updateStepper(snap);
  updateInitScreen(snap);
  updateRollSetupStage(snap);
  updateWorkerBanner(snap);
  updateBgExportUi(snap);
  updateHardwareTelemetry(snap);
  if (ui.authorDialog?.open) renderFrontierTablesStatus(snap.config?.frontier_tables_status);
  if (ftChanged && appState.selectedFrame !== null) {
    refreshSelectedFrameDisplay(false);
    renderFilmstripView();
    if (appState.viewMode === "contact") renderContactView();
  }
  updateOutputsTab(snap);

  // Smart frame selection on phase transitions (arbitrary frame numbers)
  if (snap.frames.length === 0) {
    appState.selectedFrame = null;
  } else if (prevPhase !== "adjusting" && snap.phase === "adjusting") {
    // Pick highest unconfirmed frame (handles both normal roll and SP500_GUI_AUTOSCAN)
    const firstEditable = [...snap.frames].reverse().find((f) => isFrameEditable(f));
    appState.selectedFrame = firstEditable ? firstEditable.frame : snap.frames[snap.frames.length - 1].frame;
  } else if (
    appState.selectedFrame === null ||
    !snap.frames.some((f) => f.frame === appState.selectedFrame)
  ) {
    const latestReady = [...snap.frames].reverse().find((f) => f.has_image);
    appState.selectedFrame = latestReady ? latestReady.frame : snap.frames[snap.frames.length - 1].frame;
  }

  updateViewportVisibility();
  updateInspectorPanel();
  renderFilmstripView();
  if (appState.viewMode === "contact") renderContactView();

  // Render any newly available or stale prescans (on prescan completion, paint first editable frame immediately)
  const film = snap.config.film;
  if (prescanJustFinished && appState.selectedFrame !== null) {
    const sel = appState.selectedFrame;
    ensureFrameRendered(sel, true, true).then(() => {
      refreshSelectedFrameDisplay(false);
      renderFilmstripView();
      if (appState.viewMode === "contact") renderContactView();
      return renderAllStaleThumbs();
    }).then(() => refreshSelectedFrameDisplay(false));
  } else {
    const hasStale = snap.frames.some((f) => {
      if (!f.has_image) return false;
      const c = appState.thumbCache.get(f.frame);
      return !c || c.key !== frameCacheKey(film, f.adjust, getFrameFrontier(f), Boolean(f.has_fine_image), f.frame_shift || 0);
    });
    if (hasStale) {
      renderAllStaleThumbs().then(() => refreshSelectedFrameDisplay(false));
    } else {
      refreshSelectedFrameDisplay(false);
    }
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

    // Continuous linear dragging (0.1 click resolution in [-10.0, +10.0])
    const valueFromPointer = (clientX) => {
      const r = track.getBoundingClientRect();
      const t = Math.max(0, Math.min(1, (clientX - r.left) / Math.max(1, r.width)));
      return clampAdjLinear(t * 20 - 10);
    };

    track.addEventListener("pointerdown", (e) => {
      dragging = true;
      track.setPointerCapture(e.pointerId);
      const f = getSelectedFrameDto();
      if (!isFrameToneEditable(f)) return;
      const v = valueFromPointer(e.clientX);
      if (Math.abs(v - (Number(f.adjust[chan]) || 0)) >= 0.005) {
        applyAdjustToSelected({ ...f.adjust, [chan]: v });
      }
    });
    track.addEventListener("pointermove", (e) => {
      if (!dragging) return;
      const f = getSelectedFrameDto();
      if (!isFrameToneEditable(f)) return;
      const v = valueFromPointer(e.clientX);
      if (Math.abs(v - (Number(f.adjust[chan]) || 0)) >= 0.005) {
        applyAdjustToSelected({ ...f.adjust, [chan]: v });
      }
    });
    track.addEventListener("pointerup", () => {
      dragging = false;
      track.blur();
    });
    track.addEventListener("pointercancel", () => {
      dragging = false;
      track.blur();
    });
    track.addEventListener("dblclick", () => {
      resetChannel(chan);
      track.blur();
    });
    // Wheel continues stepping in integer ±1 clicks
    track.addEventListener("wheel", (e) => {
      e.preventDefault();
      bumpChannel(chan, e.deltaY < 0 ? 1 : -1);
    }, { passive: false });
  });

  // Stepper buttons & Keypad buttons stay integer ±1 jumps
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

function installLegacyWebKitFallbacks() {
  // 1. Popover API fallback for macOS 11 Big Sur / macOS 12 Monterey (Safari < 17)
  if (!("popover" in HTMLElement.prototype)) {
    document.body.classList.add("no-native-popover");
    const popovers = Array.from(document.querySelectorAll("[popover]"));
    const closeAllPopovers = (exceptEl = null) => {
      for (const p of popovers) {
        if (p !== exceptEl) p.classList.remove("is-open-fallback");
      }
    };
    for (const p of popovers) {
      p.hidePopover = () => p.classList.remove("is-open-fallback");
      p.showPopover = () => {
        closeAllPopovers(p);
        p.classList.add("is-open-fallback");
      };
    }
    document.querySelectorAll("[popovertarget]").forEach((btn) => {
      const targetId = btn.getAttribute("popovertarget");
      const target = targetId ? document.getElementById(targetId) : null;
      if (!target) return;
      btn.addEventListener("click", (e) => {
        e.stopPropagation();
        const willOpen = !target.classList.contains("is-open-fallback");
        closeAllPopovers();
        if (willOpen) {
          target.classList.add("is-open-fallback");
          positionPopover(target, btn);
        }
      });
    });
    document.addEventListener("click", (e) => {
      if (e.target.closest("[popover]") || e.target.closest("[popovertarget]")) return;
      closeAllPopovers();
    });
    window.addEventListener("keydown", (e) => {
      if (e.key === "Escape") closeAllPopovers();
    });
  }

  // 2. HTML <dialog> showModal() fallback for macOS 11 Big Sur (Safari < 15.4)
  if (typeof HTMLDialogElement === "undefined" || !("showModal" in HTMLDialogElement.prototype)) {
    document.body.classList.add("no-native-dialog");
    const backdrop = document.createElement("div");
    backdrop.className = "modal-fallback-backdrop hidden";
    document.body.appendChild(backdrop);

    const dialogs = Array.from(document.querySelectorAll("dialog"));
    const syncBackdrop = () => {
      const anyOpen = dialogs.some((d) => d.classList.contains("is-open-fallback"));
      backdrop.classList.toggle("hidden", !anyOpen);
    };
    const closeAllDialogs = () => {
      for (const d of dialogs) d.close();
    };
    for (const dlg of dialogs) {
      Object.defineProperty(dlg, "open", {
        configurable: true,
        get() {
          return dlg.classList.contains("is-open-fallback");
        },
      });
      dlg.showModal = () => {
        dlg.classList.add("is-open-fallback");
        dlg.setAttribute("open", "");
        syncBackdrop();
      };
      dlg.close = () => {
        dlg.classList.remove("is-open-fallback");
        dlg.removeAttribute("open");
        syncBackdrop();
      };
    }
    backdrop.addEventListener("click", closeAllDialogs);
    window.addEventListener("keydown", (e) => {
      if (e.key === "Escape" && dialogs.some((d) => d.open)) {
        e.preventDefault();
        closeAllDialogs();
      }
    });
  }
}

function bindEvents() {
  installLegacyWebKitFallbacks();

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

  // Mask toggles (Stage 1 Init & Stage 2 Setup)
  document.querySelectorAll("[data-init-mask]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const val = btn.dataset.initMask;
      document.querySelectorAll("[data-init-mask]").forEach((b) =>
        b.setAttribute("aria-checked", String(b.dataset.initMask === val))
      );
      document.querySelectorAll("[data-setup-mask]").forEach((b) =>
        b.setAttribute("aria-checked", String(b.dataset.setupMask === val))
      );
      pushConfigUpdate(true);
    });
  });
  document.querySelectorAll("[data-setup-mask]").forEach((btn) => {
    btn.addEventListener("click", () => {
      if (appState.snap?.carrier?.is_mfc) return;
      const val = btn.dataset.setupMask;
      document.querySelectorAll("[data-setup-mask]").forEach((b) =>
        b.setAttribute("aria-checked", String(b.dataset.setupMask === val))
      );
      document.querySelectorAll("[data-init-mask]").forEach((b) =>
        b.setAttribute("aria-checked", String(b.dataset.initMask === val))
      );
      pushConfigUpdate(true);
    });
  });
  const activeMaskVal = () => appState.snap?.carrier?.is_mfc
    ? (appState.snap.config.mask || "135f")
    : (document.querySelector('[data-setup-mask][aria-checked="true"]')?.dataset.setupMask ||
      document.querySelector('[data-init-mask][aria-checked="true"]')?.dataset.initMask ||
      appState.snap?.config.mask ||
      "135f");
  if (ui.btnApplyMask) {
    ui.btnApplyMask.addEventListener("click", () => api.applyScanMask(activeMaskVal(), true));
  }
  if (ui.btnReidentifyCalib) {
    ui.btnReidentifyCalib.addEventListener("click", () => api.reidentifyCarrier(activeMaskVal(), true));
  }
  if (ui.btnReidentifyOnly) {
    ui.btnReidentifyOnly.addEventListener("click", () => api.reidentifyCarrier(activeMaskVal(), false));
  }
  if (ui.btnRecoveryMockRemove) {
    ui.btnRecoveryMockRemove.addEventListener("click", () => api.simulateMockCarrierEvent("remove"));
  }
  if (ui.btnRecoveryMockReinstall) {
    ui.btnRecoveryMockReinstall.addEventListener("click", () => api.simulateMockCarrierEvent("reinstall"));
  }
  if (ui.btnMockCarrierRemove) {
    ui.btnMockCarrierRemove.addEventListener("click", () => api.simulateMockCarrierEvent("remove"));
  }
  if (ui.btnMockCarrierJam) {
    ui.btnMockCarrierJam.addEventListener("click", () => api.simulateMockCarrierEvent("jam"));
  }
  if (ui.btnMockCarrierReinstall) {
    ui.btnMockCarrierReinstall.addEventListener("click", () => api.simulateMockCarrierEvent("reinstall"));
  }

  document.querySelectorAll("[data-setup-format]").forEach((btn) => {
    btn.addEventListener("click", () => {
      document.querySelectorAll("[data-setup-format]").forEach((b) =>
        b.setAttribute("aria-checked", String(b === btn))
      );
      pushConfigUpdate(true);
    });
  });
  document.querySelectorAll("[data-setup-ir]").forEach((btn) => {
    btn.addEventListener("click", () => {
      document.querySelectorAll("[data-setup-ir]").forEach((b) =>
        b.setAttribute("aria-checked", String(b === btn))
      );
      pushConfigUpdate(true);
    });
  });
  if (ui.chkSetupAutoExp) ui.chkSetupAutoExp.addEventListener("change", () => pushConfigUpdate(true));
  if (ui.chkSetupAlsoRaw) ui.chkSetupAlsoRaw.addEventListener("change", () => pushConfigUpdate(true));
  if (ui.chkSetupEject) ui.chkSetupEject.addEventListener("change", () => pushConfigUpdate(true));
  if (ui.chkSetupManualAlign) ui.chkSetupManualAlign.addEventListener("change", () => pushConfigUpdate(true));

  // Form change bindings (popovers + debug hardware overrides)
  [
    ui.chkStartApp,
    ui.chkAllowHw,
    ui.chkPrescanForce,
    ui.selMockScenario,
    ui.selCarrier,
    ui.selPrescanKind,
    ui.chkCarrierInit,
  ].filter(Boolean).forEach((el) => el.addEventListener("change", () => pushConfigUpdate(true)));

  [ui.inpMockFrames, ui.inpAfcFull, ui.inpAfcHalf]
    .filter(Boolean)
    .forEach((el) => el.addEventListener("input", () => pushConfigUpdate(false)));

  const applyShiftedOrderId = (rawDigits, commit = false) => {
    const d = getActiveOrderIdDigits();
    const curCfg = appState.snap?.config;
    const prevIdStr = curCfg
      ? (curCfg.order_id_str || formatOrderId(curCfg.roll_id ?? 1, d))
      : "";
    const nextIdStr = String(rawDigits ?? "").replace(/\D/g, "").padStart(d, "0").slice(-d);
    if (ui.inpSetupOrderId) {
      ui.inpSetupOrderId.value = nextIdStr;
      if (document.activeElement === ui.inpSetupOrderId) {
        try {
          ui.inpSetupOrderId.setSelectionRange(d, d);
        } catch (_) {}
      }
    }
    if (
      ui.inpSetupRoll &&
      (!ui.inpSetupRoll.value.trim() ||
        ui.inpSetupRoll.value.trim() === prevIdStr ||
        /^\d{3,6}$/.test(ui.inpSetupRoll.value.trim()))
    ) {
      ui.inpSetupRoll.value = nextIdStr;
    }
    pushConfigUpdate(commit);
  };
  if (ui.inpSetupOrderId) {
    const el = ui.inpSetupOrderId;
    el.addEventListener("keydown", (e) => {
      if (e.ctrlKey || e.metaKey || e.altKey) return;
      if (["Tab", "ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Home", "End", "Escape"].includes(e.key)) {
        return;
      }
      const d = getActiveOrderIdDigits();
      const val = el.value || "";
      const curDigits = val.replace(/\D/g, "");
      const hasFullSel =
        typeof el.selectionStart === "number" &&
        typeof el.selectionEnd === "number" &&
        el.selectionStart === 0 &&
        el.selectionEnd === val.length &&
        val.length > 0;
      if (/^[0-9]$/.test(e.key)) {
        e.preventDefault();
        const next = hasFullSel
          ? "0".repeat(d - 1) + e.key
          : (curDigits.padStart(d, "0") + e.key).slice(-d);
        applyShiftedOrderId(next, false);
        return;
      }
      if (e.key === "Backspace") {
        e.preventDefault();
        const next = hasFullSel
          ? "0".repeat(d)
          : ("0" + curDigits.padStart(d, "0")).slice(0, d);
        applyShiftedOrderId(next, false);
        return;
      }
      if (e.key === "Delete") {
        e.preventDefault();
        applyShiftedOrderId("0".repeat(d), false);
        return;
      }
      if (e.key === "Enter") {
        e.preventDefault();
        applyShiftedOrderId(curDigits, true);
        return;
      }
      if (e.key.length === 1) {
        e.preventDefault();
      }
    });
    el.addEventListener("paste", (e) => {
      e.preventDefault();
      const pasted = e.clipboardData?.getData("text") || "";
      const digitsOnly = pasted.replace(/\D/g, "");
      if (!digitsOnly) return;
      const d = getActiveOrderIdDigits();
      const val = el.value || "";
      const curDigits = val.replace(/\D/g, "");
      const hasFullSel =
        typeof el.selectionStart === "number" &&
        typeof el.selectionEnd === "number" &&
        el.selectionStart === 0 &&
        el.selectionEnd === val.length &&
        val.length > 0;
      const next = hasFullSel
        ? digitsOnly.padStart(d, "0").slice(-d)
        : (curDigits.padStart(d, "0") + digitsOnly).slice(-d);
      applyShiftedOrderId(next, true);
    });
    el.addEventListener("input", () => applyShiftedOrderId(el.value, false));
    el.addEventListener("blur", () => applyShiftedOrderId(el.value, true));
  }

  if (ui.btnAuthorResetFolderTemplate) {
    ui.btnAuthorResetFolderTemplate.addEventListener("click", () => {
      if (ui.inpAuthorFolderTemplate) ui.inpAuthorFolderTemplate.value = DEFAULT_FOLDER_TEMPLATE;
      if (ui.lblAuthorFolderPreview) ui.lblAuthorFolderPreview.textContent = DEFAULT_FOLDER_TEMPLATE;
    });
  }

  document.querySelectorAll(".token-chip[data-tpl-token]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const token = btn.dataset.tplToken;
      const target = ui.inpAuthorFolderTemplate;
      insertTemplateToken(target, token);
      if (ui.lblAuthorFolderPreview && target) ui.lblAuthorFolderPreview.textContent = target.value;
    });
  });
  if (ui.rngSetupJpegQuality) {
    ui.rngSetupJpegQuality.addEventListener("input", () => {
      if (ui.lblSetupJpegQuality) ui.lblSetupJpegQuality.textContent = `${ui.rngSetupJpegQuality.value}%`;
      pushConfigUpdate(false);
    });
  }
  if (ui.rngMockFine) {
    ui.rngMockFine.addEventListener("input", () => {
      if (ui.lblMockFine) ui.lblMockFine.textContent = `${ui.rngMockFine.value} ms`;
      pushConfigUpdate(false);
    });
  }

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

  // Stage 1: Init Screen controls
  document.querySelectorAll("[data-init-backend]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const val = btn.dataset.initBackend;
      document.querySelectorAll("[data-backend]").forEach((b) =>
        b.setAttribute("aria-checked", String(b.dataset.backend === val))
      );
      pushConfigUpdate(true);
    });
  });
  if (ui.chkInitCalibrate) {
    ui.chkInitCalibrate.addEventListener("change", () => pushConfigUpdate(true));
  }
  ui.btnInitPrimary.addEventListener("click", async () => {
    const snap = appState.snap;
    if (!snap || snap.busy) return;
    if (snap.connected && !snap.initialized && (snap.config.backend === "mock" || snap.config.allow_hw)) {
      await api.prepareScanner(0);
    } else {
      await api.connect();
    }
  });
  ui.btnInitDiagnostics.addEventListener("click", () => setDrawerOpen(true, "hardware"));

  // Stage 2: Roll Setup controls (standalone — left sidebar removed)
  document.querySelectorAll("[data-setup-res]").forEach((btn) => {
    btn.addEventListener("click", () => {
      document.querySelectorAll("[data-setup-res]").forEach((b) =>
        b.setAttribute("aria-checked", String(b === btn))
      );
      pushConfigUpdate(true);
    });
  });
  document.querySelectorAll("[data-setup-film]").forEach((btn) => {
    btn.addEventListener("click", () => {
      document.querySelectorAll("[data-setup-film]").forEach((b) =>
        b.setAttribute("aria-checked", String(b === btn))
      );
      pushConfigUpdate(true);
    });
  });
  [
    ui.inpSetupRequestUser,
    ui.inpSetupRoll,
    ui.inpSetupCamera,
    ui.inpSetupLens,
    ui.inpSetupFilmStock,
  ].filter(Boolean).forEach((el) => el.addEventListener("input", () => pushConfigUpdate(false)));
  document.querySelectorAll("[data-setup-af]").forEach((btn) => {
    btn.addEventListener("click", async () => {
      const val = btn.dataset.setupAf;
      const cur = readConfigFromDom();
      if (!cur || !hasTauri()) return;
      cur.af_mode = val;
      try {
        const snap = await api.updateConfig(cur);
        applySnapshot(snap);
      } catch (err) {
        console.error("update_config af_mode failed:", err);
      }
    });
  });
  if (ui.btnSetupOpenSettings) {
    ui.btnSetupOpenSettings.addEventListener("click", () => {
      if (ui.btnAuthor) ui.btnAuthor.click();
    });
  }
  if (ui.btnSetupManageFormats) {
    ui.btnSetupManageFormats.addEventListener("click", () => {
      if (ui.btnAuthor) ui.btnAuthor.click();
      window.setTimeout(() => {
        if (ui.settingsFormatsSection && ui.settingsFormatsSection.scrollIntoView) {
          ui.settingsFormatsSection.scrollIntoView({ behavior: "smooth", block: "start" });
        }
      }, 60);
    });
  }
  if (ui.btnContactConfirmBatch) {
    ui.btnContactConfirmBatch.addEventListener("click", () => confirmCurrentContactBatch());
  }
  ui.btnSetupStart.addEventListener("click", () => {
    stopAutoStartCountdown();
    api.startRoll();
  });
  if (ui.btnCountdownPause) {
    ui.btnCountdownPause.addEventListener("click", () => {
      appState.autoStartPaused = !appState.autoStartPaused;
      if (appState.snap) updateAutoStartUi(appState.snap);
    });
  }
  if (ui.btnMockInsertFilm) {
    ui.btnMockInsertFilm.addEventListener("click", () => api.simulateMockFilmInsert());
  }
  ui.btnInsertCancel.addEventListener("click", () => api.cancelRoll());
  const bindAlignJogButton = (btn, key) => {
    if (!btn) return;
    let holdTimer = null;
    let holding = false;
    let pointerDownActive = false;
    let suppressNextClick = false;
    const endPress = (sendStepIfShort) => {
      if (holdTimer !== null) {
        clearTimeout(holdTimer);
        holdTimer = null;
      }
      if (!pointerDownActive) return;
      pointerDownActive = false;
      if (holding) {
        holding = false;
        api.shiftFilm("release");
      } else if (sendStepIfShort) {
        api.shiftFilm(key);
      }
    };
    btn.addEventListener("pointerdown", (ev) => {
      if (ev.button !== 0) return;
      pauseAlignAutoConfirm();
      pointerDownActive = true;
      holding = false;
      suppressNextClick = true;
      holdTimer = window.setTimeout(() => {
        holdTimer = null;
        if (!pointerDownActive) return;
        holding = true;
        api.shiftFilm(`${key}_hold`);
      }, 220);
    });
    btn.addEventListener("pointerup", () => endPress(true));
    btn.addEventListener("pointercancel", () => endPress(false));
    btn.addEventListener("pointerleave", () => {
      if (holding) endPress(false);
    });
    btn.addEventListener("click", () => {
      if (suppressNextClick) {
        suppressNextClick = false;
        return;
      }
      pauseAlignAutoConfirm();
      api.shiftFilm(key);
    });
  };
  bindAlignJogButton(ui.btnShiftFrameBack, "frame_back");
  bindAlignJogButton(ui.btnShiftMicroBack, "micro_back");
  if (ui.btnShiftFineBack) {
    ui.btnShiftFineBack.addEventListener("click", () => {
      pauseAlignAutoConfirm();
      api.shiftFilm("fine_back");
    });
  }
  if (ui.btnShiftFineFwd) {
    ui.btnShiftFineFwd.addEventListener("click", () => {
      pauseAlignAutoConfirm();
      api.shiftFilm("fine_fwd");
    });
  }
  bindAlignJogButton(ui.btnShiftMicroFwd, "micro_fwd");
  bindAlignJogButton(ui.btnShiftFrameFwd, "frame_fwd");
  if (ui.btnShiftStop) {
    ui.btnShiftStop.addEventListener("click", () => {
      pauseAlignAutoConfirm();
      api.shiftFilm("stop");
    });
  }
  if (ui.btnAlignPauseAuto) {
    ui.btnAlignPauseAuto.addEventListener("click", () => {
      if (appState.alignAutoSec === null) return;
      appState.alignAutoPaused = !appState.alignAutoPaused;
      if (appState.snap) {
        updateAlignAutoUi(appState.snap);
        updateRollSetupStage(appState.snap);
      }
    });
  }
  if (ui.btnAlignConfirm) {
    ui.btnAlignConfirm.addEventListener("click", () => {
      stopAlignAutoConfirm();
      if (ui.alignFrameCard) ui.alignFrameCard.classList.add("hidden");
      api.confirmFirstFrame();
    });
  }
  if (ui.btnAlignCancel) {
    ui.btnAlignCancel.addEventListener("click", () => {
      stopAlignAutoConfirm();
      api.cancelFirstFrame();
    });
  }
  if (ui.btnFinishMfcRoll) {
    ui.btnFinishMfcRoll.addEventListener("click", () => {
      stopAlignAutoConfirm();
      api.finishMfcRoll();
    });
  }

  // Right-Panel Roll & Hardware Actions
  if (ui.btnAcceptAll) ui.btnAcceptAll.addEventListener("click", () => api.confirmAllRemaining());
  if (ui.btnPassAll) ui.btnPassAll.addEventListener("click", () => api.passAllRemaining());
  if (ui.btnCancelRoll) ui.btnCancelRoll.addEventListener("click", () => api.cancelRoll());
  if (ui.btnFinishRoll) {
    ui.btnFinishRoll.addEventListener("click", () => {
      stopReviewExportCountdown();
      api.finishRoll();
    });
  }
  if (ui.btnNewRoll) ui.btnNewRoll.addEventListener("click", () => startNextRoll());

  // Folder / Payload / Calibrate / Eject / Watch
  const triggerOpticalCalibrate = () => {
    const snap = appState.snap;
    if (!snap || snap.busy) return;
    if ((snap.carrier_recovery_stage || "none") === "ready_to_confirm") {
      api.reidentifyCarrier(activeMaskVal(), true);
    } else {
      api.calibrateScanner();
    }
  };
  if (ui.btnTopbarCalibrate) {
    ui.btnTopbarCalibrate.addEventListener("click", triggerOpticalCalibrate);
  }
  if (ui.btnSetupCalibrate) {
    ui.btnSetupCalibrate.addEventListener("click", triggerOpticalCalibrate);
  }
  if (ui.btnCalibrate) {
    ui.btnCalibrate.addEventListener("click", (e) => {
      e.stopPropagation();
      triggerOpticalCalibrate();
    });
  }
  if (ui.btnEjectFilm) ui.btnEjectFilm.addEventListener("click", () => api.ejectFilm());
  if (ui.btnOpenOut) {
    ui.btnOpenOut.addEventListener("click", () => {
      if (appState.snap) api.openFolder(appState.snap.config.effective_out_dir || appState.snap.config.out_dir);
    });
  }
  if (ui.btnOutputsOpenDir) {
    ui.btnOutputsOpenDir.addEventListener("click", () => {
      if (appState.snap) api.openFolder(appState.snap.config.effective_out_dir || appState.snap.config.out_dir);
    });
  }
  if (ui.btnOpenLogDir) {
    ui.btnOpenLogDir.addEventListener("click", () => {
      if (appState.snap?.log_path) api.openFolder(appState.snap.log_path);
    });
  }
  if (ui.btnLoadPayload) {
    ui.btnLoadPayload.addEventListener("click", async () => {
      try {
        const snap = await api.pickPayloadFile();
        if (snap) applySnapshot(snap);
      } catch (err) {
        ui.statusText.textContent = `Payload load error: ${err}`;
      }
    });
  }
  if (ui.btnImportUnit) {
    ui.btnImportUnit.addEventListener("click", async () => {
      try {
        const snap = await api.importUnitProfile();
        if (snap) applySnapshot(snap);
      } catch (err) {
        ui.statusText.textContent = t("unit.import_failed", { err: String(err) });
      }
    });
  }
  if (ui.btnClearPayload) {
    ui.btnClearPayload.addEventListener("click", async () => {
      const snap = await api.clearPayloadFile();
      applySnapshot(snap);
    });
  }
  if (ui.btnWatch) {
    ui.btnWatch.addEventListener("click", () => {
      setDrawerOpen(true, "hardware");
      api.watchScanner(60000);
    });
  }
  document.querySelectorAll("[data-hw-open]").forEach((chip) => {
    chip.addEventListener("click", (e) => {
      e.stopPropagation();
      setDrawerOpen(true, "hardware");
    });
  });

  // Drawer Toggles
  ui.btnToggleDrawer.addEventListener("click", () => setDrawerOpen(!appState.drawerOpen));
  ui.btnDrawerChevron.addEventListener("click", (e) => {
    e.stopPropagation();
    setDrawerOpen(!appState.drawerOpen);
  });
  ui.drawerBar.addEventListener("click", (e) => {
    if (e.target.closest(".drawer-tab") || e.target.closest("#btn-debug-mode") || e.target.closest("#btn-calibrate") || e.target.closest("[data-hw-open]")) return;
    setDrawerOpen(!appState.drawerOpen);
  });
  if (ui.btnDebugMode) {
    ui.btnDebugMode.addEventListener("click", async (e) => {
      e.stopPropagation();
      const cur = Boolean(appState.snap?.config?.debug_mode);
      const next = !cur;
      if (hasTauri()) {
        const snap = await api.setDebugMode(next);
        applySnapshot(snap);
        if (appState.drawerOpen && appState.drawerTab === "log") {
          refreshLogs();
        }
      } else {
        document.body.dataset.debug = String(next);
        ui.btnDebugMode.setAttribute("aria-pressed", String(next));
      }
    });
  }
  if (ui.selLanguage) {
    ui.selLanguage.value = getLang();
    ui.selLanguage.addEventListener("change", () => {
      setLang(ui.selLanguage.value);
    });
  }
  if (ui.btnAuthor && ui.authorDialog) {
    const updateCsMiniPreview = () => {
      const enabled = Boolean(ui.chkCsEnabled?.checked);
      if (ui.csSettingsFields) {
        ui.csSettingsFields.classList.toggle("disabled-block", !enabled);
      }
      const style = ui.selCsStyle?.value || "fuji";
      const accent = /^#[0-9a-fA-F]{6}$/.test(ui.inpCsAccent?.value?.trim() || "")
        ? ui.inpCsAccent.value.trim()
        : "#00915A";
      const rawTitle = (ui.inpCsTitle?.value || "").trim();
      const title = rawTitle || (style === "fuji" ? "FUJIFILM" : "INDEX PRINT");
      const sub = (ui.inpCsSubtitle?.value || "").trim();
      const hasLogo = Boolean((ui.inpCsLogo?.value || "").trim());
      if (ui.csMiniPreview) {
        ui.csMiniPreview.classList.toggle("dark", style === "dark");
      }
      if (ui.csMiniBar) {
        ui.csMiniBar.style.background = accent;
        ui.csMiniBar.style.display = style === "minimal" ? "none" : "block";
      }
      if (ui.csMiniBadge) {
        ui.csMiniBadge.style.background = accent;
        ui.csMiniBadge.textContent = hasLogo ? "IMG" : "F";
        ui.csMiniBadge.style.display = style === "minimal" && !hasLogo ? "none" : "inline-flex";
      }
      if (ui.csMiniTitle) ui.csMiniTitle.textContent = title;
      if (ui.csMiniSub) ui.csMiniSub.textContent = sub || "INDEX PRINT";
      if (ui.csMiniFoot) {
        const foot = (ui.inpCsFooter?.value || "").trim();
        ui.csMiniFoot.textContent = foot || "2:3 • 6×7 (42) / 6×14 (84)";
      }
    };

    const updateFormatSummary = () => {
      if (!ui.fmtManagerSummary) return;
      const enabled = appState.draftFormatPresets.filter((p) => p.visible !== false);
      const activeId = appState.snap?.config?.active_format_id || "";
      const active = appState.draftFormatPresets.find((p) => p.id === activeId);
      const listTxt = enabled
        .map((p) => `${p.label || p.id} (${p.mag_rate_pct || 100}%)`)
        .join(" · ");
      ui.fmtManagerSummary.textContent = t("dlg.fmt_summary")
        .replace("{count}", String(enabled.length))
        .replace("{active}", active ? `${active.label || active.id} (${active.mag_rate_pct || 100}%)` : activeId || "-")
        .replace("{list}", listTxt || "-");
    };

    const renderFormatManager = () => {
      if (!ui.fmtManagerList) return;
      ui.fmtManagerList.innerHTML = "";
      appState.draftFormatPresets.forEach((p, idx) => {
        const row = document.createElement("div");
        row.className = "fmt-row";

        const chkVis = document.createElement("input");
        chkVis.type = "checkbox";
        chkVis.checked = p.visible !== false;
        chkVis.title = "Show on Stage 2";
        chkVis.addEventListener("change", () => { p.visible = chkVis.checked; updateFormatSummary(); });

        const inpLbl = document.createElement("input");
        inpLbl.type = "text";
        inpLbl.value = p.label || "";
        inpLbl.addEventListener("input", () => { p.label = inpLbl.value; updateFormatSummary(); });

        const syncPresetOutputDef = () => {
          p.output_def = (p.target_long > 0 && p.target_short > 0) ? "custom" : "native";
        };

        const selMode = document.createElement("select");
        ["Mode0", "Mode1", "Mode2"].forEach((m) => {
          const o = document.createElement("option");
          o.value = m;
          o.textContent = m;
          if ((p.scan_mode || "Mode2") === m) o.selected = true;
          selMode.appendChild(o);
        });
        selMode.addEventListener("change", () => {
          p.scan_mode = selMode.value;
          syncPresetOutputDef();
          updateFormatSummary();
        });

        const inpW = document.createElement("input");
        inpW.type = "number";
        inpW.min = "0";
        inpW.max = "10000";
        inpW.value = String(p.target_long || 0);
        inpW.title = "Long edge px (0 = native)";
        inpW.addEventListener("input", () => {
          p.target_long = Math.max(0, Number(inpW.value) || 0);
          syncPresetOutputDef();
          updateFormatSummary();
        });

        const inpH = document.createElement("input");
        inpH.type = "number";
        inpH.min = "0";
        inpH.max = "10000";
        inpH.value = String(p.target_short || 0);
        inpH.title = "Short edge px (0 = native)";
        inpH.addEventListener("input", () => {
          p.target_short = Math.max(0, Number(inpH.value) || 0);
          syncPresetOutputDef();
          updateFormatSummary();
        });

        const inpMag = document.createElement("input");
        inpMag.type = "number";
        inpMag.min = "50";
        inpMag.max = "200";
        inpMag.value = String(p.mag_rate_pct || 100);
        inpMag.title = "0241 Print Magnification % (50–200; 85 = Bobach/wide)";
        inpMag.addEventListener("input", () => {
          p.mag_rate_pct = Math.max(50, Math.min(200, Number(inpMag.value) || 100));
          updateFormatSummary();
        });

        const chkCtr = document.createElement("input");
        chkCtr.type = "checkbox";
        chkCtr.checked = Boolean(p.auto_center);
        chkCtr.title = "Auto-center frame opening (enabled for widened 85% Bobach gates)";
        chkCtr.addEventListener("change", () => { p.auto_center = chkCtr.checked; });

        const btnDel = document.createElement("button");
        btnDel.type = "button";
        btnDel.className = "icon-btn";
        btnDel.textContent = "×";
        btnDel.disabled = Boolean(p.builtin);
        btnDel.title = p.builtin ? "Built-in preset (uncheck to hide)" : "Delete custom format";
        btnDel.addEventListener("click", () => {
          appState.draftFormatPresets.splice(idx, 1);
          renderFormatManager();
        });

        row.append(chkVis, inpLbl, selMode, inpW, inpH, inpMag, chkCtr, btnDel);
        ui.fmtManagerList.appendChild(row);
      });
      updateFormatSummary();
    };

    ui.btnAuthor.addEventListener("click", () => {
      const cfg = appState.snap?.config;
      if (ui.inpAuthorName) ui.inpAuthorName.value = cfg?.author || "";
      if (ui.inpAuthorCopyright) ui.inpAuthorCopyright.value = cfg?.copyright || "";
      if (ui.inpAuthorOutdir) ui.inpAuthorOutdir.value = cfg?.out_dir || "";
      if (ui.selAuthorOrderDigits) ui.selAuthorOrderDigits.value = String(getActiveOrderIdDigits(cfg));
      if (ui.inpAuthorFolderTemplate) ui.inpAuthorFolderTemplate.value = cfg?.folder_template || DEFAULT_FOLDER_TEMPLATE;
      if (ui.lblAuthorFolderPreview) ui.lblAuthorFolderPreview.textContent = cfg?.folder_template || DEFAULT_FOLDER_TEMPLATE;
      if (ui.selAuthorAfMode) ui.selAuthorAfMode.value = cfg?.af_mode || "each-film";
      if (ui.inpAuthorFocusOffset) ui.inpAuthorFocusOffset.value = ((cfg?.focus_offset_001mm || 0) * 0.01).toFixed(2);
      if (ui.inpAuthorMaskX) ui.inpAuthorMaskX.value = ((cfg?.mask_offset_x_001mm || 0) * 0.01).toFixed(2);
      if (ui.inpAuthorMaskY) ui.inpAuthorMaskY.value = ((cfg?.mask_offset_y_001mm || 0) * 0.01).toFixed(2);
      if (ui.inpAuthorAfcFull) ui.inpAuthorAfcFull.value = ((cfg?.afc_feed_full || 3810) * 0.01).toFixed(2);
      if (ui.inpAuthorAfcHalf) ui.inpAuthorAfcHalf.value = ((cfg?.afc_feed_half || 1940) * 0.01).toFixed(2);
      if (ui.selAuthorFeedMode) ui.selAuthorFeedMode.value = cfg?.fixed_feed_mode ? "fixed" : "auto";
      const sourcePresets = Array.isArray(cfg?.format_presets) && cfg.format_presets.length > 0
        ? cfg.format_presets
        : FALLBACK_FORMAT_PRESETS;
      appState.draftFormatPresets = sourcePresets.map((p) => Object.assign({}, p));
      renderFormatManager();
      if (ui.chkDeferredExport) ui.chkDeferredExport.checked = cfg?.deferred_export !== false;
      if (ui.chkUseFrontierTables) ui.chkUseFrontierTables.checked = Boolean(cfg?.use_frontier_tables);
      renderFrontierTablesStatus(cfg?.frontier_tables_status);
      if (ui.chkCsEnabled) ui.chkCsEnabled.checked = cfg?.contact_sheet_enabled !== false;
      if (ui.selCsStyle) ui.selCsStyle.value = cfg?.contact_sheet_style || "fuji";
      const acc = cfg?.contact_sheet_accent || "#00915A";
      if (ui.inpCsAccent) ui.inpCsAccent.value = acc;
      if (ui.inpCsAccentColor) ui.inpCsAccentColor.value = /^#[0-9a-fA-F]{6}$/.test(acc) ? acc : "#00915a";
      if (ui.inpCsTitle) ui.inpCsTitle.value = cfg?.contact_sheet_title || "";
      if (ui.inpCsSubtitle) ui.inpCsSubtitle.value = cfg?.contact_sheet_subtitle ?? "FRONTIER SP500 - INDEX PRINT";
      if (ui.inpCsFooter) ui.inpCsFooter.value = cfg?.contact_sheet_footer || "";
      if (ui.inpCsLogo) ui.inpCsLogo.value = cfg?.contact_sheet_logo_path || "";
      if (ui.inpCsBg) ui.inpCsBg.value = cfg?.contact_sheet_bg_path || "";
      updateCsMiniPreview();
      ui.authorDialog.showModal();
    });

    ui.btnFmtAdd?.addEventListener("click", () => {
      const id = `custom_${Date.now()}`;
      appState.draftFormatPresets.push({
        id,
        label: "Custom (85%)",
        output_def: "custom",
        scan_mode: "Mode2",
        target_short: 2400,
        target_long: 3600,
        mag_rate_pct: 85,
        auto_center: true,
        visible: true,
        builtin: false,
      });
      renderFormatManager();
      if (ui.fmtManagerList) {
        ui.fmtManagerList.scrollTop = ui.fmtManagerList.scrollHeight;
        const rows = ui.fmtManagerList.querySelectorAll(".fmt-row");
        const lastRow = rows[rows.length - 1];
        const labelInput = lastRow?.querySelector('input[type="text"]');
        if (labelInput) {
          labelInput.focus();
          labelInput.select();
        }
      }
    });

    ui.btnAuthorBrowseOutdir?.addEventListener("click", async () => {
      if (!hasTauri()) return;
      const picked = await api.pickOutputFolder();
      if (picked && ui.inpAuthorOutdir) {
        ui.inpAuthorOutdir.value = picked;
      }
    });

    ui.inpAuthorFolderTemplate?.addEventListener("input", () => {
      if (ui.lblAuthorFolderPreview) ui.lblAuthorFolderPreview.textContent = ui.inpAuthorFolderTemplate.value;
    });

    ui.chkCsEnabled?.addEventListener("change", updateCsMiniPreview);
    ui.selCsStyle?.addEventListener("change", updateCsMiniPreview);
    ui.inpCsTitle?.addEventListener("input", updateCsMiniPreview);
    ui.inpCsSubtitle?.addEventListener("input", updateCsMiniPreview);
    ui.inpCsFooter?.addEventListener("input", updateCsMiniPreview);
    ui.inpCsLogo?.addEventListener("input", updateCsMiniPreview);
    ui.inpCsAccentColor?.addEventListener("input", () => {
      if (ui.inpCsAccent) ui.inpCsAccent.value = ui.inpCsAccentColor.value.toUpperCase();
      updateCsMiniPreview();
    });
    ui.inpCsAccent?.addEventListener("input", () => {
      const v = ui.inpCsAccent.value.trim();
      if (/^#[0-9a-fA-F]{6}$/.test(v) && ui.inpCsAccentColor) {
        ui.inpCsAccentColor.value = v;
      }
      updateCsMiniPreview();
    });
    ui.btnCsLogoBrowse?.addEventListener("click", async () => {
      if (!hasTauri()) return;
      const picked = await api.pickContactSheetImage("logo");
      if (picked && ui.inpCsLogo) {
        ui.inpCsLogo.value = picked;
        updateCsMiniPreview();
      }
    });
    ui.btnCsLogoClear?.addEventListener("click", () => {
      if (ui.inpCsLogo) ui.inpCsLogo.value = "";
      updateCsMiniPreview();
    });
    ui.btnCsBgBrowse?.addEventListener("click", async () => {
      if (!hasTauri()) return;
      const picked = await api.pickContactSheetImage("background");
      if (picked && ui.inpCsBg) {
        ui.inpCsBg.value = picked;
        updateCsMiniPreview();
      }
    });
    ui.btnCsBgClear?.addEventListener("click", () => {
      if (ui.inpCsBg) ui.inpCsBg.value = "";
      updateCsMiniPreview();
    });

    const closeAuthor = () => ui.authorDialog.close();
    ui.btnCloseAuthor?.addEventListener("click", closeAuthor);
    ui.btnAuthorCancel?.addEventListener("click", closeAuthor);
    ui.btnImportFrontierTables?.addEventListener("click", async () => {
      if (!hasTauri()) return;
      try {
        const snap = await api.importFrontierTables();
        if (snap) {
          if (ui.chkUseFrontierTables) ui.chkUseFrontierTables.checked = Boolean(snap.config?.use_frontier_tables);
          applySnapshot(snap);
        }
      } catch (err) {
        console.error("import_frontier_tables failed:", err);
        window.alert(String(err));
      }
    });
    ui.btnClearFrontierTables?.addEventListener("click", async () => {
      if (!hasTauri()) return;
      try {
        const snap = await api.clearFrontierTables();
        if (snap) {
          if (ui.chkUseFrontierTables) ui.chkUseFrontierTables.checked = false;
          applySnapshot(snap);
        }
      } catch (err) {
        console.error("clear_frontier_tables failed:", err);
        window.alert(String(err));
      }
    });
    ui.btnAuthorSave?.addEventListener("click", async () => {
      const settings = {
        author: ui.inpAuthorName?.value || "",
        copyright: ui.inpAuthorCopyright?.value || "",
        deferred_export: Boolean(ui.chkDeferredExport?.checked),
        use_frontier_tables: Boolean(ui.chkUseFrontierTables?.checked),
        contact_sheet_enabled: Boolean(ui.chkCsEnabled?.checked),
        contact_sheet_style: ui.selCsStyle?.value || "fuji",
        contact_sheet_title: ui.inpCsTitle?.value || "",
        contact_sheet_subtitle: ui.inpCsSubtitle?.value || "",
        contact_sheet_accent: ui.inpCsAccent?.value || "#00915A",
        contact_sheet_logo_path: ui.inpCsLogo?.value || "",
        contact_sheet_bg_path: ui.inpCsBg?.value || "",
        contact_sheet_footer: ui.inpCsFooter?.value || "",
        out_dir: ui.inpAuthorOutdir?.value || null,
        order_id_digits: clampOrderIdDigits(ui.selAuthorOrderDigits?.value),
        folder_template: ui.inpAuthorFolderTemplate?.value || null,
        af_mode: ui.selAuthorAfMode?.value || null,
        focus_offset_001mm: Math.round((Number(ui.inpAuthorFocusOffset?.value) || 0) * 100),
        mask_offset_x_001mm: Math.round((Number(ui.inpAuthorMaskX?.value) || 0) * 100),
        mask_offset_y_001mm: Math.round((Number(ui.inpAuthorMaskY?.value) || 0) * 100),
        afc_feed_full: Math.max(3600, Math.min(4000, Math.round((Number(ui.inpAuthorAfcFull?.value) || 38.10) * 100))),
        afc_feed_half: Math.max(1900, Math.min(2000, Math.round((Number(ui.inpAuthorAfcHalf?.value) || 19.40) * 100))),
        fixed_feed_mode: ui.selAuthorFeedMode?.value === "fixed",
      };
      if (ui.inpAfcFull) ui.inpAfcFull.value = String(settings.afc_feed_full);
      if (ui.inpAfcHalf) ui.inpAfcHalf.value = String(settings.afc_feed_half);
      if (hasTauri()) {
        let snap = await api.setUserSettings(settings);
        if (appState.draftFormatPresets.length > 0) {
          snap = await api.saveFormatPresets(
            appState.draftFormatPresets,
            snap?.config?.active_format_id || "16base"
          );
        }
        applySnapshot(snap);
      }
      ui.authorDialog.close();
    });
  }
  window.addEventListener("sp500:langchange", () => {
    if (ui.selLanguage) ui.selLanguage.value = getLang();
    if (appState.snap) applySnapshot(appState.snap);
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
    refreshSelectedFrameDisplay(false);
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
  ui.btnRotateCcw.addEventListener("click", () => rotateSelectedFrame(-90));
  ui.btnRotateCw.addEventListener("click", () => rotateSelectedFrame(90));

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

  // Inspector actions (DCMY + Frontier Look & Tone)
  ui.btnResetFrame.addEventListener("click", () => {
    applyAdjustToSelected({ c: 0, m: 0, y: 0, d: 0 });
  });
  if (ui.btnApplyLookAfter) {
    ui.btnApplyLookAfter.addEventListener("click", async () => {
      const f = getSelectedFrameDto();
      if (!f) return;
      const fp = getFrameFrontier(f);
      const { rotate: _ignoredRot, ...lookOnly } = fp;
      appState.stickyLook = lookOnly;
      const count = await api.applyLookToAfter(f.frame, fp);
      if (count > 0) {
        renderAllStaleThumbs();
      }
    });
  }
  if (ui.btnResetFrontier) {
    ui.btnResetFrontier.addEventListener("click", () => {
      appState.stickyLook = null;
      applyFrontierToSelected(defaultFrontier());
    });
  }
  document.querySelectorAll("[data-fr-scene]").forEach((btn) => {
    btn.addEventListener("click", () => applyFrontierToSelected({ scene: btn.dataset.frScene }));
  });
  if (ui.selFrTone) ui.selFrTone.addEventListener("change", () => applyFrontierToSelected({ tone: ui.selFrTone.value }));
  if (ui.selFrChannel) ui.selFrChannel.addEventListener("change", () => applyFrontierToSelected({ channel: ui.selFrChannel.value }));
  if (ui.selFrHt) ui.selFrHt.addEventListener("change", () => applyFrontierToSelected({ hypertone: ui.selFrHt.value }));
  if (ui.selFrMono) ui.selFrMono.addEventListener("change", () => applyFrontierToSelected({ monotone: ui.selFrMono.value }));
  if (ui.chkFrAwbHigh) ui.chkFrAwbHigh.addEventListener("change", () => applyFrontierToSelected({ awb_high: ui.chkFrAwbHigh.checked }));
  if (ui.chkFrSkin) ui.chkFrSkin.addEventListener("change", () => applyFrontierToSelected({ skin_weight: ui.chkFrSkin.checked }));
  if (ui.chkFrGreen) ui.chkFrGreen.addEventListener("change", () => applyFrontierToSelected({ green_shift: ui.chkFrGreen.checked }));
  if (ui.rngFrHi) {
    ui.rngFrHi.addEventListener("input", () => applyFrontierToSelected({ highlight: Number(ui.rngFrHi.value) }));
    ui.rngFrHi.addEventListener("dblclick", () => applyFrontierToSelected({ highlight: 0 }));
  }
  if (ui.rngFrSh) {
    ui.rngFrSh.addEventListener("input", () => applyFrontierToSelected({ shadow: Number(ui.rngFrSh.value) }));
    ui.rngFrSh.addEventListener("dblclick", () => applyFrontierToSelected({ shadow: 0 }));
  }
  if (ui.rngFrSat) {
    ui.rngFrSat.addEventListener("input", () => applyFrontierToSelected({ saturation: Number(ui.rngFrSat.value) }));
    ui.rngFrSat.addEventListener("dblclick", () => applyFrontierToSelected({ saturation: 0 }));
  }
  if (ui.rngFrSharp) {
    ui.rngFrSharp.addEventListener("input", () => applyFrontierToSelected({ sharpness: Number(ui.rngFrSharp.value) }));
    ui.rngFrSharp.addEventListener("dblclick", () => applyFrontierToSelected({ sharpness: 0 }));
  }
  if (ui.btnFrRotCcw) ui.btnFrRotCcw.addEventListener("click", () => rotateSelectedFrame(-90));
  if (ui.btnFrRotCw) ui.btnFrRotCw.addEventListener("click", () => rotateSelectedFrame(90));
  if (ui.btnFrRot180) ui.btnFrRot180.addEventListener("click", () => rotateSelectedFrame(180));
  if (ui.btnFrRotAll) ui.btnFrRotAll.addEventListener("click", () => rotateAllRemainingFrames(90));
  if (ui.btnFrPosZ) ui.btnFrPosZ.addEventListener("click", () => nudgeSelectedFramePosition("step1_back"));
  if (ui.btnFrPosX) ui.btnFrPosX.addEventListener("click", () => nudgeSelectedFramePosition("fine_back"));
  if (ui.btnFrPos0) ui.btnFrPos0.addEventListener("click", () => nudgeSelectedFramePosition("reset"));
  if (ui.btnFrPosC) ui.btnFrPosC.addEventListener("click", () => nudgeSelectedFramePosition("fine_fwd"));
  if (ui.btnFrPosV) ui.btnFrPosV.addEventListener("click", () => nudgeSelectedFramePosition("step1_fwd"));
  if (ui.btnFrPosAll) ui.btnFrPosAll.addEventListener("click", () => applyShiftToAllRemaining());
  if (ui.inpFrPosMm) {
    const commitExactPos = async () => {
      const f = getSelectedFrameDto();
      if (!f || !isFrameEditable(f)) return;
      const valMm = Number(ui.inpFrPosMm.value);
      if (!Number.isFinite(valMm)) return;
      const maxShift = 30000;
      const nextShift = Math.max(-maxShift, Math.min(maxShift, Math.round(valMm * 100)));
      f.frame_shift = nextShift;
      f.state = "adjusting";
      updateFramePosControls(f);
      if (hasTauri()) {
        await api.setFrameShiftExact(f.frame, nextShift);
      }
      refreshSelectedFrameDisplay(true);
    };
    ui.inpFrPosMm.addEventListener("change", commitExactPos);
    ui.inpFrPosMm.addEventListener("keydown", (e) => {
      if (e.key === "Enter") {
        e.preventDefault();
        ui.inpFrPosMm.blur();
      }
    });
  }

  if (ui.btnHoldGrade) {
    ui.btnHoldGrade.addEventListener("click", async () => {
      const nextHold = !appState.holdGrade;
      const f = getSelectedFrameDto();
      if (!nextHold) {
        // SP500 manual §10.10: Hold OFF resets CMY/D on the current frame and all subsequent editable frames
        await flushHoldAdjustSync();
        setHoldGradeUi(false);
        if (f && hasTauri()) {
          resetReviewExportCountdownIfActive();
          const count = await api.resetAdjustFrom(f.frame);
          if (count > 0) {
            await renderAllStaleThumbs();
            refreshSelectedFrameDisplay(true);
          }
        }
        return;
      }
      setHoldGradeUi(true);
      if (f && isFrameToneEditable(f)) {
        await scheduleHoldAdjustSync(f.frame, f.adjust, true);
      }
    });
  }

  ui.btnCopyAdj.addEventListener("click", () => {
    const f = getSelectedFrameDto();
    if (!f) return;
    const fp = getFrameFrontier(f);
    appState.clipboard = { adjust: { ...f.adjust }, frontier: fp };
    ui.btnPasteAdj.disabled = !isFrameToneEditable(f);
    ui.btnPasteAdj.classList.add("has-clip");
    ui.btnPasteAdj.title = `Paste: C${formatAdjValue(f.adjust.c)} M${formatAdjValue(f.adjust.m)} Y${formatAdjValue(f.adjust.y)} D${formatAdjValue(f.adjust.d)} · ${fp.scene}/${fp.tone} ${fp.rotate}°`;
  });
  ui.btnPasteAdj.addEventListener("click", async () => {
    if (!appState.clipboard) return;
    await applyAdjustToSelected(appState.clipboard.adjust);
    await applyFrontierToSelected(appState.clipboard.frontier);
  });
  ui.btnApplyRemaining.addEventListener("click", async () => {
    const f = getSelectedFrameDto();
    if (!f) return;
    resetReviewExportCountdownIfActive();
    const count = await api.applyGradeToRemaining(f.adjust, getFrameFrontier(f));
    if (count > 0) {
      await renderAllStaleThumbs();
      refreshSelectedFrameDisplay(true);
    }
  });
  if (ui.btnPassFrame) {
    ui.btnPassFrame.addEventListener("click", () => {
      if (appState.selectedFrame !== null) passFrameByNum(appState.selectedFrame);
    });
  }
  ui.btnConfirmFrame.addEventListener("click", () => {
    if (appState.selectedFrame !== null) confirmFrameByNum(appState.selectedFrame);
  });

  // Shortcuts Modal
  ui.btnShortcuts.addEventListener("click", () => ui.shortcutsDialog.showModal());
  ui.btnCloseShortcuts.addEventListener("click", () => ui.shortcutsDialog.close());

  // Windows one-click WinUSB driver setup / repair
  const triggerWinDriverInstall = async (force = false) => {
    try {
      const snap = await api.installWindowsDriver(force);
      if (snap) applySnapshot(snap);
    } catch (err) {
      console.error("install_windows_driver failed:", err);
      const snap = await api.getSnapshot().catch(() => null);
      if (snap) applySnapshot(snap);
    }
  };
  ui.btnInstallWinDriver?.addEventListener("click", () => {
    const force = appState.snap?.driver_status?.state === "ready" || appState.snap?.driver_status?.state === "wrong_driver";
    triggerWinDriverInstall(force);
  });
  ui.btnSafetyRepairDriver?.addEventListener("click", () => {
    try { ui.safetyPopover?.hidePopover?.(); } catch (_) { }
    triggerWinDriverInstall(true);
  });
  ui.btnRefreshWinDriver?.addEventListener("click", async () => {
    try {
      const snap = await api.refreshWindowsDriverStatus();
      if (snap) applySnapshot(snap);
    } catch (err) {
      console.error("refresh_windows_driver_status failed:", err);
    }
  });

  // Fallback light-dismiss for `<dialog closedby="any">` on WebKit / Safari builds without `closedBy`
  if (!("closedBy" in HTMLDialogElement.prototype)) {
    document.querySelectorAll('dialog[closedby="any"]').forEach((dlg) => {
      dlg.addEventListener("click", (e) => {
        if (e.target === dlg) dlg.close();
      });
    });
  }

  // Clean Exit / Sensor Power-Off Modal (shared by Exit button, window close, and macOS Cmd+Q)
  ui.btnExit.addEventListener("click", () => openExitDialog());
  ui.btnCloseExit.addEventListener("click", () => ui.exitDialog.close());
  ui.btnExitCancel.addEventListener("click", () => ui.exitDialog.close());
  ui.btnExitOnly.addEventListener("click", async () => {
    ui.exitDialog.close();
    ui.btnExit.disabled = true;
    await api.exitApp(false);
  });
  ui.btnExitPoweroff.addEventListener("click", async () => {
    ui.exitDialog.close();
    ui.btnExit.disabled = true;
    await api.exitApp(true);
  });

  bindBipolarSliders();
  bindKeyboardShortcuts();
}

async function openExitDialog() {
  const snap = appState.snap;
  const isPowered = Boolean(snap && snap.connected && snap.initialized);
  const activeBg = (snap?.bg_exports || []).find((j) => j.status === "exporting" || j.status === "queued");
  const hasBg = Boolean(snap?.bg_export_active || activeBg);
  if (!isPowered && !hasBg) {
    try {
      await api.exitApp(false);
    } catch (err) {
      console.error("exit_app failed:", err);
    }
    return;
  }
  const warnings = [];
  if (snap.busy || snap.phase === "prescanning" || snap.phase === "adjusting") {
    warnings.push("A roll session is currently active — exiting will stop the active scan job.");
  }
  if (snap.film_detected) {
    warnings.push(`Film is currently detected in the carrier (${snap.film_detected}) — Power Off will eject it first before shutting down the sensor.`);
  }
  if (hasBg) {
    warnings.push(
      t("bg_export.exit_warn", {
        done: activeBg?.done ?? snap.export_done ?? 0,
        total: activeBg?.total ?? snap.export_total ?? 0,
      })
    );
  }
  if (warnings.length > 0) {
    ui.exitDialogWarn.textContent = warnings.join(" ");
    ui.exitDialogWarn.classList.remove("hidden");
  } else {
    ui.exitDialogWarn.textContent = "";
    ui.exitDialogWarn.classList.add("hidden");
  }
  ui.btnExitPoweroff.classList.toggle("hidden", !isPowered);
  const hwAllowed = snap.config.backend === "mock" || snap.config.allow_hw;
  ui.btnExitPoweroff.disabled = !hwAllowed;
  ui.btnExitPoweroff.title = hwAllowed
    ? "Eject film if loaded, switch off SP500 sensor/LED lamp, and exit"
    : "Arm hardware commands (Safety popover) to send sensor power-off";
  if (!ui.exitDialog.open) ui.exitDialog.showModal();
}

function isTextEntryElement(el) {
  if (!el) return false;
  if (el.isContentEditable) return true;
  const tag = el.tagName;
  if (tag === "TEXTAREA") return true;
  if (tag === "INPUT") {
    const t = (el.type || "text").toLowerCase();
    return !["range", "checkbox", "radio", "button", "submit", "reset", "color", "file"].includes(t);
  }
  return false;
}

function blurSidePanelControl(el) {
  if (!el || el === document.body || isTextEntryElement(el)) return;
  if (typeof el.blur === "function") el.blur();
}

function bindKeyboardShortcuts() {
  let backslashHeld = false;

  // Release focus from side-panel sliders, selects, checkboxes, and buttons right after interaction
  // so arrow keys (and Space/Enter) always stay bound to the preview panel instead of re-adjusting
  // the last touched inspector/sidebar control.
  document.addEventListener("change", (e) => {
    const el = e.target;
    if (!el || isTextEntryElement(el)) return;
    if (el.tagName === "SELECT" || el.tagName === "INPUT") {
      blurSidePanelControl(el);
    }
  }, true);
  document.addEventListener("pointerup", (e) => {
    const el = e.target?.closest?.('input[type="range"], input[type="checkbox"], input[type="radio"], button, .bipolar-track');
    if (el && el.closest("#inspector, .inspector, .stage-toolbar")) {
      window.setTimeout(() => blurSidePanelControl(el), 0);
    }
  }, true);

  // Capture phase ensures preview-panel arrow keys (and Space/Enter) intercept BEFORE any focused
  // range slider, dropdown, checkbox, or button can consume them.
  window.addEventListener("keydown", (e) => {
    const active = document.activeElement;
    if (isTextEntryElement(active)) return;

    if (e.key === "?") {
      e.preventDefault();
      if (ui.shortcutsDialog.open) ui.shortcutsDialog.close();
      else ui.shortcutsDialog.showModal();
      return;
    }
    if (ui.shortcutsDialog.open || ui.exitDialog?.open || ui.authorDialog?.open) return;

    const isArrowKey =
      e.key === "ArrowLeft" || e.key === "ArrowRight" || e.key === "ArrowUp" || e.key === "ArrowDown";
    if (isArrowKey && active && active !== document.body) {
      // Never allow arrow keys to modify a previously focused side-panel control
      blurSidePanelControl(active);
    }

    // 1. Dedicated SP500 transport controls during Manual First-Frame Positioning (`0xb440` + live RTSCAN)
    //    Authentic SP500 ANSI bindings from ShOpKeyEvent.dll: Z/X/C/V = Frame-/Micro-/Micro+/Frame+
    if (appState.snap?.roll_stage === "aligning_frame") {
      const kAlign = e.key.toLowerCase();
      const isMfcAlignKey = Boolean(appState.snap?.carrier?.is_mfc);
      if (isMfcAlignKey) {
        if (e.key === "Enter" || e.code === "NumpadEnter") {
          e.preventDefault();
          e.stopPropagation();
          if (!appState.snap?.carrier?.mfc_scan_ready) return;
          stopAlignAutoConfirm();
          if (ui.alignFrameCard) ui.alignFrameCard.classList.add("hidden");
          api.confirmFirstFrame();
          return;
        }
        if (e.key === "Escape") {
          e.preventDefault();
          e.stopPropagation();
          stopAlignAutoConfirm();
          api.cancelFirstFrame();
          return;
        }
        if (
          kAlign === "z" ||
          kAlign === "x" ||
          kAlign === "c" ||
          kAlign === "v" ||
          kAlign === "s" ||
          e.code === "Space" ||
          e.key === "ArrowLeft" ||
          e.key === "ArrowRight" ||
          e.key === "PageUp" ||
          e.key === "PageDown"
        ) {
          return;
        }
      }
      if (kAlign === "z" || e.key === "PageUp" || (e.key === "ArrowLeft" && e.shiftKey)) {
        e.preventDefault();
        e.stopPropagation();
        pauseAlignAutoConfirm();
        api.shiftFilm("frame_back");
        return;
      }
      if (kAlign === "x" || e.key === "ArrowLeft") {
        e.preventDefault();
        e.stopPropagation();
        pauseAlignAutoConfirm();
        api.shiftFilm("micro_back");
        return;
      }
      if (kAlign === "c" || e.key === "ArrowRight") {
        e.preventDefault();
        e.stopPropagation();
        pauseAlignAutoConfirm();
        api.shiftFilm("micro_fwd");
        return;
      }
      if (kAlign === "v" || e.key === "PageDown" || (e.key === "ArrowRight" && e.shiftKey)) {
        e.preventDefault();
        e.stopPropagation();
        pauseAlignAutoConfirm();
        api.shiftFilm("frame_fwd");
        return;
      }
      if (e.code === "Space" || kAlign === "s") {
        e.preventDefault();
        e.stopPropagation();
        pauseAlignAutoConfirm();
        api.shiftFilm("stop");
        return;
      }
      if (e.key === "Enter" || e.code === "NumpadEnter") {
        e.preventDefault();
        e.stopPropagation();
        stopAlignAutoConfirm();
        if (ui.alignFrameCard) ui.alignFrameCard.classList.add("hidden");
        api.confirmFirstFrame();
        return;
      }
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        stopAlignAutoConfirm();
        api.cancelFirstFrame();
        return;
      }
      return;
    }

    // 2. Copy / Paste adjustment (Ctrl/Cmd + C / V)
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
    if (e.metaKey || e.ctrlKey) return;

    // 3. Alt + Function keys from IDD_PRINTMAIN.csv (preserve Windows Alt+F4!)
    if (e.altKey) {
      if (e.key === "F5") {
        e.preventDefault();
        cycleMonotone();
      }
      return;
    }

    // 4. Official Fujifilm Frontier SP500 Function Keys (Function_Pattern.csv: MONITOR, FILM_TO_FILE)
    if (e.key === "F2") {
      e.preventDefault();
      if (e.shiftKey) {
        rotateAllRemainingFrames(90);
      } else {
        rotateSelectedFrame(90);
      }
      return;
    }
    if (e.key === "F3") {
      e.preventDefault();
      selectNextEditableFrame();
      return;
    }
    if (e.key === "F4") {
      e.preventDefault();
      resetFullAutoCorrection();
      return;
    }
    if (e.key === "F5") {
      e.preventDefault();
      cycleSharpness();
      return;
    }
    if (e.key === "F6" || e.key === "F12") {
      e.preventDefault();
      setViewMode(appState.viewMode === "loupe" ? "contact" : "loupe");
      return;
    }
    if (e.key === "F7") {
      e.preventDefault();
      if (!ui.btnApplyRemaining.disabled) ui.btnApplyRemaining.click();
      return;
    }
    if (e.key === "F8") {
      e.preventDefault();
      rotateAllRemainingFrames(e.shiftKey ? -90 : 90);
      return;
    }
    if (e.key === "F9") {
      e.preventDefault();
      if (appState.snap?.phase === "adjusting") api.passAllRemaining();
      return;
    }
    if (e.key === "F10") {
      e.preventDefault();
      ui.btnBeforeAfter.click();
      return;
    }
    if (e.key === "F11") {
      e.preventDefault();
      cycleTonePreset();
      return;
    }

    // 5. Frontier SP500 PASS (`Space` = PASS/Undo in 1-Up Loupe; staged toggle in 6-Up Light Table)
    if (e.code === "Space") {
      if (appState.snap?.phase === "adjusting") {
        blurSidePanelControl(active);
        e.preventDefault();
        e.stopPropagation();
        if (e.repeat) return; // held down: one frame only
        if (appState.viewMode === "contact") {
          if (e.shiftKey) {
            toggleBatchPassPage();
          } else if (appState.selectedFrame !== null) {
            toggleBatchPassFrame(appState.selectedFrame);
          }
        } else {
          if (e.shiftKey) {
            api.passAllRemaining();
          } else if (appState.selectedFrame !== null) {
            passFrameByNum(appState.selectedFrame);
          }
        }
      }
      return;
    }

    // 6. Legacy Frontier CMYD keypad (ShOpKeyEvent.dll / keyctrltbl.csv): top row digits & Numpad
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

    // Reset CMYD neutral (`0` / `Numpad0` / `Backspace` per ShOpKeyEvent.dll 0x0503 / 0x050E)
    if (e.code === "Digit0" || e.code === "Numpad0" || e.key === "Backspace") {
      if (appState.snap?.phase === "adjusting") {
        e.preventDefault();
        ui.btnResetFrame.click();
      }
      return;
    }

    // Confirm / START (`Enter` / `NumpadEnter` per ShOpKeyEvent.dll 0x0D -> 0x04FA)
    if (e.key === "Enter" || e.code === "NumpadEnter") {
      if (appState.snap?.phase === "adjusting") {
        blurSidePanelControl(active);
        e.preventDefault();
        e.stopPropagation();
        if (e.repeat) return; // held down: one frame only
        if (appState.viewMode === "contact") {
          confirmCurrentContactBatch();
        } else if (appState.selectedFrame !== null) {
          confirmFrameByNum(appState.selectedFrame);
        }
      }
      return;
    }

    // Frame navigation (`←`/`→`/`↑`/`↓`/`Tab`) — always bound to preview panel
    if (e.key === "ArrowLeft" || e.key === "ArrowUp") {
      e.preventDefault();
      e.stopPropagation();
      stepSelection("left");
      return;
    }
    if (e.key === "ArrowRight" || e.key === "ArrowDown") {
      e.preventDefault();
      e.stopPropagation();
      stepSelection("right");
      return;
    }
    if (e.key === "Tab" && appState.snap?.frames?.length > 0) {
      e.preventDefault();
      e.stopPropagation();
      stepSelection(e.shiftKey ? "left" : "right");
      return;
    }

    // Darkroom & view hotkeys
    const k = e.key.toLowerCase();

    // Per-frame fine-tune film positioning (`Z`/`X`/`C`/`V`; Shift = coarser 2.0/0.5 mm step)
    if (appState.snap?.phase === "adjusting" && (k === "z" || k === "x" || k === "c" || k === "v")) {
      blurSidePanelControl(active);
      e.preventDefault();
      e.stopPropagation();
      const posAction = e.shiftKey
        ? (k === "z" ? "frame_back" : k === "x" ? "micro_back" : k === "c" ? "micro_fwd" : "frame_fwd")
        : (k === "z" ? "step1_back" : k === "x" ? "fine_back" : k === "c" ? "fine_fwd" : "step1_fwd");
      nudgeSelectedFramePosition(posAction);
      return;
    }

    if (k === "l") { setViewMode("loupe"); return; }
    if (k === "g") { setViewMode("contact"); return; }
    if (k === "s") { ui.btnSplitView.click(); return; }
    if (k === "k") { ui.btnClipping.click(); return; }
    if (k === "r") { ui.btnResetFrame.click(); return; }
    if (k === "w" && appState.snap?.waiting_for) { selectFrame(appState.snap.waiting_for); return; }
    if (e.key === "[") { rotateSelectedFrame(-90); return; }
    if (e.key === "]") { rotateSelectedFrame(90); return; }
    if (e.key === "`") { setDrawerOpen(!appState.drawerOpen); return; }
    if (e.key === "\\" && !backslashHeld) {
      e.preventDefault();
      backslashHeld = true;
      loupe.showBefore = true;
      ui.btnBeforeAfter.classList.add("active");
      refreshSelectedFrameDisplay(false);
    }
  }, { capture: true });

  window.addEventListener("keyup", (e) => {
    if (e.key === "\\" && backslashHeld) {
      backslashHeld = false;
      loupe.showBefore = false;
      ui.btnBeforeAfter.classList.remove("active");
      refreshSelectedFrameDisplay(false);
    }
  });
}

/* ---------------- Boot ---------------- */

async function init() {
  applyTranslations(document);
  bindEvents();

  if (!hasTauri()) {
    ui.statusText.textContent = "Preview mode: launch via `cargo run` inside desktop/src-tauri to connect to sp500-core.";
    ui.statusLed.className = "led led-warn";
    return;
  }

  await listen("sp500:snapshot", (snap) => applySnapshot(snap));
  await listen("sp500:request-exit", () => openExitDialog());
  await listen("sp500:step", async () => {
    const snap = await api.getSnapshot();
    applySnapshot(snap);
  });
  await listen("sp500:backend-ready", async () => {
    const snap = await api.getSnapshot();
    applySnapshot(snap);
  });
  await listen("sp500:roll-complete", async () => {
    const snap = await api.getSnapshot();
    applySnapshot(snap);
  });
  await listen("sp500:rtscan-frame", async () => {
    await refreshRtScanCanvas();
  });
  await listen("sp500:prescan-frame", async (frameNum) => {
    if (appState.snap?.phase === "prescanning" || appState.snap?.carrier?.is_mfc) {
      appState.selectedFrame = frameNum;
    }
    // Only fetch/render once if not already up-to-date (avoids double-fetching 5.5 MB hi-res frames!)
    const snap = appState.snap;
    const f = snap?.frames.find((x) => x.frame === frameNum);
    if (!f || !f.has_image) return;
    const key = frameCacheKey(snap.config.film, f.adjust, getFrameFrontier(f), Boolean(f.has_fine_image), f.frame_shift || 0);
    if (appState.thumbCache.get(frameNum)?.key !== key || (appState.selectedFrame === frameNum && appState.loupeCache.get(frameNum)?.key !== key)) {
      await ensureFrameRendered(frameNum, true, appState.selectedFrame === frameNum);
      renderFilmstripView();
      if (appState.snap?.phase === "prescanning") {
        scrollSelectedThumbIntoView(ui.filmstripRail, frameNum);
      }
      if (appState.viewMode === "contact") renderContactView();
      if (appState.selectedFrame === frameNum) await refreshSelectedFrameDisplay(false);
    }
  });

  const initial = await api.getSnapshot();
  applySnapshot(initial);
}

init();
