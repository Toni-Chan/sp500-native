/**
 * Thin Tauri 2 IPC & Event bridge (`withGlobalTauri: true`) + zero-copy binary
 * RGBA8 + 256-bin histogram decoder matching `src-tauri/src/imaging.rs`.
 */

const HEADER_BYTES = 24;
const HIST_BYTES = 4 * 256 * 4;

export function hasTauri() {
  return Boolean(window.__TAURI__ && window.__TAURI__.core && window.__TAURI__.core.invoke);
}

export async function invoke(cmd, args = {}) {
  if (!hasTauri()) {
    throw new Error("Tauri runtime not detected");
  }
  return window.__TAURI__.core.invoke(cmd, args);
}

export async function listen(eventName, handler) {
  if (!hasTauri() || !window.__TAURI__.event) return () => {};
  return window.__TAURI__.event.listen(eventName, (ev) => handler(ev.payload));
}

/**
 * Decode binary frame buffer returned by `render_frame_buffer`.
 * Returns `{ width, height, hasIr, isNeutral, isBw, clipShadow, clipHighlight, hist, imageData }`.
 */
export function parseFrameBinary(raw) {
  const buf = raw instanceof ArrayBuffer
    ? raw
    : raw?.buffer instanceof ArrayBuffer
      ? raw.buffer.slice(raw.byteOffset, raw.byteOffset + raw.byteLength)
      : new Uint8Array(raw).buffer;

  const dv = new DataView(buf);
  const width = dv.getUint32(0, true);
  const height = dv.getUint32(4, true);
  const flags = dv.getUint32(8, true);
  const clipShadow = dv.getUint32(12, true);
  const clipHighlight = dv.getUint32(16, true);

  const histAll = new Uint32Array(buf, HEADER_BYTES, 4 * 256);
  const split = (all) => ({
    r: all.subarray(0, 256),
    g: all.subarray(256, 512),
    b: all.subarray(512, 768),
    y: all.subarray(768, 1024),
  });
  const hist = split(histAll);
  // tones going into the curves; sent only when a curve is set
  const histIn = flags & 16 ? split(new Uint32Array(buf, HEADER_BYTES + HIST_BYTES + width * height * 4, 4 * 256)) : hist;

  const pixelBytes = new Uint8ClampedArray(buf, HEADER_BYTES + HIST_BYTES, width * height * 4);
  const imageData = new ImageData(new Uint8ClampedArray(pixelBytes), width, height);

  return {
    width,
    height,
    hasIr: Boolean(flags & 1),
    isNeutral: Boolean(flags & 2),
    isBw: Boolean(flags & 4),
    isHires: Boolean(flags & 8),
    clipShadow,
    clipHighlight,
    hist,
    histIn,
    imageData,
  };
}

export function parseRtScanBinary(raw) {
  const buf = raw instanceof ArrayBuffer
    ? raw
    : raw?.buffer instanceof ArrayBuffer
      ? raw.buffer.slice(raw.byteOffset, raw.byteOffset + raw.byteLength)
      : new Uint8Array(raw).buffer;
  const dv = new DataView(buf);
  const width = dv.getUint32(0, true);
  const height = dv.getUint32(4, true);
  const pixelBytes = new Uint8ClampedArray(buf, 8, width * height * 4);
  const imageData = new ImageData(new Uint8ClampedArray(pixelBytes), width, height);
  return { width, height, imageData };
}

