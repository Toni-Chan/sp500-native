/**
 * Frontier MS01-style 6-Up Light Table contact sheet view (paginated in reverse scan order).
 */

function fmtAdjNum(v) {
  const n = Number(v) || 0;
  const abs = Math.abs(n);
  const body = Math.abs(abs - Math.round(abs)) < 0.005 ? String(Math.round(abs)) : abs.toFixed(1);
  return `${n > 0 ? "+" : "-"}${body}`;
}

function formatAdjShort(a) {
  const parts = [];
  if (Math.abs(Number(a.c) || 0) >= 0.005) parts.push(`C${fmtAdjNum(a.c)}`);
  if (Math.abs(Number(a.m) || 0) >= 0.005) parts.push(`M${fmtAdjNum(a.m)}`);
  if (Math.abs(Number(a.y) || 0) >= 0.005) parts.push(`Y${fmtAdjNum(a.y)}`);
  if (Math.abs(Number(a.d) || 0) >= 0.005) parts.push(`D${fmtAdjNum(a.d)}`);
  return parts.join(" ");
}

export function renderContactSheet({
  gridEl,
  rangeEl,
  pageLabelEl,
  prevBtn,
  nextBtn,
  frames,
  selectedFrame,
  waitingFor,
  page,
  thumbCache,
  batchPassSet,
  onSelect,
  onOpenLoupe,
  onConfirm,
  onPass,
  onUnpass,
  onToggleBatchPass,
}) {
  // Reverse scan order: highest frame first (N..1)
  const ordered = [...frames].reverse();
  const pageSize = 6;
  const totalPages = Math.max(1, Math.ceil(ordered.length / pageSize));
  const clampedPage = Math.max(0, Math.min(page, totalPages - 1));
  const slice = ordered.slice(clampedPage * pageSize, (clampedPage + 1) * pageSize);

  if (slice.length > 0) {
    const hi = slice[0].frame;
    const lo = slice[slice.length - 1].frame;
    rangeEl.textContent = `Light Table — Frames F${String(hi).padStart(2, "0")} → F${String(lo).padStart(2, "0")} (reverse scan order)`;
  } else {
    rangeEl.textContent = "Light Table — No frames";
  }
  pageLabelEl.textContent = `${clampedPage + 1} / ${totalPages}`;
  prevBtn.disabled = clampedPage <= 0;
  nextBtn.disabled = clampedPage >= totalPages - 1;

  gridEl.innerHTML = "";
  for (const f of slice) {
    const isStagedPass = Boolean(batchPassSet && batchPassSet.has(f.frame));
    const isLockedSkip = f.state === "skipped";
    const tile = document.createElement("div");
    tile.className = "contact-tile";
    if (f.frame === selectedFrame) tile.classList.add("selected");
    if (waitingFor === f.frame) tile.classList.add("waiting");
    if (f.state === "passed") tile.classList.add("passed");
    if (isStagedPass) tile.classList.add("staged-pass");
    if (isLockedSkip) tile.classList.add("skipped");

    const media = document.createElement("div");
    media.className = "contact-tile-media";
    const entry = thumbCache.get(f.frame);
    const srcCanvas = entry?.contactCanvas || entry?.thumbCanvas;
    if (srcCanvas) {
      const c = document.createElement("canvas");
      c.width = srcCanvas.width;
      c.height = srcCanvas.height;
      c.getContext("2d").drawImage(srcCanvas, 0, 0);
      media.appendChild(c);
    } else {
      const ph = document.createElement("span");
      ph.className = "thumb-placeholder";
      ph.textContent = f.has_image ? "Rendering…" : `F${String(f.frame).padStart(2, "0")} pending`;
      media.appendChild(ph);
    }

    const adjStr = formatAdjShort(f.adjust);
    const shiftVal = Number(f.frame_shift || 0);
    const shiftStr = shiftVal !== 0 ? `${shiftVal > 0 ? "+" : ""}${(shiftVal * 0.01).toFixed(2)}mm` : "";
    const badgeText = [adjStr, shiftStr].filter(Boolean).join(" · ");
    if (badgeText) {
      const tag = document.createElement("span");
      tag.className = "thumb-adj-tag";
      tag.textContent = badgeText;
      media.appendChild(tag);
    }
    if (waitingFor === f.frame) {
      const wt = document.createElement("span");
      wt.className = "thumb-wait-tag";
      wt.textContent = "WAITING";
      media.appendChild(wt);
    } else if (isStagedPass) {
      const wt = document.createElement("span");
      wt.className = "thumb-wait-tag";
      wt.textContent = "PASS (staged)";
      media.appendChild(wt);
    }

    const foot = document.createElement("div");
    foot.className = "contact-tile-foot";
    const fWrap = document.createElement("span");
    fWrap.className = "thumb-foot-left";
    const fLbl = document.createElement("span");
    fLbl.className = "mono";
    fLbl.style.fontWeight = "700";
    fLbl.textContent = `F${String(f.frame).padStart(2, "0")}`;
    fWrap.appendChild(fLbl);
    if (f.fns_label) {
      const fnsEl = document.createElement("span");
      fnsEl.className = "thumb-fns-tag";
      fnsEl.textContent = `#${f.fns_label}`;
      fWrap.appendChild(fnsEl);
    }
    const stLbl = document.createElement("span");
    stLbl.className = `pill pill-${isStagedPass ? "amber" : stateTone(f.state)}`;
    stLbl.textContent = isStagedPass ? "PASS*" : shortState(f.state);
    foot.append(fWrap, stLbl);

    tile.append(media, foot);

    const editable = f.state === "prescanned" || f.state === "adjusting";
    const reversiblePass = f.state === "passed" && (typeof f.passable === "boolean" ? f.passable : true);
    const canPass = typeof f.passable === "boolean" ? f.passable : (editable || reversiblePass);
    if (editable || reversiblePass || canPass) {
      const qBar = document.createElement("div");
      qBar.className = "contact-quick-actions";
      if (reversiblePass && onUnpass) {
        const uBtn = document.createElement("button");
        uBtn.type = "button";
        uBtn.className = "btn btn-subtle btn-xs";
        uBtn.textContent = "Undo PASS";
        uBtn.addEventListener("click", (e) => {
          e.stopPropagation();
          onUnpass(f.frame);
        });
        qBar.appendChild(uBtn);
      } else if (editable && onToggleBatchPass) {
        const pBtn = document.createElement("button");
        pBtn.type = "button";
        pBtn.className = "btn btn-subtle btn-xs";
        pBtn.textContent = isStagedPass ? "Undo PASS" : "PASS";
        pBtn.title = "Toggle staged PASS before batch Enter (Space)";
        pBtn.addEventListener("click", (e) => {
          e.stopPropagation();
          onToggleBatchPass(f.frame);
        });
        qBar.appendChild(pBtn);
      } else if (canPass && onPass) {
        const pBtn = document.createElement("button");
        pBtn.type = "button";
        pBtn.className = "btn btn-subtle btn-xs";
        pBtn.textContent = "PASS";
        pBtn.title = "Skip frame before final export (Space)";
        pBtn.addEventListener("click", (e) => {
          e.stopPropagation();
          onPass(f.frame);
        });
        qBar.appendChild(pBtn);
      }
      if (editable) {
        const qBtn = document.createElement("button");
        qBtn.type = "button";
        qBtn.className = "btn btn-primary btn-xs";
        qBtn.textContent = "Confirm ↵";
        qBtn.addEventListener("click", (e) => {
          e.stopPropagation();
          onConfirm(f.frame);
        });
        qBar.appendChild(qBtn);
      }
      tile.appendChild(qBar);
    }

    tile.addEventListener("click", () => onSelect(f.frame));
    tile.addEventListener("dblclick", () => onOpenLoupe(f.frame));
    gridEl.appendChild(tile);
  }
  return clampedPage;
}

export function stateTone(state) {
  switch (state) {
    case "done":
    case "scanning":
      return "emerald";
    case "queued":
    case "adjusting":
      return "amber";
    case "prescanned":
      return "sky";
    case "failed":
      return "crimson";
    default:
      return "muted";
  }
}

export function shortState(state) {
  switch (state) {
    case "pending": return "Pending";
    case "prescanned": return "Ready";
    case "adjusting": return "Adjusting";
    case "queued": return "Queued";
    case "scanning": return "Scanning";
    case "done": return "Done";
    case "passed": return "PASS";
    case "skipped": return "Skipped";
    case "failed": return "Failed";
    default: return state;
  }
}
