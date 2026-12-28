/**
 * Single-frame darkroom Loupe canvas controller:
 * - Fit / 100% / 200% / stepped zoom + drag panning
 * - Preview rotation (0 / 90 / 180 / 270 deg)
 * - Live Before / After toggle & draggable vertical Split Curtain
 * - Real-time highlight (crimson) and shadow (cobalt) clipping overlay
 */

import { frameTag } from "./contact.js";

function applyClippingOverlay(srcImageData) {
  const src = srcImageData.data;
  const out = new Uint8ClampedArray(src.length);
  for (let i = 0; i < src.length; i += 4) {
    const r = src[i];
    const g = src[i + 1];
    const b = src[i + 2];
    if (r === 255 || g === 255 || b === 255) {
      out[i] = 255;
      out[i + 1] = 45;
      out[i + 2] = 65;
      out[i + 3] = 255;
    } else if (r === 0 || g === 0 || b === 0) {
      out[i] = 36;
      out[i + 1] = 110;
      out[i + 2] = 255;
      out[i + 3] = 255;
    } else {
      out[i] = r;
      out[i + 1] = g;
      out[i + 2] = b;
      out[i + 3] = 255;
    }
  }
  return new ImageData(out, srcImageData.width, srcImageData.height);
}

function makeOffscreen(imageData) {
  const c = document.createElement("canvas");
  c.width = imageData.width;
  c.height = imageData.height;
  c.getContext("2d").putImageData(imageData, 0, 0);
  return c;
}

const ZOOM_STEP = 1.25;
const MIN_TIMES_FIT = 0.1;
const WHEEL_ZOOM = 0.004; // how far a scroll zooms
const MAX_CANVAS_PIXELS = 32e6; // more than any scan has; a big zoom would otherwise take gigabytes

export class LoupeController {
  constructor({ hostEl, canvasEl, splitHandleEl, beforeBadgeEl, statusPillEl, metaPillEl }) {
    this.hostEl = hostEl;
    this.canvasEl = canvasEl;
    this.splitHandleEl = splitHandleEl;
    this.beforeBadgeEl = beforeBadgeEl;
    this.statusPillEl = statusPillEl;
    this.metaPillEl = metaPillEl;

    this.graded = null;
    this.neutral = null;
    this.frameMeta = null;
    this._gradedCanvas = null;
    this._gradedKey = null;
    this._neutralCanvas = null;
    this._neutralKey = null;

    this.zoom = "fit"; // "fit" | 1 | 2 (screen points per picture pixel) | { timesFit }
    this.rotation = 0; // 0 | 90 | 180 | 270
    this.showBefore = false;
    this.splitMode = false;
    this.splitPos = 0.5;
    this.showClipping = false;

    this.panX = 0;
    this.panY = 0;
    this.picking = false; // the next click picks a spot, so it must not pan
    this._glides = []; // running zoom animations
    this._panning = false;
    this._panStart = { x: 0, y: 0, px: 0, py: 0 };

    this._bindInteractions();
  }

