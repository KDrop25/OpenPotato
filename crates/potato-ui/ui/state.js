// Transient view state that should survive closing and recreating the WebView.
// Persistent mixer, mode, tab and theme state already live in their own store keys.
"use strict";

const UI_STATE_KEY = "op.uiState";
const UI_SCROLLERS = ["strips", "buses", "e-ins", "e-outs", "matrix"];

function saveUiState() {
  const scroll = {};
  for (const id of UI_SCROLLERS) {
    const el = document.getElementById(id);
    if (el) scroll[id] = [el.scrollLeft, el.scrollTop];
  }
  localStorage.setItem(UI_STATE_KEY, JSON.stringify({ y: window.scrollY, scroll }));
}

function restoreUiState() {
  let state;
  try { state = JSON.parse(localStorage.getItem(UI_STATE_KEY)); } catch { return; }
  if (!state || typeof state !== "object") return;
  requestAnimationFrame(() => {
    window.scrollTo(0, Number.isFinite(state.y) ? state.y : 0);
    for (const id of UI_SCROLLERS) {
      const el = document.getElementById(id), pos = state.scroll?.[id];
      if (el && Array.isArray(pos)) {
        el.scrollLeft = Number.isFinite(pos[0]) ? pos[0] : 0;
        el.scrollTop = Number.isFinite(pos[1]) ? pos[1] : 0;
      }
    }
  });
}

window.addEventListener("beforeunload", saveUiState);
