// Rotary knob for preset values (tone bands). Loaded after app.js; uses its setPath/pushGraph.
// <div role="slider"> with drag (vertical, Shift = fine), wheel, arrows, PageUp/PageDown,
// Home/End and double-click to reset. Every knob bound to the same path stays in step.
"use strict";

const KNOB_SWEEP = 270; // degrees of travel, centred on top
const KNOB_DRAG = 160; // px of vertical drag for the full range

const knobGet = (path) => path.split(".").reduce((o, k) => o[k], preset);
const knobFrac = (v, min, max) => (v - min) / (max - min);

// Rotation of the pointer and the lit arc (from the centre value to the current one).
function knobStyle(v, min, max, def) {
  const a = knobFrac(v, min, max) * KNOB_SWEEP, c = knobFrac(def, min, max) * KNOB_SWEEP;
  return `--r:${a - KNOB_SWEEP / 2}deg;--a0:${Math.min(a, c)}deg;--a1:${Math.max(a, c)}deg`;
}

// text: visible label; name: full accessible name ("In 1 bass").
function knobHTML({ path, text, name, min = -12, max = 12, step = 0.5, def = 0, unit = "dB", size = "", id }) {
  const v = knobGet(path);
  return `<div class="dial${size ? ` ${size}` : ""}">
    <div class="dial-k" role="slider" tabindex="0" id="${id}" data-knob="${path}" data-min="${min}" data-max="${max}" data-step="${step}" data-def="${def}" data-unit="${unit}"
      aria-label="${esc(name)}" aria-valuemin="${min}" aria-valuemax="${max}" aria-valuenow="${v}" aria-valuetext="${fmt(v, unit)}"
      title="${esc(text)}: drag up or down, Shift for fine steps, double-click to reset" style="${knobStyle(v, min, max, def)}"><i></i></div>
    <span class="dial-l" aria-hidden="true">${esc(text)}</span><output class="dial-v" aria-hidden="true">${fmt(v, unit)}</output>
  </div>`;
}

function setKnob(el, raw) {
  const d = el.dataset, min = +d.min, max = +d.max, step = +d.step;
  const v = Math.min(max, Math.max(min, Math.round(raw / step) * step));
  if (v === knobGet(d.knob)) return;
  setPath(d.knob, v);
  for (const k of $$(`[data-knob="${d.knob}"]`)) {
    k.setAttribute("aria-valuenow", v);
    k.setAttribute("aria-valuetext", fmt(v, d.unit));
    k.setAttribute("style", knobStyle(v, min, max, +d.def));
    const out = k.parentElement.querySelector(".dial-v");
    if (out) out.textContent = fmt(v, d.unit);
  }
  pushGraph();
}

const knobAt = (e) => e.target.closest?.("[data-knob]");

document.addEventListener("pointerdown", (e) => {
  const k = knobAt(e);
  if (!k || e.button !== 0) return;
  e.preventDefault(); // no text selection while dragging
  k.focus();
  k.setPointerCapture(e.pointerId);
  k._drag = { y: e.clientY, v: knobGet(k.dataset.knob) }; // unrounded, so slow drags still add up
});
document.addEventListener("pointermove", (e) => {
  const k = knobAt(e);
  if (!k?._drag || !k.hasPointerCapture(e.pointerId)) return;
  const range = k.dataset.max - k.dataset.min;
  k._drag.v += ((k._drag.y - e.clientY) / KNOB_DRAG) * range * (e.shiftKey ? 0.1 : 1);
  k._drag.y = e.clientY;
  setKnob(k, k._drag.v);
});
document.addEventListener("pointerup", (e) => { const k = knobAt(e); if (k) k._drag = null; });
document.addEventListener("wheel", (e) => {
  const k = knobAt(e);
  if (!k) return;
  e.preventDefault();
  const step = +k.dataset.step * (e.shiftKey ? 1 : 2);
  setKnob(k, knobGet(k.dataset.knob) + (e.deltaY < 0 ? step : -step));
}, { passive: false });
document.addEventListener("keydown", (e) => {
  const k = knobAt(e);
  if (!k) return;
  const d = k.dataset, step = +d.step * (e.shiftKey ? 1 : 2), page = (d.max - d.min) / 8, v = knobGet(d.knob);
  const next = { ArrowUp: v + step, ArrowRight: v + step, ArrowDown: v - step, ArrowLeft: v - step,
    PageUp: v + page, PageDown: v - page, Home: +d.min, End: +d.max }[e.key];
  if (next === undefined) return;
  e.preventDefault();
  setKnob(k, next);
});
document.addEventListener("dblclick", (e) => { const k = knobAt(e); if (k) setKnob(k, +k.dataset.def); });
