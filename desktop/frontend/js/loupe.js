/**
 * Single-frame darkroom Loupe canvas controller:
 * - Fit / 100% / 200% zoom + drag panning
 * - Preview rotation (0 / 90 / 180 / 270 deg)
 * - Live Before / After toggle & draggable vertical Split Curtain
 * - Real-time highlight (crimson) and shadow (cobalt) clipping overlay
 */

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

    this.zoom = "fit"; // "fit" | 1 | 2
    this.rotation = 0; // 0 | 90 | 180 | 270
    this.showBefore = false;
    this.splitMode = false;
    this.splitPos = 0.5;
    this.showClipping = false;

    this.panX = 0;
    this.panY = 0;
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
      if (this.zoom === "fit" || e.target.closest(".split-handle")) return;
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

  setZoom(z) {
    this.zoom = z;
    this.panX = 0;
    this.panY = 0;
    this.hostEl.classList.toggle("pannable", z !== "fit");
    this.render();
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

    const swapped = this.rotation === 90 || this.rotation === 270;
    const srcW = swapped ? this.graded.height : this.graded.width;
    const srcH = swapped ? this.graded.width : this.graded.height;

    let drawW;
    let drawH;
    if (this.zoom === "fit") {
      const availW = Math.max(80, hostRect.width - 24);
      const availH = Math.max(80, hostRect.height - 24);
      const scale = Math.min(availW / srcW, availH / srcH);
      drawW = Math.round(srcW * scale);
      drawH = Math.round(srcH * scale);
    } else {
      const factor = Number(this.zoom) || 1;
      drawW = Math.round(srcW * factor);
      drawH = Math.round(srcH * factor);
    }

    const dpr = Math.min(window.devicePixelRatio || 1, 2);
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
      const cRect = this.canvasEl.getBoundingClientRect();
      const hRect = this.hostEl.getBoundingClientRect();
      this.splitHandleEl.classList.remove("hidden");
      this.splitHandleEl.style.top = `${cRect.top - hRect.top}px`;
      this.splitHandleEl.style.height = `${cRect.height}px`;
      this.splitHandleEl.style.bottom = "auto";
      this.splitHandleEl.style.left = `${cRect.left - hRect.left + cRect.width * this.splitPos}px`;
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
      const fnsTxt = f.fns_label ? ` (#${f.fns_label})` : "";
      this.statusPillEl.textContent = `F${String(f.frame).padStart(2, "0")}${fnsTxt} • ${f.state_label}`;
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
