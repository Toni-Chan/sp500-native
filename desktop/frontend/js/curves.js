/**
 * Draggable tone curves: master, red, green and blue. The drawing uses the same spline as the renderer (`src/curves.rs`).
 */

const MAX_POINTS = 16;
const MIN_GAP = 4; // input distance kept between neighbours
const GRAB = 10; // px
const PAD = 7; // px, so end points are not cut off
const COLORS = ["#f1f5f9", "#f87171", "#4ade80", "#60a5fa"];
const STRAIGHT = [[0, 0], [255, 255]];

/** Outputs for inputs 0..255 through `[input, output]` points: natural cubic spline, flat outside the end points. */
export function curveValues(points) {
  const p = points.length >= 2 ? points : STRAIGHT;
  const n = p.length;
  const m = new Array(n).fill(0);
  const u = new Array(n).fill(0);
  for (let i = 1; i < n - 1; i++) {
    const h0 = p[i][0] - p[i - 1][0];
    const h1 = p[i + 1][0] - p[i][0];
    const s = h0 / (h0 + h1);
    const d = s * m[i - 1] + 2;
    m[i] = (s - 1) / d;
    u[i] = ((6 * ((p[i + 1][1] - p[i][1]) / h1 - (p[i][1] - p[i - 1][1]) / h0)) / (h0 + h1) - s * u[i - 1]) / d;
  }
  m[n - 1] = 0;
  for (let i = n - 2; i >= 0; i--) m[i] = m[i] * m[i + 1] + u[i];
  let k = 0;
  return Array.from({ length: 256 }, (_, v) => {
    const x = Math.max(p[0][0], Math.min(p[n - 1][0], v));
    while (k + 2 < n && x > p[k + 1][0]) k++;
    const h = p[k + 1][0] - p[k][0];
    const a = (p[k + 1][0] - x) / h;
    const b = (x - p[k][0]) / h;
    const y = a * p[k][1] + b * p[k + 1][1] + (((a ** 3 - a) * m[k] + (b ** 3 - b) * m[k + 1]) * h * h) / 6;
    return Math.max(0, Math.min(255, y));
  });
}

const clamp = (v, lo, hi) => Math.max(lo, Math.min(hi, v));

export class CurveEditor {
  /**
   * `onChange(curves)` gets all four point lists after every change; `onShown(shown)` runs when the eye is clicked,
   * which only hides the curves in the view.
   */
  constructor({ canvasEl, readoutEl, eyeEl, onChange, onShown }) {
    this.canvas = canvasEl;
    this.eye = eyeEl;
    this.onShown = onShown;
    this.shown = true;
    this.readout = readoutEl;
    this.onChange = onChange;
    this.curves = [[], [], [], []];
    this.channel = 0;
    this.selected = -1;
    this.dragging = false;
    this.enabled = false;
    this.hist = null;
    this._bind();
  }

  /** Show a frame's curves; the point selection does not carry over to another frame. */
  setCurves(frame, curves, enabled) {
    if (frame !== this.frame) this.selected = -1;
    this.frame = frame;
    this.enabled = enabled;
    this.canvas.classList.toggle("locked", !enabled);
    if (this.dragging) return; // the hand on the point wins over what comes back from the app
    this.curves = curves.map((c) => c.map((p) => [...p]));
    if (this.selected >= this.points().length) this.selected = -1;
    this.draw();
  }

  /** Back to showing the curves: the picture was just drawn with them. */
  showCurves() {
    this.shown = true;
    this.draw();
  }

  setHistogram(hist) {
    this.hist = hist;
    this.draw();
  }

  /** Straighten the shown curve only. */
  resetChannel() {
    if (!this.enabled) return;
    this.selected = -1;
    this._commit([]);
  }

  setChannel(i) {
    this.channel = i;
    this.selected = -1;
    this.draw();
  }

  points() {
    return this.curves[this.channel].length >= 2 ? this.curves[this.channel] : STRAIGHT;
  }

  _commit(points) {
    this.curves[this.channel] = points;
    this.draw();
    this.onChange(this.curves.map((c) => c.map((p) => [...p])));
  }

  _size() {
    return { w: this.canvas.clientWidth, h: this.canvas.clientHeight };
  }

  _toPx([x, y]) {
    const { w, h } = this._size();
    return [PAD + (x / 255) * (w - 2 * PAD), h - PAD - (y / 255) * (h - 2 * PAD)];
  }

  /** Pointer position in 0..255 units, not yet limited to the panel. */
  _fromEvent(e) {
    const r = this.canvas.getBoundingClientRect();
    const { w, h } = this._size();
    return [((e.clientX - r.left - PAD) / (w - 2 * PAD)) * 255, ((h - PAD - (e.clientY - r.top)) / (h - 2 * PAD)) * 255];
  }

  _hit(e) {
    const r = this.canvas.getBoundingClientRect();
    const dist = this.points().map((p) => {
      const [x, y] = this._toPx(p);
      return Math.hypot(x - (e.clientX - r.left), y - (e.clientY - r.top));
    });
    const i = dist.indexOf(Math.min(...dist));
    return dist[i] <= GRAB ? i : -1;
  }

  _move(i, x, y) {
    const p = this.points().map((q) => [...q]);
    const lo = i > 0 ? p[i - 1][0] + MIN_GAP : 0;
    const hi = i < p.length - 1 ? p[i + 1][0] - MIN_GAP : 255;
    p[i] = [clamp(Math.round(x), lo, hi), clamp(Math.round(y), 0, 255)];
    this._commit(p);
  }