  _bindInteractions() {
    // Drag split handle
    let draggingSplit = false;
    const updateSplitFromClientX = (clientX) => {
      const rect = this.canvasEl.getBoundingClientRect();
      if (rect.width <= 1) return;
      const t = Math.max(0.04, Math.min(0.96, (clientX - rect.left) / rect.width));
      this.splitPos = t;
      this.splitHandleEl.setAttribute("aria-valuenow", String(Math.round(t * 100)));
      this.render();
    };

    this.splitHandleEl.addEventListener("pointerdown", (e) => {
      e.stopPropagation();
      draggingSplit = true;
      this.splitHandleEl.setPointerCapture(e.pointerId);
    });
    this.splitHandleEl.addEventListener("pointermove", (e) => {
      if (!draggingSplit) return;
      updateSplitFromClientX(e.clientX);
    });
    this.splitHandleEl.addEventListener("pointerup", () => {
      draggingSplit = false;
    });
    this.splitHandleEl.addEventListener("keydown", (e) => {
      if (e.key === "ArrowLeft") {
        this.splitPos = Math.max(0.05, this.splitPos - 0.04);
        this.render();
      } else if (e.key === "ArrowRight") {
        this.splitPos = Math.min(0.95, this.splitPos + 0.04);
        this.render();
      }
    });

    // Pan when zoomed > fit
    this.hostEl.addEventListener("pointerdown", (e) => {
      if (this.picking || this.zoom === "fit" || e.target.closest(".split-handle")) return;
      this._panning = true;
      this.hostEl.classList.add("panning");
      this._panStart = { x: e.clientX, y: e.clientY, px: this.panX, py: this.panY };
      this.hostEl.setPointerCapture(e.pointerId);
    });
    this.hostEl.addEventListener("pointermove", (e) => {
      if (!this._panning) return;
      this.panX = this._panStart.px + (e.clientX - this._panStart.x);
      this.panY = this._panStart.py + (e.clientY - this._panStart.y);
      this.render();
    });
    this.hostEl.addEventListener("pointerup", () => {
      this._panning = false;
      this.hostEl.classList.remove("panning");
    });
    this.hostEl.addEventListener("dblclick", () => {
      this.panX = 0;
      this.panY = 0;
      this.render();
    });

    const ro = new ResizeObserver(() => this.render());
    ro.observe(this.hostEl);
  }

  setFrameData({ graded, neutral, frameMeta }) {
    // The view rotation is only for looking at this locked frame; an editable one is shown the way it is saved
    if (frameMeta?.frame !== this.frameMeta?.frame || ["prescanned", "adjusting"].includes(frameMeta?.state)) this.rotation = 0;
    this.graded = graded;
    this.neutral = neutral;
    this.frameMeta = frameMeta;
    this._gradedCanvas = null;
    this._gradedKey = null;
    this._neutralCanvas = null;
    this._neutralKey = null;
    this.render();
  }

  /** Where a click landed in the frame picture, as 0..1 across and down, whatever the zoom, pan and view rotation. */
  pointAt(e) {
    const rect = this.canvasEl.getBoundingClientRect();
    const x = (e.clientX - rect.left) / rect.width;
    const y = (e.clientY - rect.top) / rect.height;
    return { 0: [x, y], 90: [y, 1 - x], 180: [1 - x, 1 - y], 270: [1 - y, x] }[this.rotation];
  }

  setZoom(z, panX = 0, panY = 0) {
    this.zoom = z;
    this.panX = panX;
    this.panY = panY;
    this.hostEl.classList.toggle("pannable", z !== "fit");
    this.render();
  }

  /** Screen points per picture pixel at the current zoom. */
  scale(zoom = this.zoom) {
    if (typeof zoom === "number") return zoom;
    if (zoom !== "fit") return zoom.timesFit * this.scale("fit");
    const host = this.hostEl.getBoundingClientRect();
    const swapped = this.rotation === 90 || this.rotation === 270;
    const srcW = swapped ? this.graded.height : this.graded.width;
    const srcH = swapped ? this.graded.width : this.graded.height;
    return Math.min(Math.max(80, host.width - 24) / srcW, Math.max(80, host.height - 24) / srcH);
  }

  /** One step in (1) or out (-1), around the middle of the view. */
  stepZoom(dir) {
    this._zoomBy(ZOOM_STEP ** dir, 0, 0, "ease-in-out"); // like Photoshop's keys, measured
  }

  /** Zoom with the scroll wheel, around the pointer. */
  wheelZoom(e) {
    if (this._panning || !e.deltaY) return;
    const host = this.hostEl.getBoundingClientRect();
    const factor = Math.exp(-e.deltaY * WHEEL_ZOOM);
    this._zoomBy(
      Math.max(1 / ZOOM_STEP, Math.min(factor, ZOOM_STEP)),
      e.clientX - host.left - host.width / 2,
      e.clientY - host.top - host.height / 2,
      "ease-out" // starts at once, so it keeps up with a stream of small scrolls
    );
  }

