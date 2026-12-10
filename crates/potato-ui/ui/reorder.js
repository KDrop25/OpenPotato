// Grab handles: drag an input or output by its handle (mouse, touch or pen) or move it with the keyboard.
// The handle is a button on every card (Easy: [data-ch], Advanced: [data-sel]). Dragging draws a drop
// marker where the card will land and scrolls near the window edges. Keyboard: Alt+Arrow moves at once;
// Space/Enter picks the card up, arrows move it, Space/Enter drops it, Esc puts it back.
// Only the display order changes (order.js); slots, routing and the engine are untouched.
"use strict";
const gripIcon = `<svg class="i" aria-hidden="true"><use href="#i-grip"/></svg>`;
const gripButton = (kind, i, name) =>
  `<button class="icon-btn sm grip" data-grip="${kind}-${i}" aria-pressed="false" aria-keyshortcuts="Alt+ArrowUp Alt+ArrowDown"
    aria-label="Reorder ${esc(name)}. Press Space to pick it up, arrows to move, Space to drop." title="Drag to reorder">${gripIcon}</button>`;

{
  // The cards of one kind as currently drawn, in order, whichever mode is showing.
  const cardsOf = (kind) => $$(`[data-ch^="${kind}-"], [data-sel^="${kind}-"]`).filter((c) => c.offsetParent !== null);
  const slotOf = (card) => +(card.dataset.ch ?? card.dataset.sel).split("-")[1];
  const used = () => document.body.dataset.mode === "easy";
  const live = (() => {
    let el = $("#order-live");
    if (!el) { el = document.createElement("div"); el.id = "order-live"; el.className = "vh"; el.setAttribute("role", "status"); document.body.append(el); }
    return el;
  })();
  const say = (kind, i) => {
    const l = shownSlots(kind, used()), k = l.indexOf(i);
    live.textContent = `${kind === "strip" ? stripLabelFor(i) : busLabelFor(i)} is number ${k + 1} of ${l.length}`;
  };
  const stripLabelFor = (i) => (used() ? stripName(i) : stripLabel(i));
  const busLabelFor = (i) => (used() ? busName(i) : BUS[i]);
  const commit = () => { morph(renderAll); save(); };
  const focusGrip = (kind, i) => requestAnimationFrame(() => $(`[data-grip="${kind}-${i}"]`)?.focus());

  // ----- Pointer drag -----
  let drag = null, raf = 0;
  const clearMarks = () => { for (const c of $$(".drop-before, .drop-after, .dragging")) c.classList.remove("drop-before", "drop-after", "dragging"); };
  function overCard(kind, x, y) {
    for (const c of cardsOf(kind)) {
      const r = c.getBoundingClientRect();
      if (x >= r.left && x <= r.right && y >= r.top && y <= r.bottom) return c;
    }
    return null;
  }
  function mark() {
    for (const c of $$(".drop-before, .drop-after")) c.classList.remove("drop-before", "drop-after");
    const t = overCard(drag.kind, drag.x, drag.y);
    drag.target = t && slotOf(t) !== drag.i ? slotOf(t) : null;
    if (!t || drag.target === null) return;
    const l = shownSlots(drag.kind, used());
    t.classList.add(l.indexOf(drag.i) < l.indexOf(drag.target) ? "drop-after" : "drop-before");
  }
  function scrollNear() {
    if (!drag?.moved) return;
    const edge = 56, step = 14;
    const dy = drag.y < edge ? -step : drag.y > innerHeight - edge ? step : 0;
    const dx = drag.x < edge ? -step : drag.x > innerWidth - edge ? step : 0;
    if (dx || dy) { scrollBy(dx, dy); for (const sc of $$("#strips, #buses, #e-ins, #e-outs")) sc.scrollBy?.(dx, 0); mark(); }
    raf = requestAnimationFrame(scrollNear);
  }
  document.addEventListener("pointerdown", (e) => {
    const g = e.target.closest?.("[data-grip]");
    if (!g || e.button > 0) return;
    const [kind, i] = g.dataset.grip.split("-");
    drag = { kind, i: +i, g, x: e.clientX, y: e.clientY, sx: e.clientX, sy: e.clientY, moved: false, target: null, pid: e.pointerId };
    g.setPointerCapture?.(e.pointerId);
  });
  document.addEventListener("pointermove", (e) => {
    if (!drag || e.pointerId !== drag.pid) return;
    drag.x = e.clientX; drag.y = e.clientY;
    if (!drag.moved && Math.hypot(drag.x - drag.sx, drag.y - drag.sy) > 5) {
      drag.moved = true;
      drag.g.closest("[data-ch], [data-sel]").classList.add("dragging");
      document.body.classList.add("reordering");
      raf = requestAnimationFrame(scrollNear);
    }
    if (drag.moved) { e.preventDefault(); mark(); }
  });
  const end = (e, cancel) => {
    if (!drag || e.pointerId !== drag.pid) return;
    cancelAnimationFrame(raf);
    const d = drag;
    drag = null;
    document.body.classList.remove("reordering");
    clearMarks();
    if (d.moved && !cancel && d.target !== null && moveSlot(d.kind, d.i, d.target)) { commit(); say(d.kind, d.i); }
  };
  document.addEventListener("pointerup", (e) => end(e, false));
  document.addEventListener("pointercancel", (e) => end(e, true));

  // ----- Keyboard -----
  let held = null; // { kind, i, was } while a card is picked up with Space
  const arrows = { ArrowUp: -1, ArrowLeft: -1, ArrowDown: 1, ArrowRight: 1 };
  function step(kind, i, dir) {
    const l = shownSlots(kind, used()), j = l[l.indexOf(i) + dir];
    if (j === undefined || !moveSlot(kind, i, j)) return;
    commit(); say(kind, i); focusGrip(kind, i);
  }
  document.addEventListener("keydown", (e) => {
    const g = e.target.closest?.("[data-grip]");
    if (!g) return;
    const [kind, n] = g.dataset.grip.split("-"), i = +n, dir = arrows[e.key];
    if (e.altKey && dir) { e.preventDefault(); step(kind, i, dir); return; }
    if (e.key === " " || e.key === "Enter") {
      e.preventDefault();
      if (held) { held = null; g.setAttribute("aria-pressed", "false"); live.textContent = "Dropped."; }
      else { held = { kind, i, was: preset.order }; g.setAttribute("aria-pressed", "true"); say(kind, i); }
    } else if (held && dir) { e.preventDefault(); step(kind, i, dir); }
    else if (held && e.key === "Escape") {
      e.preventDefault(); e.stopPropagation();
      preset.order = held.was; held = null; commit(); live.textContent = "Move cancelled."; focusGrip(kind, i);
    }
  });
  document.addEventListener("focusout", (e) => {
    if (held && e.target.closest?.("[data-grip]") && !e.relatedTarget?.closest?.("[data-grip]")) {
      // Leaving the handle drops the card where it is.
      requestAnimationFrame(() => { if (!document.activeElement?.closest?.("[data-grip]")) held = null; });
    }
  });
}
