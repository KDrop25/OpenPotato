// Motion that needs JS: view transitions for card add/remove and the mode switch, exit
// animations, and the settings pane cross-fade. Everything else is CSS (style.css).
// Loaded after app.js; uses its globals. With reduced motion every helper just does the change.
"use strict";

const calm = () => matchMedia("(prefers-reduced-motion: reduce)").matches;

// Name each Easy card so a view transition moves, adds and removes it as one piece.
function nameCards() {
  for (const c of $$("#view-easy .ec[data-ch]")) c.style.viewTransitionName = `ec-${c.dataset.ch}`;
}

// Run a DOM update as a view transition; without support (or with reduced motion) just run it.
function morph(update) {
  if (!document.startViewTransition || calm() || document.hidden) return update();
  nameCards();
  document.startViewTransition(() => { update(); nameCards(); });
}

// Fade an element out, then remove it.
function leave(el) {
  if (!el.isConnected || el.dataset.leaving) return;
  if (calm()) return el.remove();
  el.dataset.leaving = "1";
  el.animate([{ opacity: 1, transform: "none" }, { opacity: 0, transform: "translateX(24px)" }],
    { duration: 180, easing: "cubic-bezier(.4, 0, 1, 1)" }).finished.finally(() => el.remove());
}

// Settings: cross-fade the pane when the section changes (renderHotkeys replaces it).
let paneWas = "";
new MutationObserver(() => {
  const p = $("#set-pane"), k = p?.getAttribute("aria-labelledby") ?? "";
  if (p && paneWas && k !== paneWas && !calm())
    p.animate([{ opacity: 0, transform: "translateY(6px)" }, { opacity: 1, transform: "none" }], { duration: 200, easing: "cubic-bezier(.2, .8, .2, 1)" });
  paneWas = k;
}).observe($("#hk-body"), { childList: true });