  /**
   * Zoom from the size on screen, keeping the spot at x, y (from the middle of the view) in place.
   * Kept relative to Fit, so the size stays the same when a sharper picture of the frame arrives.
   */
  _zoomBy(factor, x, y, easing) {
    if (!this.graded) return;
    const fit = this.scale("fit");
    const now = this.scale() / fit;
    const max = Math.max(4, 2 / fit); // 4x Fit, or 200% if that is larger
    if (factor < 1 ? now <= MIN_TIMES_FIT : now >= max) return;
    const next = Math.max(MIN_TIMES_FIT, Math.min(now * factor, max));
    const grow = next / now;
    const before = this.canvasEl.getBoundingClientRect();
    if ((now - 1) * (next - 1) < 0 || Math.abs(next - 1) < 1e-6) this.setZoom("fit"); // stop at Fit on the way past
    else if (next < 1) this.setZoom({ timesFit: next }, this.panX * grow, this.panY * grow); // all in view: don't drift to the pointer
    else this.setZoom({ timesFit: next }, x - (x - this.panX) * grow, y - (y - this.panY) * grow);
    this._glideFrom(before, easing);
  }

  /** Move the picture, already drawn at its new size, smoothly there from where it was on screen. */
  _glideFrom(before, easing) {
    if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    const after = this.canvasEl.getBoundingClientRect();
    const x = this.panX + (before.left + before.right - after.left - after.right) / 2;
    const y = this.panY + (before.top + before.bottom - after.top - after.bottom) / 2;
    const timing = { duration: 130, easing };
    this._glides = [
      this.canvasEl.animate(
        [
          { transform: `translate(${x}px, ${y}px) scale(${before.width / after.width})` },
          { transform: `translate(${this.panX}px, ${this.panY}px) scale(1)` },
        ],
        timing
      ),
      this.splitHandleEl.animate([this._splitHandleAt(before), this._splitHandleAt(after)], timing),
    ];
    // Start now, not at the next screen update: otherwise fast scrolling restarts it before it ever moves.
    this._glides.forEach((g) => (g.startTime = document.timeline.currentTime));
  }

  /** Where the split handle goes for a picture at `rect`. */
  _splitHandleAt(rect) {
    const host = this.hostEl.getBoundingClientRect();
    return {
      top: `${rect.top - host.top}px`,
      height: `${rect.height}px`,
      left: `${rect.left - host.left + rect.width * this.splitPos}px`,
    };
  }

  rotate(deltaDeg) {
    this.rotation = (this.rotation + deltaDeg + 360) % 360;
    this.panX = 0;
    this.panY = 0;
    this.render();
  }

