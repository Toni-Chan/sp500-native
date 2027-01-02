/**
 * Bottom reverse-order 35mm filmstrip dock renderer.
 */

import { shortState } from "./contact.js";

function fmtAdjNum(v) {
  const n = Number(v) || 0;
  const abs = Math.abs(n);
  const body = Math.abs(abs - Math.round(abs)) < 0.005 ? String(Math.round(abs)) : abs.toFixed(1);
  return `${n > 0 ? "+" : "-"}${body}`;
}

function formatAdjMicro(a) {
  const parts = [];
  if (Math.abs(Number(a.c) || 0) >= 0.005) parts.push(`C${fmtAdjNum(a.c)}`);
  if (Math.abs(Number(a.m) || 0) >= 0.005) parts.push(`M${fmtAdjNum(a.m)}`);
  if (Math.abs(Number(a.y) || 0) >= 0.005) parts.push(`Y${fmtAdjNum(a.y)}`);
  if (Math.abs(Number(a.d) || 0) >= 0.005) parts.push(`D${fmtAdjNum(a.d)}`);
  return parts.join(" ");
}

export function renderFilmstrip({
  railEl,
  orderEl,
  countsEl,
  progressBarEl,
  snap,
  selectedFrame,
  thumbCache,
  onSelect,
}) {
  const frames = snap.frames || [];
  const n = frames.length;

  if (n === 0) {
    orderEl.textContent = "Scan order: reverse (highest frame first)";
    countsEl.textContent = snap.roll_stage === "prescanning" ? "Scanning roll…" : "No roll active";
    progressBarEl.style.width = "0%";
    railEl.innerHTML = `<div class="empty-mini">Frames will appear here automatically as intake prescan discovers them.</div>`;
    return;
  }

  const hiFrame = frames[n - 1].frame;
  const loFrame = frames[0].frame;
  orderEl.textContent = `Scan order: F${String(hiFrame).padStart(2, "0")} → F${String(loFrame).padStart(2, "0")}`;
  if (snap.discovered_frames === null || snap.discovered_frames === undefined) {
    countsEl.textContent = `Found ${snap.prescanned_count} frame(s) (prescanning…)`;
    progressBarEl.style.width = "0%";
  } else {
    const passPart = snap.passed_count > 0 ? `  •  PASS ${snap.passed_count}` : "";
    countsEl.textContent = `Found ${n}  •  Confirmed ${snap.confirmed_count}/${n}${passPart}  •  Done ${snap.done_count}/${n}`;
    progressBarEl.style.width = `${Math.round((snap.done_count / Math.max(1, n)) * 100)}%`;
  }

  // Incremental DOM update: reuse existing thumb cards & only repaint a card's canvas
  // when its pre-downscaled thumbnail key actually changes (prevents 100+ MB blits per keypress!).
  const existingEmpty = railEl.querySelector(".empty-mini");
  if (existingEmpty) railEl.innerHTML = "";

  const desiredFrames = [];
  for (let i = n - 1; i >= 0; i--) desiredFrames.push(frames[i]);

  // Index current DOM cards by frame number
  const existingMap = new Map();
  for (const child of Array.from(railEl.children)) {
    const fId = Number(child.dataset.frame);
    if (!Number.isNaN(fId)) existingMap.set(fId, child);
  }
  const desiredSet = new Set(desiredFrames.map((f) => f.frame));
  for (const [fId, el] of existingMap.entries()) {
    if (!desiredSet.has(fId)) {
      el.remove();
      existingMap.delete(fId);
    }
  }

  for (let idx = 0; idx < desiredFrames.length; idx++) {
    const f = desiredFrames[idx];
    let card = existingMap.get(f.frame);
    if (!card) {
      card = document.createElement("div");
      card.setAttribute("role", "option");
      card.dataset.frame = String(f.frame);
      card.dataset.thumbKey = "";

      const imgWrap = document.createElement("div");
      imgWrap.className = "thumb-img-wrap";
      const canvas = document.createElement("canvas");
      canvas.className = "thumb-canvas hidden";
      const ph = document.createElement("span");
      ph.className = "thumb-placeholder";
      const adjTag = document.createElement("span");
      adjTag.className = "thumb-adj-tag hidden";
      const waitTag = document.createElement("span");
      waitTag.className = "thumb-wait-tag hidden";
      waitTag.textContent = "WAIT";
      imgWrap.append(canvas, ph, adjTag, waitTag);

      const foot = document.createElement("div");
      foot.className = "thumb-foot";
      const footLeft = document.createElement("span");
      footLeft.className = "thumb-foot-left";
      const fn = document.createElement("span");
      fn.className = "mono";
      fn.style.fontWeight = "700";
      fn.textContent = `F${String(f.frame).padStart(2, "0")}`;
      const fnsTag = document.createElement("span");
      fnsTag.className = "thumb-fns-tag hidden";
      footLeft.append(fn, fnsTag);
      const st = document.createElement("span");
      st.className = "muted thumb-st-lbl";
      st.style.fontSize = "10px";
      foot.append(footLeft, st);

      const bar = document.createElement("div");
      bar.className = "thumb-state-bar";

      card.append(imgWrap, foot, bar);
      card.addEventListener("click", () => onSelect(f.frame));
    }

    // Ensure reverse-order DOM position without recreating the node
    const curAtIdx = railEl.children[idx];
    if (curAtIdx !== card) {
      railEl.insertBefore(card, curAtIdx || null);
    }

    const isSelected = f.frame === selectedFrame;
    const isWaiting = snap.waiting_for === f.frame;
    card.className = `thumb-card state-${f.state}${isSelected ? " selected" : ""}${isWaiting ? " waiting" : ""}`;
    card.setAttribute("aria-selected", String(isSelected));

    const entry = thumbCache.get(f.frame);
    const canvas = card.querySelector(".thumb-canvas");
    const ph = card.querySelector(".thumb-placeholder");
    if (entry && entry.thumbCanvas) {
      if (card.dataset.thumbKey !== entry.key) {
        const src = entry.thumbCanvas;
        canvas.width = src.width;
        canvas.height = src.height;
        canvas.getContext("2d").drawImage(src, 0, 0);
        card.dataset.thumbKey = entry.key;
      }
      canvas.classList.remove("hidden");
      ph.classList.add("hidden");
    } else {
      card.dataset.thumbKey = "";
      canvas.classList.add("hidden");
      ph.classList.remove("hidden");
      ph.textContent = f.has_image ? "…" : `F${String(f.frame).padStart(2, "0")}`;
    }

    const adjStr = formatAdjMicro(f.adjust);
    const adjTag = card.querySelector(".thumb-adj-tag");
    if (adjStr) {
      adjTag.textContent = adjStr;
      adjTag.classList.remove("hidden");
    } else {
      adjTag.classList.add("hidden");
    }

    const waitTag = card.querySelector(".thumb-wait-tag");
    waitTag.classList.toggle("hidden", !isWaiting);

    const fnsTag = card.querySelector(".thumb-fns-tag");
    if (fnsTag) {
      if (f.fns_label) {
        const fnsText = `#${f.fns_label}`;
        if (fnsTag.textContent !== fnsText) fnsTag.textContent = fnsText;
        fnsTag.classList.remove("hidden");
      } else {
        fnsTag.classList.add("hidden");
      }
    }

    const stLbl = card.querySelector(".thumb-st-lbl");
    const stText = shortState(f.state);
    if (stLbl.textContent !== stText) stLbl.textContent = stText;

    const bar = card.querySelector(".thumb-state-bar");
    const barCls = `thumb-state-bar bar-${f.state}`;
    if (bar.className !== barCls) bar.className = barCls;
  }
}

export function scrollSelectedThumbIntoView(railEl, frame) {
  const el = railEl.querySelector(`[data-frame="${frame}"]`);
  if (el) {
    el.scrollIntoView({ behavior: "smooth", block: "nearest", inline: "nearest" });
  }
}
