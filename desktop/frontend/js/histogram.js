/**
 * Crisp high-DPI 256-bin RGB + Luminance histogram renderer.
 */

export function drawHistogram(canvas, frameData, shadowEl, highlightEl) {
  const dpr = Math.min(window.devicePixelRatio || 1, 2);
  const rect = canvas.getBoundingClientRect();
  const cssW = Math.max(160, Math.round(rect.width || 280));
  const cssH = Math.max(72, Math.round(rect.height || 92));
  if (canvas.width !== cssW * dpr || canvas.height !== cssH * dpr) {
    canvas.width = cssW * dpr;
    canvas.height = cssH * dpr;
  }

  const ctx = canvas.getContext("2d");
  ctx.save();
  ctx.scale(dpr, dpr);
  ctx.clearRect(0, 0, cssW, cssH);

  // Subtle darkroom quartile gridlines
  ctx.strokeStyle = "rgba(255, 255, 255, 0.055)";
  ctx.lineWidth = 1;
  for (let i = 1; i <= 3; i++) {
    const x = Math.round((cssW * i) / 4) + 0.5;
    ctx.beginPath();
    ctx.moveTo(x, 0);
    ctx.lineTo(x, cssH);
    ctx.stroke();
  }
  const midY = Math.round(cssH * 0.5) + 0.5;
  ctx.beginPath();
  ctx.moveTo(0, midY);
  ctx.lineTo(cssW, midY);
  ctx.stroke();

  if (!frameData || !frameData.hist) {
    ctx.fillStyle = "rgba(154, 161, 174, 0.45)";
    ctx.font = "11px ui-monospace, monospace";
    ctx.textAlign = "center";
    ctx.fillText("No prescan selected", cssW / 2, cssH / 2 + 4);
    ctx.restore();
    if (shadowEl) {
      shadowEl.textContent = "S 0.0%";
      shadowEl.classList.remove("warn");
    }
    if (highlightEl) {
      highlightEl.textContent = "H 0.0%";
      highlightEl.classList.remove("warn");
    }
    return;
  }

  const { r, g, b, y } = frameData.hist;
  const total = Math.max(1, frameData.width * frameData.height);

  // Clipping percentage pills
  const sPct = (frameData.clipShadow / total) * 100;
  const hPct = (frameData.clipHighlight / total) * 100;
  if (shadowEl) {
    shadowEl.textContent = `S ${sPct.toFixed(1)}%`;
    shadowEl.classList.toggle("warn", sPct >= 1.5);
  }
  if (highlightEl) {
    highlightEl.textContent = `H ${hPct.toFixed(1)}%`;
    highlightEl.classList.toggle("warn", hPct >= 1.5);
  }

  // Compute robust peak excluding extreme 0/255 clip spikes so midtones stay legible
  let peak = 1;
  for (let i = 2; i < 254; i++) {
    if (r[i] > peak) peak = r[i];
    if (g[i] > peak) peak = g[i];
    if (b[i] > peak) peak = b[i];
    if (y[i] > peak) peak = y[i];
  }
  // Softly incorporate extreme bins if whole image is flat
  const edgeMax = Math.max(r[0], r[255], g[0], g[255], b[0], b[255]);
  if (peak < 8 && edgeMax > peak) peak = edgeMax;

  const padTop = 6;
  const usableH = cssH - padTop - 2;
  const plotCurve = (bins, fill, stroke, composite = "lighter") => {
    ctx.save();
    ctx.globalCompositeOperation = composite;
    ctx.beginPath();
    ctx.moveTo(0, cssH);
    for (let i = 0; i < 256; i++) {
      const x = (i / 255) * cssW;
      const norm = Math.min(1, bins[i] / peak);
      const yy = cssH - Math.pow(norm, 0.85) * usableH;
      ctx.lineTo(x, yy);
    }
    ctx.lineTo(cssW, cssH);
    ctx.closePath();
    ctx.fillStyle = fill;
    ctx.fill();

    if (stroke) {
      ctx.beginPath();
      for (let i = 0; i < 256; i++) {
        const x = (i / 255) * cssW;
        const norm = Math.min(1, bins[i] / peak);
        const yy = cssH - Math.pow(norm, 0.85) * usableH;
        if (i === 0) ctx.moveTo(x, yy);
        else ctx.lineTo(x, yy);
      }
      ctx.strokeStyle = stroke;
      ctx.lineWidth = 1.1;
      ctx.stroke();
    }
    ctx.restore();
  };

  if (frameData.isBw) {
    plotCurve(y, "rgba(226, 232, 240, 0.32)", "rgba(241, 245, 249, 0.85)", "source-over");
  } else {
    plotCurve(r, "rgba(239, 68, 68, 0.34)", "rgba(248, 113, 113, 0.72)", "lighter");
    plotCurve(g, "rgba(34, 197, 94, 0.32)", "rgba(74, 222, 128, 0.72)", "lighter");
    plotCurve(b, "rgba(59, 130, 246, 0.34)", "rgba(96, 165, 250, 0.78)", "lighter");
    plotCurve(y, "rgba(255, 255, 255, 0.08)", "rgba(255, 255, 255, 0.55)", "source-over");
  }

  ctx.restore();
}