  render() {
    if (!this.graded) return;
    const hostRect = this.hostEl.getBoundingClientRect();
    if (hostRect.width < 10 || hostRect.height < 10) return;
    this._glides.forEach((a) => a.cancel()); // everything below measures and moves the picture where it ends up

    const swapped = this.rotation === 90 || this.rotation === 270;
    const srcW = swapped ? this.graded.height : this.graded.width;
    const srcH = swapped ? this.graded.width : this.graded.height;

    const scale = this.scale();
    const drawW = Math.round(srcW * scale);
    const drawH = Math.round(srcH * scale);

    const dpr = Math.min(window.devicePixelRatio || 1, 2, Math.sqrt(MAX_CANVAS_PIXELS / (drawW * drawH)));
    const targetW = Math.max(1, Math.round(drawW * dpr));
    const targetH = Math.max(1, Math.round(drawH * dpr));
    if (this.canvasEl.style.width !== `${drawW}px`) this.canvasEl.style.width = `${drawW}px`;
    if (this.canvasEl.style.height !== `${drawH}px`) this.canvasEl.style.height = `${drawH}px`;
    this.canvasEl.style.transform = this.zoom === "fit" ? "" : `translate(${this.panX}px, ${this.panY}px)`;
    if (this.canvasEl.width !== targetW) this.canvasEl.width = targetW;
    if (this.canvasEl.height !== targetH) this.canvasEl.height = targetH;

    const ctx = this.canvasEl.getContext("2d");
    ctx.save();
    ctx.scale(dpr, dpr);
    ctx.imageSmoothingEnabled = true;
    ctx.imageSmoothingQuality = "high";

    const getGradedCanvas = () => {
      const k = `${this.showClipping ? 1 : 0}`;
      if (!this._gradedCanvas || this._gradedKey !== k) {
        const gradedData = this.showClipping
          ? applyClippingOverlay(this.graded.imageData)
          : this.graded.imageData;
        this._gradedCanvas = makeOffscreen(gradedData);
        this._gradedKey = k;
      }
      return this._gradedCanvas;
    };
    const getNeutralCanvas = () => {
      const k = `${this.showClipping ? 1 : 0}`;
      if (!this._neutralCanvas || this._neutralKey !== k) {
        const neutralData = this.showClipping
          ? applyClippingOverlay(this.neutral.imageData)
          : this.neutral.imageData;
        this._neutralCanvas = makeOffscreen(neutralData);
        this._neutralKey = k;
      }
      return this._neutralCanvas;
    };

    const drawRotated = (imgCanvas) => {
      ctx.save();
      ctx.translate(drawW / 2, drawH / 2);
      ctx.rotate((this.rotation * Math.PI) / 180);
      const rw = swapped ? drawH : drawW;
      const rh = swapped ? drawW : drawH;
      ctx.drawImage(imgCanvas, -rw / 2, -rh / 2, rw, rh);
      ctx.restore();
    };

    if (this.splitMode && this.neutral) {
      const neutralCanvas = getNeutralCanvas();
      const gradedCanvas = getGradedCanvas();
      const splitX = Math.round(drawW * this.splitPos);

      // Left = Before (Neutral)
      ctx.save();
      ctx.beginPath();
      ctx.rect(0, 0, splitX, drawH);
      ctx.clip();
      drawRotated(neutralCanvas);
      ctx.restore();

      // Right = After (Graded)
      ctx.save();
      ctx.beginPath();
      ctx.rect(splitX, 0, drawW - splitX, drawH);
      ctx.clip();
      drawRotated(gradedCanvas);
      ctx.restore();

      // Position split handle aligned with canvas rect
      this.splitHandleEl.classList.remove("hidden");
      this.splitHandleEl.style.bottom = "auto";
      Object.assign(this.splitHandleEl.style, this._splitHandleAt(this.canvasEl.getBoundingClientRect()));
    } else {
      this.splitHandleEl.classList.add("hidden");
      if (this.showBefore && this.neutral) {
        drawRotated(getNeutralCanvas());
      } else {
        drawRotated(getGradedCanvas());
      }
    }
    ctx.restore();

    this.beforeBadgeEl.classList.toggle("hidden", !(this.showBefore && !this.splitMode));

    if (this.frameMeta) {
      const f = this.frameMeta;
      this.statusPillEl.textContent = `${frameTag(f)} • ${f.state_label}`;
      const irTxt = this.graded.hasIr ? " • 10-bit + IR" : " • 10-bit";
      const rotTxt = this.rotation ? ` • Preview ${this.rotation}°` : "";
      const clipTxt = this.showClipping ? " • Clipping ON" : "";
      const resTxt =
        this.graded.isHires || f.has_fine_image
          ? `HI-RES ${f.fine_width || this.graded.width}×${f.fine_height || this.graded.height}`
          : `Preview ${this.graded.width}×${this.graded.height}`;
      this.metaPillEl.textContent = `${resTxt}${irTxt}${rotTxt}${clipTxt}`;
    }
  }
}