export const api = {
  getSnapshot: () => invoke("get_snapshot"),
  refreshWindowsDriverStatus: () => invoke("refresh_windows_driver_status"),
  installWindowsDriver: (force = false) => invoke("install_windows_driver", { force }),
  setDebugMode: (enabled) => invoke("set_debug_mode", { enabled }),
  setUserSettings: (settings) => invoke("set_user_settings", { settings }),
  setAuthorInfo: (author, copyright) => invoke("set_author_info", { author, copyright }),
  pickContactSheetImage: (kind) => invoke("pick_contact_sheet_image", { kind }),
  updateConfig: (cfg) => invoke("update_config", { cfg }),
  connect: () => invoke("connect_scanner"),
  disconnect: () => invoke("disconnect_scanner"),
  exitApp: (powerOffScanner = true) => invoke("exit_app", { powerOffScanner }),
  prepareScanner: (watchMs = 0) => invoke("prepare_scanner", { watchMs }),
  startRoll: () => invoke("start_roll"),
  simulateMockFilmInsert: () => invoke("simulate_mock_film_insert"),
  shiftFilm: (key) => invoke("shift_film", { key }),
  confirmFirstFrame: () => invoke("confirm_first_frame"),
  cancelFirstFrame: () => invoke("cancel_first_frame"),
  getRtScanFrame: async () => {
    const raw = await invoke("get_rtscan_buffer");
    return parseRtScanBinary(raw);
  },
  cancelRoll: () => invoke("cancel_roll"),
  ejectFilm: () => invoke("eject_film"),
  calibrateScanner: () => invoke("calibrate_scanner"),
  applyScanMask: (mask, calibrate = true) => invoke("apply_scan_mask", { mask, calibrate }),
  reidentifyCarrier: (mask = null, calibrate = true) => invoke("reidentify_carrier", { mask, calibrate }),
  simulateMockCarrierEvent: (action) => invoke("simulate_mock_carrier_event", { action }),
  resetRoll: () => invoke("reset_roll"),
  watchScanner: (durationMs = 5000) => invoke("watch_scanner", { durationMs }),
  setFrameAdjust: (frame, adjust) => invoke("set_frame_adjust", { frame, adjust }),
  setFrameFrontier: (frame, frontier) => invoke("set_frame_frontier", { frame, frontier }),
  applyAdjustToRemaining: (adjust) => invoke("apply_adjust_to_remaining", { adjust }),
  applyAdjustToAfter: (fromFrame, adjust) => invoke("apply_adjust_to_after", { fromFrame, adjust }),
  applyGradeToRemaining: (adjust, frontier) => invoke("apply_grade_to_remaining", { adjust, frontier }),
  applyLookToAfter: (fromFrame, frontier) => invoke("apply_look_to_after", { fromFrame, frontier }),
  resetAdjustFrom: (fromFrame) => invoke("reset_adjust_from", { fromFrame }),
  nudgeFramePosition: (frame, action) => invoke("nudge_frame_position", { frame, action }),
  rescanFrame: (frame, action) => invoke("rescan_frame", { frame, action }),
  setFrameShiftExact: (frame, shift001mm) => invoke("set_frame_shift_exact", { frame, shift001mm }),
  applyShiftToRemaining: (shift001mm) => invoke("apply_shift_to_remaining", { shift001mm }),
  confirmFrame: (frame) => invoke("confirm_frame", { frame }),
  confirmAllRemaining: () => invoke("confirm_all_remaining"),
  confirmBatchFrames: (items) => invoke("confirm_batch_frames", { items }),
  passFrame: (frame) => invoke("pass_frame", { frame }),
  unpassFrame: (frame) => invoke("unpass_frame", { frame }),
  passAllRemaining: () => invoke("pass_all_remaining"),
  rotateAllRemaining: (deltaDeg = 90) => invoke("rotate_all_remaining", { deltaDeg }),
  saveFormatPresets: (presets, activeId) => invoke("save_format_presets", { presets, activeId }),
  selectFormatPreset: (id) => invoke("select_format_preset", { id }),
  renderFrame: async (frame, adjust = null, neutral = false, frontier = null, frameShift = null, small = false) => {
    const raw = await invoke("render_frame_buffer", { frame, adjust, frontier, neutral, frameShift, small });
    return parseFrameBinary(raw);
  },
  pickNeutral: (frame, u, v, adjust, frontier, frameShift) => invoke("pick_neutral", { frame, u, v, adjust, frontier, frameShift }),
  getLogs: (limit = 400) => invoke("get_logs", { limit }),
  pickOutputFolder: () => invoke("pick_output_folder"),
  pickPayloadFile: () => invoke("pick_payload_file"),
  clearPayloadFile: () => invoke("clear_payload_file"),
  importUnitProfile: () => invoke("import_unit_profile"),
  openFolder: (path) => invoke("open_folder", { path }),
  setFullScreen: (on) => invoke("set_full_screen", { on }),
};
