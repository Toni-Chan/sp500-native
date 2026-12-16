/**
 * Bottom reverse-order 35mm filmstrip dock renderer.
 */

import { shortState } from "./contact.js";

function formatAdjMicro(a) {
  const parts = [];
  if (a.c) parts.push(`C${a.c > 0 ? "+" : ""}${a.c}`);
  if (a.m) parts.push(`M${a.m > 0 ? "+" : ""}${a.m}`);
  if (a.y) parts.push(`Y${a.y > 0 ? "+" : ""}${a.y}`);
  if (a.d) parts.push(`D${a.d > 0 ? "+" : ""}${a.d}`);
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

  railEl.innerHTML = "";
  for (let i = n - 1; i >= 0; i--) {
    const f = frames[i];
    const card = document.createElement("div");
    card.className = `thumb-card state-${f.state}`;
    card.setAttribute("role", "option");
    card.setAttribute("aria-selected", String(f.frame === selectedFrame));
    card.dataset.frame = String(f.frame);
    if (f.frame === selectedFrame) card.classList.add("selected");
    if (snap.waiting_for === f.frame) card.classList.add("waiting");

    const imgWrap = document.createElement("div");
    imgWrap.className = "thumb-img-wrap";
    const cached = thumbCache.get(f.frame)?.data;
    if (cached) {
      const c = document.createElement("canvas");
      c.width = cached.width;
      c.height = cached.height;
      c.getContext("2d").putImageData(cached.imageData, 0, 0);
      imgWrap.appendChild(c);
    } else {
      const ph = document.createElement("span");
      ph.className = "thumb-placeholder";
      ph.textContent = f.has_image ? "…" : `F${String(f.frame).padStart(2, "0")}`;
      imgWrap.appendChild(ph);
    }

    const adjStr = formatAdjMicro(f.adjust);
    if (adjStr) {
      const tag = document.createElement("span");
      tag.className = "thumb-adj-tag";
      tag.textContent = adjStr;
      imgWrap.appendChild(tag);
    }
    if (snap.waiting_for === f.frame) {
      const wt = document.createElement("span");
      wt.className = "thumb-wait-tag";
      wt.textContent = "WAIT";
      imgWrap.appendChild(wt);
    }

    const foot = document.createElement("div");
    foot.className = "thumb-foot";
    const fn = document.createElement("span");
    fn.className = "mono";
    fn.style.fontWeight = "700";
    fn.textContent = `F${String(f.frame).padStart(2, "0")}`;
    const st = document.createElement("span");
    st.className = "muted";
    st.style.fontSize = "10px";
    st.textContent = shortState(f.state);
    foot.append(fn, st);

    const bar = document.createElement("div");
    bar.className = `thumb-state-bar bar-${f.state}`;

    card.append(imgWrap, foot, bar);
    card.addEventListener("click", () => onSelect(f.frame));
    railEl.appendChild(card);
  }
}

export function scrollSelectedThumbIntoView(railEl, frame) {
  const el = railEl.querySelector(`[data-frame="${frame}"]`);
  if (el) {
    el.scrollIntoView({ behavior: "smooth", block: "nearest", inline: "nearest" });
  }
}