  /** End points stay: a curve needs two. */
  removePoint(i) {
    if (!this.enabled || i <= 0 || i >= this.points().length - 1) return;
    this.selected = -1;
    this._commit(this.points().filter((_, k) => k !== i));
  }

  _bind() {
    const c = this.canvas;
    this.eye.addEventListener("click", () => {
      this.shown = !this.shown;
      this.draw();
      this.onShown(this.shown);
    });
    c.addEventListener("pointerdown", (e) => {
      if (!this.enabled || e.button !== 0) return;
      c.setPointerCapture(e.pointerId);
      this.dragging = true;
      this.selected = this._hit(e);
      if (this.selected < 0) {
        const p = this.points();
        const [x, y] = this._fromEvent(e).map((v) => clamp(Math.round(v), 0, 255));
        const i = p.findIndex((q) => q[0] > x);
        const fits = i > 0 && x - p[i - 1][0] >= MIN_GAP && p[i][0] - x >= MIN_GAP;
        if (fits && p.length < MAX_POINTS) {
          this.selected = i;
          this._commit([...p.slice(0, i), [x, y], ...p.slice(i)]);
        }
      }
      this.draw();
    });
    c.addEventListener("pointermove", (e) => {
      const [x, y] = this._fromEvent(e);
      if (!this.dragging || this.selected < 0) {
        const v = clamp(Math.round(x), 0, 255);
        this._read(v, curveValues(this.points())[v]);
        return;
      }
      // pulled well out of the panel: let go of the point, like Photoshop
      if (Math.max(-x, x - 255, -y, y - 255) > 40) {
        this.removePoint(this.selected);
        return;
      }
      this._move(this.selected, x, y);
    });
    const stop = () => {
      this.dragging = false;
    };
    c.addEventListener("pointerup", stop);
    c.addEventListener("pointercancel", stop);
    c.addEventListener("dblclick", (e) => this.removePoint(this._hit(e)));
    c.addEventListener("keydown", (e) => {
      // no arrow keys here: they switch frames, and must not bend a curve by accident
      if (e.key !== "Delete" && e.key !== "Backspace") return;
      e.preventDefault();
      e.stopPropagation(); // elsewhere this key resets C/M/Y/D
      this.removePoint(this.selected);
    });
    new ResizeObserver(() => this.draw()).observe(c);
  }

  _read(x, y) {
    this.readout.textContent = `In ${x} · Out ${Math.round(y)}`;
  }

  draw() {
    this.eye.disabled = !this.enabled || this.curves.every((c) => c.length < 2);
    this.eye.setAttribute("aria-pressed", String(this.shown));
    const { w, h } = this._size();
    if (!w || !h) return; // not laid out yet
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    if (this.canvas.width !== Math.round(w * dpr) || this.canvas.height !== Math.round(h * dpr)) {
      this.canvas.width = Math.round(w * dpr);
      this.canvas.height = Math.round(h * dpr);
    }
    const ctx = this.canvas.getContext("2d");
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, w, h);

    ctx.lineWidth = 1;
    ctx.strokeStyle = "rgba(255, 255, 255, 0.07)";
    ctx.beginPath();
    for (let i = 0; i <= 4; i++) {
      const [x, y] = this._toPx([(i * 255) / 4, (i * 255) / 4]);
      ctx.moveTo(x, PAD);
      ctx.lineTo(x, h - PAD);
      ctx.moveTo(PAD, y);
      ctx.lineTo(w - PAD, y);
    }
    ctx.moveTo(...this._toPx([0, 0]));
    ctx.lineTo(...this._toPx([255, 255]));
    ctx.stroke();

    const color = COLORS[this.channel];
    if (this.hist) {
      const bins = [this.hist.y, this.hist.r, this.hist.g, this.hist.b][this.channel];
      const peak = Math.max(1, ...bins.subarray(2, 254));
      ctx.beginPath();
      ctx.moveTo(...this._toPx([0, 0]));
      bins.forEach((n, i) => ctx.lineTo(...this._toPx([i, 255 * Math.min(1, n / peak) ** 0.85])));
      ctx.lineTo(...this._toPx([255, 0]));
      ctx.globalAlpha = 0.16;
      ctx.fillStyle = color;
      ctx.fill();
      ctx.globalAlpha = 1;
    }

    const line = (channel, alpha, width) => {
      ctx.beginPath();
      curveValues(this.curves[channel]).forEach((y, x) => ctx.lineTo(...this._toPx([x, y])));
      ctx.globalAlpha = alpha;
      ctx.lineWidth = width;
      ctx.strokeStyle = COLORS[channel];
      ctx.stroke();
      ctx.globalAlpha = 1;
    };
    // the other channels stay faintly visible once they are in use
    this.curves.forEach((c, i) => i !== this.channel && c.length >= 2 && line(i, 0.35, 1));
    line(this.channel, this.shown ? 1 : 0.35, 1.6);

    this.points().forEach((p, i) => {
      const [x, y] = this._toPx(p);
      ctx.beginPath();
      ctx.arc(x, y, 4, 0, 2 * Math.PI);
      ctx.fillStyle = i === this.selected ? color : "#0d0f13";
      ctx.fill();
      ctx.lineWidth = 1.5;
      ctx.strokeStyle = color;
      ctx.stroke();
    });
    if (!this.shown) this.readout.textContent = "Curves hidden (view only)";
    else if (this.selected >= 0) this._read(...this.points()[this.selected]);
    else this.readout.textContent = "Click to add a point";
  }
}
