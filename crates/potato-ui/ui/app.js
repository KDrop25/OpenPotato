// OpenPotato UI. Plain JS, no build step. All audio state lives in the Rust engine;
// this file keeps a copy of the preset, renders it, and sends changes back.
"use strict";
const { invoke } = window.__TAURI__.core;

const BUS = ["A1", "A2", "A3", "A4", "A5", "B1", "B2", "B3"];
const HW = 5; // In 1-5 and A1-A5 are hardware; In 6-8 and B1-B3 virtual
const VIEWS = ["mixer", "routing", "network", "presets"];
const FORMATS = ["int16", "int24", "int32", "float32", "float64"];
const FMIN = -600; // fader units are 0.1 dB; the bottom stop is silence
const FMAX = 120; // +12 dB (engine gain ~3.98); the bus output is hard-clipped to ±1

const $ = (s, r = document) => r.querySelector(s);
const $$ = (s, r = document) => [...r.querySelectorAll(s)];
const esc = (s) => String(s ?? "").replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);
const icon = (n) => `<svg class="i" aria-hidden="true"><use href="#i-${n}"/></svg>`;
const store = {
  get(k, d) { try { return JSON.parse(localStorage.getItem(k)) ?? d; } catch { return d; } },
  set(k, v) { localStorage.setItem(k, JSON.stringify(v)); },
};

let preset; // the session, as the engine's Preset JSON
let devices = { inputs: [], outputs: [] };
let running = false;
let sel = { kind: "strip", i: 0 }; // target of M / S / E shortcuts

// ---------- Small helpers ----------
const toFader = (g) => (g <= 0 ? FMIN : Math.max(FMIN, Math.min(FMAX, Math.round(200 * Math.log10(g)))));
const toGain = (v) => (v <= FMIN ? 0 : 10 ** (v / 200));
const boost = (g) => (g > 1.0001 ? " boost" : ""); // above 0 dB: amplifying
function dbText(g) {
  if (g <= 0) return "−∞";
  const d = Math.round(200 * Math.log10(g)) / 10;
  return (d > 0 ? "+" : d < 0 ? "−" : "") + Math.abs(d).toFixed(1);
}
// Full device name: the part in brackets is what tells "Speakers (A)" from "Speakers (B)".
const devName = (n) => n || "";
const isVirtualDev = (n) => /cable|virtual|voicemeeter|blackhole|loopback/i.test(n);
const stripLabel = (i) => `In ${i + 1}`;
// The user's colour for a card (only "#rrggbb" is ever put into a style).
const COLORS = ["#e5484d", "#f76b15", "#ffc53d", "#46a758", "#12a594", "#0090ff", "#8e4ec6", "#d6409f"];
const tagColor = (kind, i) => { const c = (kind === "strip" ? preset.strip_meta : preset.bus_meta)[i]?.color ?? ""; return /^#[0-9a-f]{6}$/i.test(c) ? c : ""; };
const tagStyle = (kind, i) => (tagColor(kind, i) ? ` style="--tag:${tagColor(kind, i)}"` : "");
const tagName = (kind, i) => (kind === "strip" ? preset.strip_meta : preset.bus_meta)[i]?.name ?? "";
// No device, or one that isn't plugged in: the channel is silent (greyed out).
const offDev = (kind, i) => {
  const dev = (kind === "strip" ? preset.inputs : preset.outputs)[i], list = kind === "strip" ? devices.inputs : devices.outputs;
  return dev ? list.length > 0 && !list.includes(dev) : (kind === "strip" ? stripKind(i) : busKind(i)) === "device";
};
const label = (kind, i) => (kind === "strip" ? stripLabel(i) : BUS[i]);
const netIn = (i) => preset.vban_in.find((v) => v.strip === i);
const netOut = (b) => preset.vban_out.filter((v) => v.bus === b && v.strip == null); // strip sets: that input is sent instead

function opts(list, selected, none) {
  const missing = selected && !list.includes(selected) ? [selected] : [];
  return `<option value="">${none}</option>` +
    missing.map((n) => `<option value="${esc(n)}" selected>${esc(n)} (not connected)</option>`).join("") +
    list.map((n) => `<option value="${esc(n)}"${n === selected ? " selected" : ""}>${esc(n)}</option>`).join("");
}

// Everything outside an open modal dialog is inert, so toast buttons (Undo) live in the top one.
function homeToasts() {
  const box = $("#toasts"), host = [...document.querySelectorAll("dialog[open]")].pop() ?? document.body;
  if (box.parentElement !== host) { const on = box.matches(":popover-open"); host.append(box); if (on) box.showPopover(); }
  return box;
}
document.addEventListener("close", () => setTimeout(homeToasts), true);

function toast(msg, { kind = "", action, onAction, ms = 5000 } = {}) {
  const t = document.createElement("div");
  t.className = `toast ${kind}`;
  t.setAttribute("role", kind === "err" ? "alert" : "status");
  t.innerHTML = `<span>${esc(msg)}</span>${action ? `<button class="btn sm">${esc(action)}</button>` : ""}`;
  const done = () => leave(t); // motion.js
  if (action) $("button", t).addEventListener("click", () => { onAction(); done(); });
  const box = homeToasts();
  box.append(t);
  box.hidePopover(); // re-show to stay above any modal dialog (top layer: last shown is on top)
  box.showPopover();
  setTimeout(done, kind === "err" ? Math.max(ms, 8000) : ms);
}

let saveTimer;
function flushSave() {
  clearTimeout(saveTimer);
  if (!preset) return;
  store.set("op.session", preset);
  return invoke("sync_session", { preset }).catch(() => {});
}
function save() {
  clearTimeout(saveTimer);
  saveTimer = setTimeout(flushSave, 300);
}
window.addEventListener("beforeunload", flushSave);

// Live graph updates: at most one call in flight; the latest state wins.
let pushing = false, pushAgain = false;
async function pushGraph() {
  save();
  syncLimitBadges();
  syncEqPresets();
  if (pushing) { pushAgain = true; return; }
  pushing = true;
  try { await invoke("set_graph", { graph: preset.graph }); }
  catch (e) { toast(`Could not update the mix: ${e}`, { kind: "err" }); }
  pushing = false;
  if (pushAgain) { pushAgain = false; pushGraph(); }
}

// ---------- Engine ----------
function setState(state, text) {
  $("#state").dataset.state = state;
  $("#state-text").textContent = text;
  const go = $("#go");
  go.setAttribute("aria-pressed", String(running));
  go.innerHTML = running ? `${icon("stop")}<span>Stop</span>` : `${icon("play")}<span>Start</span>`;
  syncPower(); // easy.js
}

async function start() {
  setState("starting", "Starting…");
  try {
    const warnings = await invoke("start", { preset });
    running = true;
    const st = await invoke("status");
    setState("running", `Running · ${st.rate / 1000} kHz`);
    // Skipped devices: the session runs without them. Repeat the toast only when it changes.
    const w = (warnings ?? []).join(" ");
    if (w && w !== lastWarn) toast(w, { kind: "err", ms: 12000 });
    lastWarn = w;
    renderNetwork();
  } catch (e) {
    running = false;
    setState("error", "Not running");
    toast(`Couldn't start audio: ${e}`, { kind: "err" });
  }
}

async function stop() {
  try { await invoke("stop"); } catch (e) { toast(`Couldn't stop: ${e}`, { kind: "err" }); }
  running = false;
  setState("stopped", "Stopped");
  renderNetwork();
}

const toggleEngine = () => (running ? stop() : start());
async function restartIfRunning() { save(); if (running) await start(); }
let lastWarn = "";

// Like a mixing desk's "restart audio engine": list devices again and reopen everything.
async function restartEngine() {
  const spin = $$("[data-restart]");
  spin.forEach((b) => b.classList.add("busy"));
  try { await restartNow(); } finally { spin.forEach((b) => b.classList.remove("busy")); }
}
async function restartNow() {
  try { devices = await invoke("devices"); } catch { /* keep the old list */ }
  lastWarn = ""; // show what is still skipped
  renderAll();
  if (!running) return toast("Device list refreshed. Turn audio on to start.");
  await start();
  if (running) toast("Audio engine restarted");
}
document.addEventListener("click", (e) => { if (e.target.closest("[data-restart]")) restartEngine(); });

// ---------- Mixer view ----------
// Each input and output is a column card; cards are grouped hardware / virtual. Details
// (tone, sound shaping, dynamics, EQ) live in the side panel opened with the sliders button or E.
const BANDS = ["bass", "mid", "treble"];
const toneBase = (kind, i) => `graph.${kind === "strip" ? "strips" : "buses"}.${i}.tone`;
const cap = (s) => s[0].toUpperCase() + s.slice(1);
const chOf = (kind, i) => (kind === "strip" ? preset.graph.strips : preset.graph.buses)[i];

function scaleHTML() {
  const at = (db) => ((db + 60) / 63) * 100;
  return [0, -12, -24, -48].map((d) => `<span style="bottom:${at(d)}%">${d}</span>`).join("");
}

// Bass / mid / treble knobs (knob.js); `pre` keeps ids unique per place they appear.
const toneKnobs = (kind, i, pre, size = "", who = label(kind, i)) => BANDS.map((b) => knobHTML({
  path: `${toneBase(kind, i)}.${b}`, text: cap(b), name: `${who} ${b}`, size, id: `${pre}-${kind}-${i}-${b}`,
})).join("");
const miniToneHTML = (kind, i) => `<div class="tone" role="group" aria-label="${label(kind, i)} tone">${toneKnobs(kind, i, "tn", "sm")}</div>`;

function fxButton(kind, i, active) {
  const name = label(kind, i);
  const what = kind === "strip" ? "tone, sound shaping, gate and compressor" : "tone, EQ, limiter, noise gate and hiss filter";
  return `<span class="ch-tools"><button class="icon-btn sm${active ? " active" : ""}" id="fxb-${kind}-${i}" data-fx="${kind}-${i}" aria-label="${name} details: ${what}" title="Details: ${what} (E)">${icon("sliders")}</button>` +
    gripButton(kind, i, name) +
    `<button class="icon-btn sm" data-copyset="${kind}-${i}" aria-label="Copy settings from ${name}" title="Copy these settings to other inputs or outputs">${icon("copy")}</button></span>`;
}

function stripHTML(s, i) {
  const name = stripLabel(i);
  const shaped = Object.keys(PADS).filter((k) => padOn(s, k)).map((k) => PADS[k].label);
  const src = `<label class="vh" for="dev-in-${i}">Source for ${name}</label>
    <select id="dev-in-${i}" class="dev${stripUsed(i) ? "" : " none"}" data-in="${i}" title="${esc(stripUsed(i) ? `${stripName(i)}${preset.inputs[i] ? ` (${preset.inputs[i]})` : ""}` : "No input")}">${stripSelectHTML(i)}</select>
    ${preset.inputs[i] ? `<small class="dev-full">${esc(preset.inputs[i])}</small>` : ""}`;
  return `<article class="ch strip${tagColor("strip", i) ? " tagged" : ""}" data-sel="strip-${i}"${offDev("strip", i) ? " data-off" : ""} aria-labelledby="sn${i}"${tagStyle("strip", i)}>
    <div class="ch-head">
      <h3 id="sn${i}">${name}${tagName("strip", i) ? `<small class="ch-tag">${esc(tagName("strip", i))}</small>` : ""}</h3>${kindBadge("strip", i)}
      ${shaped.length ? `<span class="shape-dot" title="Sound shaping on: ${shaped.join(", ")}"><span class="vh">Sound shaping on: ${shaped.join(", ")}</span></span>` : ""}
      ${fxButton("strip", i, s.gate.enabled || s.comp.enabled)}
    </div>
    ${src}
    <div class="channel">
      <input class="fader v" type="range" min="${FMIN}" max="${FMAX}" step="5" value="${toFader(s.gain)}" data-gain="strip-${i}" aria-label="${name} volume" aria-valuetext="${dbText(s.gain)} dB" title="Volume (double-click for 0 dB)">
      <div class="scale" aria-hidden="true">${scaleHTML()}</div>
      <div class="meter-col">
        <button class="clip" id="cs${i}" aria-label="${name} clip light; click to reset" title="Lights when the input clips; click to reset"></button>
        <div class="meter" aria-hidden="true"><i class="cover" id="ms${i}"></i><i class="hold" id="hs${i}"></i></div>
      </div>
    </div>
    <output class="db${boost(s.gain)}" id="gs${i}" data-db="strip-${i}">${dbText(s.gain)} dB</output>
    <div class="ms">
      <button class="tog mute" data-mute="strip-${i}" aria-pressed="${s.mute}" title="Mute (M)">M</button>
      <button class="tog solo" data-solo="${i}" aria-pressed="${s.solo}" title="Solo: hear only soloed inputs (S)">S</button>
    </div>
    ${miniToneHTML("strip", i)}
    <div class="routes" role="group" aria-label="${name} plays on">
      ${BUS.map((b, k) => `<button class="tog" data-rt="${i}-${k}" aria-pressed="${s.routes[k]}" title="Send ${name} to ${b}${preset.outputs[k] ? ` (${esc(devName(preset.outputs[k]))})` : ""}">${b}</button>`).join("")}
    </div>
  </article>`;
}

function busHTML(b, i) {
  const nets = netOut(i);
  return `<article class="ch bus${tagColor("bus", i) ? " tagged" : ""}" data-sel="bus-${i}"${offDev("bus", i) ? " data-off" : ""} aria-labelledby="bn${i}"${tagStyle("bus", i)}>
    <div class="ch-head"><h3 id="bn${i}">${BUS[i]}${tagName("bus", i) ? `<small class="ch-tag">${esc(tagName("bus", i))}</small>` : ""}</h3>${kindBadge("bus", i)}
      ${nets.length ? `<span class="net-tag" title="Also sent over the network to ${esc(nets.map((n) => n.to).join(", "))}">${icon("network")}VBAN</span>` : ""}
      ${fxButton("bus", i, b.eq.enabled || b.limiter.enabled || b.gate.enabled || b.hiss.enabled)}</div>
    <label class="vh" for="dev-out-${i}">Output device for ${BUS[i]}</label>
    <select id="dev-out-${i}" class="dev${preset.outputs[i] ? "" : " none"}" data-out="${i}" title="${esc(busUsed(i) ? busName(i) : "No output device")}">${busSelectHTML(i)}</select>
    ${preset.outputs[i] ? `<small class="dev-full">${esc(preset.outputs[i])}</small>` : ""}
    <div class="channel">
      <input class="fader v" type="range" min="${FMIN}" max="${FMAX}" step="5" value="${toFader(b.gain)}" data-gain="bus-${i}" aria-label="${BUS[i]} volume" aria-valuetext="${dbText(b.gain)} dB" title="Volume (double-click for 0 dB)">
      <div class="scale" aria-hidden="true">${scaleHTML()}</div>
      <div class="meter-col"><span></span><div class="meter" aria-hidden="true"><i class="cover" id="mb${i}"></i><i class="hold" id="hb${i}"></i></div></div>
    </div>
    <output class="db${boost(b.gain)}" id="gb${i}" data-db="bus-${i}">${dbText(b.gain)} dB</output>${limBadge(i)}
    <button class="tog mute" data-mute="bus-${i}" aria-pressed="${b.mute}" title="Mute (M)">M</button>
    ${miniToneHTML("bus", i)}
  </article>`;
}

// ---------- Display order (inputs and outputs; slots, routing and the engine ignore it; math in order.js) ----------
const slotOrder = (kind) => orderList(preset.order, kind);
const customOrder = (kind) => orderIsCustom(preset.order, kind);
const usedOf = (kind) => (kind === "strip" ? stripUsed : busUsed);
// Slots shown (all, or only those in use) in display order.
const shownSlots = (kind, usedOnly) => orderShown(preset.order, kind, usedOnly ? usedOf(kind) : null);
function canMove(kind, i, dir, usedOnly) {
  const l = shownSlots(kind, usedOnly), k = l.indexOf(i);
  return k >= 0 && k + dir >= 0 && k + dir < l.length;
}
// Put slot i where slot j is (the others shift): the one move behind dragging and the keyboard.
function moveSlot(kind, i, j) {
  const next = orderMove(preset.order, kind, i, j);
  if (next === preset.order) return false;
  preset.order = next;
  return true;
}
const moveToEnd = (kind, i) => { preset.order = orderToEnd(preset.order, kind, i); };

const groupHTML = (title, sub, cards) => `<section class="group" style="--n:${cards.length}">
  <h3 class="group-title">${title} <small>${sub}</small></h3><div class="cols">${cards.join("")}</div></section>`;

function renderMixer() {
  const S = preset.graph.strips.map(stripHTML), B = preset.graph.buses.map(busHTML);
  // In the usual order, hardware and virtual slots get their own headings. Once rearranged they share one row.
  const lay = (kind, all, hw, virt) => customOrder(kind)
    ? groupHTML("Your order", "Drag a card by its handle ⠿, or focus it and press Alt+arrow", slotOrder(kind).map((n) => all[n]))
    : groupHTML("Hardware", hw, all.slice(0, HW)) + groupHTML("Virtual", virt, all.slice(HW));
  $("#strips").innerHTML = lay("strip", S, "In 1–5 · microphones and line-ins", "In 6–8 · apps through virtual cables");
  $("#buses").innerHTML = lay("bus", B, "A1–A5 · speakers and headphones", "B1–B3 · for calls and recording apps");
  markSel();
}

// ---------- Routing view ----------
function renderMatrix() {
  const g = preset.graph;
  $("#matrix").innerHTML = `<table class="matrix">
    <caption class="vh">Routing: inputs are rows, outputs are columns</caption>
    <thead><tr><td></td>${BUS.map((b, k) => `<th scope="col">${b}<small title="${esc(preset.outputs[k] || "")}">${esc(busUsed(k) ? busName(k) : "—")}</small></th>`).join("")}</tr></thead>
    <tbody>${g.strips.map((s, i) => {
      const src = stripUsed(i) ? stripName(i) : "No input";
      return `<tr id="row${i}"><th scope="row">${stripLabel(i)}<small>${esc(src)}</small></th>${BUS.map((b, k) =>
        `<td><button class="cell" data-rt="${i}-${k}" aria-pressed="${s.routes[k]}" aria-label="${stripLabel(i)} to ${b}" title="${stripLabel(i)} → ${b}"></button></td>`).join("")}</tr>`;
    }).join("")}</tbody></table>`;
  syncRoutesHint();
}
const syncRoutesHint = () => ($("#no-routes").hidden = preset.graph.strips.some((s) => s.routes.includes(true)));

function moveInMatrix(e) {
  const d = { ArrowUp: [-1, 0], ArrowDown: [1, 0], ArrowLeft: [0, -1], ArrowRight: [0, 1] }[e.key];
  if (!d || !e.target.classList.contains("cell")) return;
  const [i, k] = e.target.dataset.rt.split("-").map(Number);
  const next = $(`.cell[data-rt="${Math.min(7, Math.max(0, i + d[0]))}-${Math.min(7, Math.max(0, k + d[1]))}"]`);
  e.preventDefault();
  next.focus();
}

// ---------- Network view ----------
const stripChoices = (cur) => preset.graph.strips.map((_, i) => {
  const taken = preset.inputs[i] ? " (has a device)" : "";
  return `<option value="${i}"${i === cur ? " selected" : ""}>${stripLabel(i)}${taken}</option>`;
}).join("");
const busChoices = (cur) => BUS.map((b, i) => `<option value="${i}"${i === cur ? " selected" : ""}>${b}</option>`).join("");
const fieldHTML = (id, text, control, err = "") => `<div class="field"><label for="${id}">${text}</label>${control}${err ? `<span class="err" id="${id}-err">${esc(err)}</span>` : ""}</div>`;

function inIssue(v, k) {
  if (preset.inputs[v.strip]) return `${stripLabel(v.strip)} already has a device. Pick an empty input.`;
  if (preset.vban_in.some((o, j) => j !== k && o.strip === v.strip)) return `Another stream already feeds ${stripLabel(v.strip)}.`;
  if (v.from && !/^[0-9a-f.:]+$/i.test(v.from)) return "Sender must be an IP address, or empty for any.";
  return "";
}
const outIssue = (v) => (/^(\d{1,3}(\.\d{1,3}){3}|\[[0-9a-f:]+\]):\d{1,5}$/i.test(v.to) ? "" : "Use ip:port, for example 192.168.1.20:6980.");

// An automatic listener: not one stream but a rule, "every stream on this port gets its own input".
function autoInHTML(v, k) {
  const id = (f) => `ni${k}-${f}`;
  return `<article class="stream" aria-labelledby="${id("t")}">
    <div class="stream-head"><h4 id="${id("t")}">Every stream${v.from ? ` from ${esc(v.from)}` : ""} → its own input</h4>
      <button class="icon-btn sm" data-del="in-${k}" aria-label="Stop listening on port ${v.port}" title="Remove">${icon("trash")}</button></div>
    <p class="muted">Each new stream (Spotify, desktop audio…) takes a free input and is remembered by name. Inputs it created are listed below.</p>
    <div class="fields">
      ${fieldHTML(id("port"), "Listen on port", `<input class="input mono" id="${id("port")}" type="number" min="1" max="65535" value="${v.port}" data-ni="${k}.port">`)}
      ${fieldHTML(id("from"), "Sender IP", `<input class="input mono" id="${id("from")}" placeholder="Any sender" value="${esc(v.from)}" data-ni="${k}.from">`)}
      ${fieldHTML(id("jit"), "Jitter buffer (ms)", `<input class="input mono" id="${id("jit")}" type="number" min="0" max="200" value="${v.jitter_ms}" data-ni="${k}.jitter_ms" title="Audio held back to ride out network hiccups">`)}
    </div>
  </article>`;
}

function addAuto(fields = {}) {
  const v = { strip: 8, port: 6980, name: "", from: "", jitter_ms: 60, enabled: true, auto: true, ...fields };
  if (preset.vban_in.some((o) => o.auto && o.port === v.port && o.from === v.from)) return toast("Already listening there.");
  preset.vban_in.push(v);
  renderAll();
  restartIfRunning();
}

function streamInHTML(v, k) {
  if (v.auto) return autoInHTML(v, k);
  const issue = inIssue(v, k);
  const id = (f) => `ni${k}-${f}`;
  return `<article class="stream" aria-labelledby="${id("t")}">
    <div class="stream-head"><h4 id="${id("t")}">${esc(v.name || "Any stream")} → ${stripLabel(v.strip)}</h4><span class="pill" id="ns-in-${k}" data-s="waiting">${v.enabled === false ? "Turned off" : running ? "Waiting" : "Stopped"}</span>
      <button class="icon-btn sm" data-del="in-${k}" aria-label="Remove incoming stream ${esc(v.name)}" title="Remove">${icon("trash")}</button></div>
    <div class="fields">
      ${fieldHTML(id("strip"), "Plays on", `<select class="input" id="${id("strip")}" data-ni="${k}.strip">${stripChoices(v.strip)}</select>`)}
      ${fieldHTML(id("port"), "Listen on port", `<input class="input mono" id="${id("port")}" type="number" min="1" max="65535" value="${v.port}" data-ni="${k}.port">`)}
      ${fieldHTML(id("name"), "Stream name", `<input class="input" id="${id("name")}" maxlength="16" placeholder="Any stream" value="${esc(v.name)}" data-ni="${k}.name">`)}
      ${fieldHTML(id("from"), "Sender IP", `<input class="input mono" id="${id("from")}" placeholder="Any sender" value="${esc(v.from)}" data-ni="${k}.from">`)}
      ${fieldHTML(id("jit"), "Jitter buffer (ms)", `<input class="input mono" id="${id("jit")}" type="number" min="0" max="200" value="${v.jitter_ms}" data-ni="${k}.jitter_ms" title="Audio held back to ride out network hiccups">`)}
    </div>
    ${issue ? `<p class="field"><span class="err" role="alert">${esc(issue)}</span></p>` : ""}
    <div class="stats" id="nx-in-${k}" aria-live="off"></div>
  </article>`;
}

function streamOutHTML(v, k) {
  const issue = outIssue(v);
  const id = (f) => `no${k}-${f}`;
  return `<article class="stream" aria-labelledby="${id("t")}">
    <div class="stream-head"><h4 id="${id("t")}">${v.strip != null ? stripLabel(v.strip) : BUS[v.bus]} → ${esc(v.name)} @ ${esc(v.to)}</h4><span class="pill" id="ns-out-${k}" data-s="waiting">${v.enabled === false ? "Turned off" : running ? "Waiting" : "Stopped"}</span>
      <button class="icon-btn sm" data-del="out-${k}" aria-label="Remove outgoing stream ${esc(v.name)}" title="Remove">${icon("trash")}</button></div>
    <div class="fields">
      ${v.strip != null
        ? fieldHTML(id("strip"), "Sends input", `<select class="input" id="${id("strip")}" data-no="${k}.strip">${preset.graph.strips.map((_, i) => `<option value="${i}"${i === v.strip ? " selected" : ""}>${stripLabel(i)}</option>`).join("")}</select>`)
        : fieldHTML(id("bus"), "Sends output", `<select class="input" id="${id("bus")}" data-no="${k}.bus">${busChoices(v.bus)}</select>`)}
      ${fieldHTML(id("to"), "Destination", `<input class="input mono" id="${id("to")}" placeholder="192.168.1.20:6980" value="${esc(v.to)}" data-no="${k}.to" aria-invalid="${!!issue}"${issue ? ` aria-describedby="${id("to")}-err"` : ""}>`, issue)}
      ${fieldHTML(id("name"), "Stream name", `<input class="input" id="${id("name")}" maxlength="16" value="${esc(v.name)}" data-no="${k}.name">`)}
      ${fieldHTML(id("fmt"), "Format", `<select class="input" id="${id("fmt")}" data-no="${k}.format" title="int16 uses half the bandwidth; float32 is lossless">${FORMATS.map((f) => `<option${f === v.format ? " selected" : ""}>${f}</option>`).join("")}</select>`)}
      ${fieldHTML(id("ch"), "Channels", `<select class="input" id="${id("ch")}" data-no="${k}.channels" title="The output is mono and is copied to each channel">${[1, 2, 4, 6, 8].map((c) => `<option value="${c}"${c === v.channels ? " selected" : ""}>${c === 1 ? "1 (mono)" : c === 2 ? "2 (stereo)" : c}</option>`).join("")}</select>`)}
    </div>
    <div class="stats" id="nx-out-${k}" aria-live="off"></div>
  </article>`;
}

function renderNetwork() {
  $("#net-in").innerHTML = preset.vban_in.length ? preset.vban_in.map(streamInHTML).join("") :
    `<div class="empty"><strong>No incoming streams</strong><span>Receive audio another computer sends you. Use <em>Find incoming streams</em> to see what is arriving, or add one by hand.</span></div>`;
  $("#net-out").innerHTML = preset.vban_out.length ? preset.vban_out.map(streamOutHTML).join("") :
    `<div class="empty"><strong>No outgoing streams</strong><span>Send any output (A1–B3) to another computer running OpenPotato or another VBAN app.</span></div>`;
  const n = preset.vban_in.length + preset.vban_out.length;
  $("#net-count").hidden = !n;
  $("#net-count").textContent = n;
  renderBind(); // settings.js
}

// A stream's name (16 printable bytes) is what the receiving PC tells sources apart by, so each
// outgoing stream gets its own: the source's name, with " 2", " 3"... when ours repeat.
function uniqueStreamName(label, taken) {
  const base = (label || "").replace(/[^ -~]/g, "").trim().slice(0, 16) || "OpenPotato";
  let n = base, k = 2;
  while (taken.has(n)) { const sfx = ` ${k++}`; n = base.slice(0, 16 - sfx.length) + sfx; }
  return n;
}
const outNames = () => new Set(preset.vban_out.map((v) => v.name));

const freeStrip = () => [5, 6, 7, 0, 1, 2, 3, 4].find((i) => !preset.inputs[i] && !netIn(i)) ?? 7;

function addIn(fields = {}) {
  preset.vban_in.push({ strip: freeStrip(), port: 6980, name: "", from: "", jitter_ms: 60, enabled: true, ...fields });
  renderAll();
  restartIfRunning();
  $(`#ni${preset.vban_in.length - 1}-name`)?.focus();
}

let lastNet = new Map(); // "in-0" -> [bytes, time], for bitrate
function drawNet(stats) {
  const now = performance.now();
  for (const n of stats) {
    // Streams an automatic listener took are saved as named entries; show them on that row.
    const k = n.auto ? preset.vban_in.findIndex((v) => !v.auto && v.strip === n.strip) : n.index;
    const key = `${n.dir}-${k}`;
    const pill = $(`#ns-${key}`);
    if (!pill) continue;
    const text = { waiting: "Waiting for audio", live: "Live", timeout: "No audio (timed out)", rate: `Wrong sample rate (${n.rate} Hz)`, error: "Send failed" }[n.state] ?? n.state;
    pill.dataset.s = n.state;
    pill.textContent = text;
    const [b0, t0] = lastNet.get(key) ?? [n.bytes, now];
    const kbps = now > t0 ? ((n.bytes - b0) * 8) / (now - t0) : 0;
    lastNet.set(key, [n.bytes, now]);
    const f = levelFrac(n.peak);
    $(`#nx-${key}`).innerHTML =
      `<div class="hmeter" aria-hidden="true"><i class="cover" style="transform:scaleX(${1 - f})"></i></div>` +
      `<span>${kbps >= 1000 ? (kbps / 1000).toFixed(2) + " Mb/s" : kbps.toFixed(0) + " kb/s"}</span>` +
      `<span>${n.packets} pkts</span><span>${n.lost} lost</span>` +
      (n.dir === "in" ? `<span>${n.late} late</span><span>jitter ${n.jitter_ms.toFixed(2)} ms</span><span>buffer ${n.buffer_ms.toFixed(0)} ms</span><span title="Jitter buffer in force: it grows after a stall and shrinks back when calm">target ${n.target_ms.toFixed(0)} ms</span>` : "") +
      (n.peer && n.dir === "in" ? `<span title="Sender">from ${esc(n.peer)}</span>` : "") +
      (n.dir === "in" && n.channels ? `<span>${n.channels} ch ${n.format}</span>` : "") +
      (n.error && n.state === "error" ? `<span class="err">${esc(n.error)}</span>` : "");
  }
}

function drawHeard(list, note) {
  const box = $("#heard");
  if (!list.length) { box.innerHTML = `<p class="muted">${esc(note ?? "Nothing heard yet.")}</p>`; return; }
  box.innerHTML = list.map((h, j) => {
    const used = preset.vban_in.some((v) => v.port === h.port && (v.name === h.name || !v.name));
    return `<div class="heard-item"><div><strong>${esc(h.name || "(unnamed)")}</strong><br><span class="mono muted">${esc(h.from)} → :${h.port} · ${h.rate / 1000} kHz · ${h.channels} ch ${h.format}</span></div>
      ${used ? `<span class="muted">Added</span>` : `<button class="btn sm" data-heard="${j}">${icon("plus")}<span>Add</span></button>`}</div>`;
  }).join("");
  box._list = list;
}

// ---------- Presets view ----------
function renderPresets() {
  const saved = store.get("op.presets", {});
  const names = Object.keys(saved).sort((a, b) => saved[b].at - saved[a].at);
  $("#preset-list").innerHTML = names.length ? names.map((n) => {
    const p = saved[n].preset;
    const devs = [...(p.inputs ?? []), ...(p.outputs ?? [])].filter(Boolean).length; // imported presets may be partial
    const nets = (p.vban_in?.length ?? 0) + (p.vban_out?.length ?? 0);
    return `<div class="preset"><div class="meta"><strong>${esc(n)}</strong><small>${devs} device${devs === 1 ? "" : "s"} · ${nets} network stream${nets === 1 ? "" : "s"} · saved ${new Date(saved[n].at).toLocaleString()}</small></div>
      <div class="row"><button class="btn sm primary" data-load="${esc(n)}">Load</button><button class="btn sm" data-overwrite="${esc(n)}">Update</button>
      <button class="icon-btn sm" data-delete="${esc(n)}" aria-label="Delete preset ${esc(n)}" title="Delete">${icon("trash")}</button></div></div>`;
  }).join("") : `<div class="empty"><strong>No saved presets yet</strong><span>Save one setup for streaming, another for calls, and switch between them here.</span></div>`;
}

async function loadPreset(p, what) {
  try {
    preset = withDefaults(await invoke("normalize", { preset: p }));
  } catch (e) {
    toast(`That preset could not be read: ${e}`, { kind: "err" });
    return false;
  }
  renderAll();
  await pushGraph();
  await restartIfRunning();
  toast(what);
  return true;
}

// The config (saved preset) the current setup came from; null = not saved.
const activeConfig = () => { const n = store.get("op.active", null); return n && n in store.get("op.presets", {}) ? n : null; };
function setActiveConfig(n) { store.set("op.active", n); }

function savePreset(name, source) {
  const saved = store.get("op.presets", {});
  saved[name] = { at: Date.now(), preset: structuredClone(preset), source: source ?? saved[name]?.source ?? "saved" };
  store.set("op.presets", saved);
  renderPresets();
}

function confirmDialog(title, text, yes) {
  $("#confirm-title").textContent = title;
  $("#confirm-text").textContent = text;
  $("#confirm-yes").textContent = yes;
  return new Promise((resolve) => {
    const d = $("#confirm");
    d.addEventListener("close", () => resolve(d.returnValue === "yes"), { once: true });
    openDialog(d);
  });
}

// ---------- Channel detail panel (tone, sound shaping, dynamics, EQ) ----------
function slider(path, text, min, max, step, val, unit, log = false, pre = "fx") {
  const id = `${pre}-` + path.replace(/\./g, "-");
  const v = log ? Math.round((1000 * Math.log(val / 20)) / Math.log(1000)) : val;
  return `<div class="slider"><label for="${id}">${text}</label><output id="${id}-o" for="${id}">${fmt(val, unit)}</output>
    <input type="range" id="${id}" min="${log ? 0 : min}" max="${log ? 1000 : max}" step="${log ? 1 : step}" value="${v}" data-path="${path}" data-unit="${unit}"${log ? " data-log" : ""}></div>`;
}
function fmt(v, unit) {
  if (unit === "Hz") return v >= 1000 ? `${(v / 1000).toFixed(v >= 10000 ? 1 : 2)} kHz` : `${Math.round(v)} Hz`;
  if (unit === ":1") return `${(+v).toFixed(1)}:1`;
  if (unit === "Q") return (+v).toFixed(2);
  return `${+(+v).toFixed(1)} ${unit}`;
}
const sw = (path, text, on) => `<label class="switch"><span>${text}</span><input type="checkbox" role="switch" data-path="${path}"${on ? " checked" : ""}></label>`;

// XY pads on input strips. All values -1..1. `down` is the y value at the bottom edge.
const PADS = {
  color: { label: "Color", x: ["Dark", "Bright"], y: ["Thin", "Warm"], def: { x: 0, y: 0 }, down: -1,
    hint: "Left makes the sound darker, right brighter. Up adds warm body, down thins it out." },
  modulation: { label: "Modulation", x: ["Slow", "Fast"], y: ["Off", "Deep"], def: { x: 0, y: -1 }, down: -1,
    hint: "The bottom edge is off. Move up for a deeper chorus; left and right set its speed." },
  position: { label: "Position", x: ["Left", "Right"], y: ["Front", "Back"], def: { x: 0, y: 0 }, down: 1,
    hint: "Left and right pan the sound. Front and back are only heard on 5.1 or 7.1 surround outputs; on stereo only left and right matter." },
};
let padTab = "color";
const PAD_INSET = 14; // px; keeps the dot inside the pad at the edges (matches .xy-dot in CSS)
const padOn = (s, k) => s[k].x !== PADS[k].def.x || s[k].y !== PADS[k].def.y;
function padText(k, { x, y }) {
  const p = PADS[k], pc = (v) => `${Math.round(Math.abs(v) * 100)}%`;
  const side = (v, [lo, hi]) => (Math.abs(v) < 0.005 ? `${lo}–${hi} centre` : `${v < 0 ? lo : hi} ${pc(v)}`);
  if (k === "modulation") return y <= -1 ? "Off" : `Depth ${pc((y + 1) / 2)}, speed ${pc((x + 1) / 2)}`;
  return `${side(x, p.x)}, ${side(y, p.y)}`;
}
const padTop = (k, y) => ((PADS[k].down === -1 ? 1 - y : 1 + y) / 2) * 100;

function padHTML(i) {
  const s = preset.graph.strips[i], p = PADS[padTab], v = s[padTab];
  const [top, bottom] = p.down === -1 ? [p.y[1], p.y[0]] : [p.y[0], p.y[1]];
  return `<div class="pad-tabs" role="tablist" aria-label="Sound shaping">${Object.keys(PADS).map((k) =>
      `<button role="tab" id="pt-${k}" data-padtab="${k}" aria-selected="${k === padTab}" aria-controls="pad-panel" tabindex="${k === padTab ? 0 : -1}">${PADS[k].label}${padOn(s, k) ? `<i class="shape-dot" aria-hidden="true"></i>` : ""}</button>`).join("")}</div>
    <div id="pad-panel" role="tabpanel" aria-labelledby="pt-${padTab}" class="stack">
      <div class="xy-wrap"><span class="ax t">${top}</span><span class="ax b">${bottom}</span><span class="ax l">${p.x[0]}</span><span class="ax r">${p.x[1]}</span>
        <div class="xy${padOn(s, padTab) ? " on" : ""}" id="xy" role="slider" tabindex="0" data-xy="${i}.${padTab}" aria-label="${stripLabel(i)} ${p.label.toLowerCase()}"
          aria-valuemin="-1" aria-valuemax="1" aria-valuenow="${v.x}" aria-valuetext="${padText(padTab, v)}" aria-describedby="xy-hint" title="Drag the dot. Arrow keys move it; double-click resets.">
          <i class="xy-dot" style="--x:${(v.x + 1) / 2};--y:${padTop(padTab, v.y) / 100}"></i></div></div>
      <p class="muted" id="xy-hint">${p.hint} Arrow keys move the dot.</p>
      <div class="row"><output class="pad-val" id="xy-o">${padText(padTab, v)}</output><span class="spacer"></span><button class="btn sm" data-padreset="${i}">Reset ${p.label.toLowerCase()}</button></div>
    </div>`;
}

function setPad(i, k, x, y) {
  const c = (n) => Math.round(Math.max(-1, Math.min(1, n)) * 100) / 100;
  const v = (preset.graph.strips[i][k] = { x: c(x), y: c(y) });
  const pad = $("#xy");
  if (pad) {
    pad.setAttribute("aria-valuenow", v.x);
    pad.setAttribute("aria-valuetext", padText(k, v));
    pad.classList.toggle("on", padOn(preset.graph.strips[i], k));
    const dot = $(".xy-dot", pad);
    dot.style.setProperty("--x", (v.x + 1) / 2);
    dot.style.setProperty("--y", padTop(k, v.y) / 100);
    $("#xy-o").textContent = padText(k, v);
  }
  pushGraph();
}

function padFromPointer(e) {
  const pad = e.target.closest(".xy");
  const r = pad.getBoundingClientRect();
  const [i, k] = pad.dataset.xy.split(".");
  const fx = ((e.clientX - r.left - PAD_INSET) / (r.width - 2 * PAD_INSET)) * 2 - 1;
  const fy = ((e.clientY - r.top - PAD_INSET) / (r.height - 2 * PAD_INSET)) * 2 - 1; // -1 top .. 1 bottom
  setPad(+i, k, fx, PADS[k].down === -1 ? -fy : fy);
}

function fxHTML(kind, i) {
  const tone = `<section class="fx-sec"><div class="row"><h3>Tone</h3><span class="spacer"></span><button class="btn sm ghost" data-tonereset="${kind}-${i}">Reset tone</button></div>
    ${eqPresetHTML(kind, i, "fx")}<div class="tone-row" role="group" aria-label="Tone">${toneKnobs(kind, i, "fx")}</div></section>
    ${loudnessHTML(kind, i, "fx")}`;
  if (kind === "strip") {
    const s = preset.graph.strips[i], p = `graph.strips.${i}`;
    return `${tone}<section class="fx-sec"><h3>Sound shaping</h3>${padHTML(i)}</section>
      <section class="fx-sec${s.gate.enabled ? "" : " off"}">${sw(`${p}.gate.enabled`, "Noise gate", s.gate.enabled)}
        <p class="muted">Silences the input while it is quieter than the threshold, so background noise drops out between words.</p>
        ${slider(`${p}.gate.threshold_db`, "Threshold", -80, 0, 1, s.gate.threshold_db, "dB")}
        ${slider(`${p}.gate.attack_ms`, "Attack", 0.1, 50, 0.1, s.gate.attack_ms, "ms")}
        ${slider(`${p}.gate.release_ms`, "Release", 5, 2000, 5, s.gate.release_ms, "ms")}</section>
      <section class="fx-sec${s.comp.enabled ? "" : " off"}">${sw(`${p}.comp.enabled`, "Compressor", s.comp.enabled)}
        <p class="muted">Evens out loud and quiet moments. Raise makeup gain to bring the level back up.</p>
        ${slider(`${p}.comp.threshold_db`, "Threshold", -60, 0, 1, s.comp.threshold_db, "dB")}
        ${slider(`${p}.comp.ratio`, "Ratio", 1, 20, 0.1, s.comp.ratio, ":1")}
        ${slider(`${p}.comp.attack_ms`, "Attack", 0.1, 200, 0.1, s.comp.attack_ms, "ms")}
        ${slider(`${p}.comp.release_ms`, "Release", 5, 2000, 5, s.comp.release_ms, "ms")}
        ${slider(`${p}.comp.makeup_db`, "Makeup gain", 0, 24, 0.5, s.comp.makeup_db, "dB")}</section>`;
  }
  const b = preset.graph.buses[i], p = `graph.buses.${i}`;
  const names = { LowShelf: "Low shelf", Peak: "Peak", HighShelf: "High shelf" };
  return `${tone}<section class="fx-sec${b.eq.enabled ? "" : " off"}">${sw(`${p}.eq.enabled`, "Equalizer", b.eq.enabled)}
      ${b.eq.bands.map((band, k) => `<div class="band"><h4>${k + 1} · ${names[band.kind] ?? band.kind}</h4>
        ${slider(`${p}.eq.bands.${k}.freq`, "Frequency", 20, 20000, 1, band.freq, "Hz", true)}
        ${slider(`${p}.eq.bands.${k}.gain_db`, "Gain", -18, 18, 0.5, band.gain_db, "dB")}
        ${slider(`${p}.eq.bands.${k}.q`, "Width (Q)", 0.1, 10, 0.05, band.q, "Q")}</div>`).join("")}</section>
    <section class="fx-sec${b.limiter.enabled ? "" : " off"}">${sw(`${p}.limiter.enabled`, "Limiter", b.limiter.enabled)}
      <p class="muted">Stops the output from ever going above the ceiling. Useful before a stream or recording.</p>
      ${slider(`${p}.limiter.ceiling_db`, "Ceiling", -24, 0, 0.5, b.limiter.ceiling_db, "dB")}</section>
    <section class="fx-sec${b.gate.enabled ? "" : " off"}">${sw(`${p}.gate.enabled`, "Silence when idle (noise gate)", b.gate.enabled)}
      <p class="muted">Cuts the output to silence while only noise is left, so idle hiss is gone, and opens the moment sound arrives. Some USB speakers also stop hissing once they get digital silence. “Learn” listens for 2 seconds: stop all playback first.</p>
      <div class="row"><button class="btn sm" data-learn-floor="${i}">Learn noise floor</button><span class="muted" id="learn-${i}" role="status"></span></div>
      ${slider(`${p}.gate.threshold_db`, "Threshold", -90, -20, 1, b.gate.threshold_db, "dB")}
      ${slider(`${p}.gate.release_ms`, "Fade out", 20, 2000, 10, b.gate.release_ms, "ms")}</section>
    <section class="fx-sec${b.hiss.enabled ? "" : " off"}">${sw(`${p}.hiss.enabled`, "Reduce hiss (cut the highs)", b.hiss.enabled)}
      <p class="muted">Turns the very high frequencies down, where white noise lives. Lower the start frequency or raise the cut until the hiss fades.</p>
      ${slider(`${p}.hiss.cutoff_hz`, "Cut above", 2000, 16000, 100, b.hiss.cutoff_hz, "Hz", true)}
      ${slider(`${p}.hiss.cut_db`, "Cut by", 0, 40, 1, b.hiss.cut_db, "dB")}</section>
    <section class="fx-sec${b.auto_limit !== false ? "" : " off"}">${sw(`${p}.auto_limit`, "Protect speakers when boosted", b.auto_limit !== false)}
      <p class="muted">Turns a limiter on by itself while this output, or anything playing on it, is above 0 dB or has Loudness on, so boosting never clips. ${limBadge(i)}</p></section>`;
}

// ---------- Loudness, EQ presets, route volume, limiter badges (math in groups.js) ----------
const limBadge = (b) => `<span class="lim" data-lim="${b}" hidden></span>`;
function syncLimitBadges() {
  const g = preset.graph;
  for (const el of $$("[data-lim]")) {
    const b = +el.dataset.lim, lim = limiting(g, b), clip = !lim && boosted(g, b);
    el.hidden = !clip && !(lim && !g.buses[b].limiter.enabled);
    el.textContent = clip ? "May clip" : "Limiter on";
    el.title = clip ? "Boosted with speaker protection off" : "Protecting against clipping while boosted";
    el.classList.toggle("clip", clip);
  }
}
const eqPresetHTML = (kind, i, pre) => {
  const cur = eqPresetOf(preset.graph, kind, i), id = `${pre}-eqp-${kind}-${i}`;
  return `<div class="field eqp"><label for="${id}">Preset</label><select class="input" id="${id}" data-eqp="${kind}-${i}"><option value="">Custom</option>
    ${Object.entries(EQ_PRESETS[kind]).map(([k, [n]]) => `<option value="${k}"${k === cur ? " selected" : ""}>${n}</option>`).join("")}</select></div>`;
};
function syncEqPresets() {
  for (const s of $$("[data-eqp]")) { const [k, i] = s.dataset.eqp.split("-"); s.value = eqPresetOf(preset.graph, k, +i); }
}
function loudnessHTML(kind, i, pre) {
  const p = `graph.${kind === "strip" ? "strips" : "buses"}.${i}.loudness`, l = chOf(kind, i).loudness ?? { enabled: false, db: 6 };
  return `<section class="fx-sec${l.enabled ? "" : " off"}">${sw(`${p}.enabled`, "Loudness boost", l.enabled)}
    <p class="muted">Louder without clipping: raises the level and holds the peaks under −1 dB.</p>
    ${slider(`${p}.db`, "Amount", 0, 12, 0.5, l.db, "dB", false, pre)}</section>`;
}
const routeDbText = (db) => (db <= DB_MIN ? "Off" : `${db > 0 ? "+" : ""}${(+db).toFixed(1)} dB`);
function routeSliderHTML(i, b, pre) {
  const db = preset.graph.strips[i].route_db?.[b] ?? 0, id = `${pre}-rdb-${i}-${b}`;
  return `<span class="rt-vol"><label class="vh" for="${id}">${esc(stripName(i))} volume on ${esc(busName(b))}</label>
    <input type="range" id="${id}" min="${DB_MIN}" max="${DB_MAX}" step="0.5" value="${db}" data-rdb="${i}-${b}" aria-valuetext="${routeDbText(db)}" title="Volume on this output only (double-click for 0 dB)">
    <output data-rdbo="${i}-${b}" class="${db > 0 ? "boost" : ""}">${routeDbText(db)}</output></span>`;
}

function openFx(kind, i) {
  sel = { kind, i };
  markSel();
  const dev = kind === "strip" ? stripUsed(i) && stripName(i) : busUsed(i) && busName(i);
  $("#fx-title").textContent = `${label(kind, i)}${dev ? ` · ${dev}` : ""}`;
  $("#fx-body").innerHTML = fxHTML(kind, i);
  if (!$("#fx").open) openDialog($("#fx"));
}
const redrawFx = (focusId) => { openFx(sel.kind, sel.i); if (focusId) document.getElementById(focusId)?.focus(); };

// Old presets and older engines may lack the newer fields.
function withDefaults(p) {
  for (const c of [...p.graph.strips, ...p.graph.buses]) c.tone ??= { bass: 0, mid: 0, treble: 0 };
  for (const s of p.graph.strips) for (const k in PADS) s[k] ??= { ...PADS[k].def };
  p.bind_ip ??= "";
  p.order ??= { strips: [], buses: [] };
  p.sample_rate ??= 0;
  const meta = (m, d) => ({ ...d, ...m });
  p.strip_meta = Array.from({ length: 8 }, (_, i) => meta(p.strip_meta?.[i], { kind: "", name: "", app_exe: "", cable_instance: "", color: "" }));
  p.bus_meta = Array.from({ length: 8 }, (_, i) => meta(p.bus_meta?.[i], { kind: "", name: "", color: "" }));
  // 20 ms (the old default) crackles on a busy network; 60 ms is the new default.
  for (const v of p.vban_in) { v.enabled ??= true; v.auto ??= false; if (v.jitter_ms === 20) v.jitter_ms = 60; }
  // Two entries for one stream played it twice ("added 1 stream, got 2"): keep the first, free the other's strip.
  for (const i of dedupeNetIn(p)) {
    p.inputs[i] = null;
    p.strip_meta[i] = { kind: "", name: "", app_exe: "", cable_instance: "", color: "" };
    p.graph.strips[i].routes = p.graph.strips[i].routes.map(() => false);
  }
  const taken = new Set();
  for (const v of p.vban_out) {
    v.enabled ??= true; v.strip ??= null;
    // Earlier versions named every stream after the PC, which merges two sources into one input.
    if (taken.has(v.name)) v.name = uniqueStreamName(v.strip != null ? p.strip_meta[v.strip].name || stripLabel(v.strip) : BUS[v.bus], taken);
    taken.add(v.name);
  }
  return p;
}

function setPath(path, v) {
  const keys = path.split(".");
  let o = preset;
  for (const k of keys.slice(0, -1)) o = o[k];
  o[keys.at(-1)] = v;
}

// ---------- Dialogs ----------
let returnFocus = null;
function openDialog(d) {
  returnFocus = document.activeElement;
  d.showModal();
}
for (const d of $$("dialog")) {
  d.addEventListener("close", () => { returnFocus?.focus?.(); returnFocus = null; });
  d.addEventListener("click", (e) => {
    if (e.target === d && d.id !== "setup") d.close(); // backdrop click
    if (e.target.closest("[data-close]")) d.close();
  });
}

// Effect buttons light up while any effect on that channel is on.
document.addEventListener("click", async (e) => {
  const btn = e.target.closest("[data-learn-floor]");
  if (!btn) return;
  const i = +btn.dataset.learnFloor, g = preset.graph.buses[i], out = $(`#learn-${i}`);
  if (!running) { out.textContent = "Turn audio on first."; return; }
  btn.disabled = true; out.textContent = "Listening…";
  const was = g.gate.enabled; g.gate.enabled = false; await pushGraph();
  await invoke("meters"); // drop what built up before
  let peak = 0;
  for (let k = 0; k < 40; k++) { await new Promise((r) => setTimeout(r, 50)); peak = Math.max(peak, (await invoke("meters")).buses[i]); }
  const db = peak > 1e-5 ? 20 * Math.log10(peak) : -90;
  g.gate.threshold_db = Math.round(Math.min(-20, Math.max(-90, db + 6)));
  g.gate.enabled = true; btn.disabled = false;
  out.textContent = peak > 0.2 ? "Something is playing. Stop it and learn again." : `Noise floor ${db.toFixed(0)} dB. Threshold set to ${g.gate.threshold_db} dB.`;
  if (peak > 0.2) { g.gate.enabled = was; }
  await pushGraph(); save?.(); openFx("bus", i); $(`#learn-${i}`).textContent = out.textContent;
});

function syncFxBadges() {
  preset.graph.strips.forEach((s, i) => $(`[data-fx="strip-${i}"]`)?.classList.toggle("active", s.gate.enabled || s.comp.enabled));
  preset.graph.buses.forEach((b, i) => $(`[data-fx="bus-${i}"]`)?.classList.toggle("active", b.eq.enabled || b.limiter.enabled || b.gate.enabled || b.hiss.enabled));
}

// First-run setup lives in setup.js (openSetup).

// ---------- Views and theme ----------
function showView(v) {
  for (const t of $$('.tabs [role="tab"]')) {
    const on = t.dataset.view === v;
    t.setAttribute("aria-selected", on);
    t.tabIndex = on ? 0 : -1;
    $(`#view-${t.dataset.view}`).hidden = !on;
  }
  store.set("op.view", v);
  if (v === "network") checkFirewall(); // settings.js
}

function applyTheme(t) {
  const theme = t ?? (matchMedia("(prefers-color-scheme: light)").matches ? "light" : "dark");
  document.documentElement.dataset.theme = theme;
  const other = theme === "dark" ? "light" : "dark";
  $("#theme").setAttribute("aria-label", `Switch to ${other} theme`);
  $("#theme").innerHTML = icon(other === "light" ? "sun" : "moon");
}
const toggleTheme = () => {
  const t = document.documentElement.dataset.theme === "dark" ? "light" : "dark";
  store.set("op.theme", t);
  applyTheme(t);
};

function markSel() {
  for (const el of $$("[data-sel]")) el.classList.toggle("sel", el.dataset.sel === `${sel.kind}-${sel.i}`);
}

function renderAll() { renderMixer(); renderMatrix(); renderNetwork(); renderPresets(); renderEasy(); syncLimitBadges(); }

// Re-render after a field change, then put focus back where it went (a change event fires
// before Tab moves focus, so wait for the move).
function rerender() {
  setTimeout(() => {
    const id = document.activeElement?.id;
    renderAll();
    if (id) $(`#${CSS.escape(id)}`)?.focus();
  });
}

// Keep every copy of a toggle (strip chip and matrix cell) in step without re-rendering.
function syncPressed(selector, on) {
  for (const el of $$(selector)) el.setAttribute("aria-pressed", String(on));
}

// ---------- Events ----------
$("#go").addEventListener("click", toggleEngine);
$("#theme").addEventListener("click", toggleTheme);
$("#help").addEventListener("click", () => openDialog($("#keys")));
$(".tabs").addEventListener("click", (e) => { const t = e.target.closest('[role="tab"]'); if (t) showView(t.dataset.view); });
$(".tabs").addEventListener("keydown", (e) => {
  const step = { ArrowRight: 1, ArrowLeft: -1 }[e.key];
  if (!step) return;
  const cur = VIEWS.indexOf(store.get("op.view", "mixer"));
  const v = VIEWS[(cur + step + VIEWS.length) % VIEWS.length];
  showView(v);
  $(`#tab-${v}`).focus();
});
document.addEventListener("keydown", moveInMatrix);

document.addEventListener("focusin", (e) => {
  const host = e.target.closest("[data-sel]");
  if (host) { const [kind, i] = host.dataset.sel.split("-"); sel = { kind, i: +i }; markSel(); }
});
document.addEventListener("pointerdown", (e) => {
  const host = e.target.closest("[data-sel]");
  if (host) { const [kind, i] = host.dataset.sel.split("-"); sel = { kind, i: +i }; markSel(); }
});

function setGain(el) {
  const [kind, i] = el.dataset.gain.split("-");
  setLevel(kind, +i, toGain(+el.value));
}

// Set a strip or bus gain from any source (fader, easy view, hotkey, phone) and update every copy.
function setLevel(kind, i, g) {
  (kind === "strip" ? preset.graph.strips : preset.graph.buses)[i].gain = g;
  for (const f of $$(`[data-gain="${kind}-${i}"]`)) {
    if (f !== document.activeElement) f.value = toFader(g);
    f.setAttribute("aria-valuetext", `${dbText(g)} dB`);
  }
  for (const o of $$(`[data-db="${kind}-${i}"]`)) { o.textContent = `${dbText(g)} dB`; o.classList.toggle("boost", !!boost(g)); }
  pushGraph();
}

document.addEventListener("input", (e) => {
  const t = e.target;
  if (t.dataset.gain) setGain(t);
  if (t.dataset.rdb) { const [i, b] = t.dataset.rdb.split("-").map(Number); setRouteDb(i, b, +t.value); t.setAttribute("aria-valuetext", routeDbText(+t.value)); }
  if (t.dataset.path && t.type === "range") {
    const v = t.hasAttribute("data-log") ? 20 * 1000 ** (+t.value / 1000) : +t.value;
    setPath(t.dataset.path, v);
    const o = $(`#${t.id}-o`);
    if (o) o.textContent = fmt(v, t.dataset.unit);
    t.setAttribute("aria-valuetext", fmt(v, t.dataset.unit));
    pushGraph();
  }
});

document.addEventListener("dblclick", (e) => {
  const t = e.target.closest("[data-gain]");
  if (t) { t.value = 0; setGain(t); }
  const r = e.target.closest("[data-rdb]");
  if (r) { const [i, b] = r.dataset.rdb.split("-").map(Number); setRouteDb(i, b, 0); }
  const pad = e.target.closest(".xy");
  if (pad) { const [i, k] = pad.dataset.xy.split("."); setPad(+i, k, PADS[k].def.x, PADS[k].def.y); }
});

// XY pads: drag with mouse or touch, arrow keys in 0.05 steps (Shift: 0.25), Home resets.
document.addEventListener("pointerdown", (e) => {
  const pad = e.target.closest(".xy");
  if (!pad || e.button !== 0) return;
  pad.setPointerCapture(e.pointerId);
  pad.focus();
  padFromPointer(e);
});
document.addEventListener("pointermove", (e) => {
  const pad = e.target.closest?.(".xy");
  if (pad?.hasPointerCapture(e.pointerId)) padFromPointer(e);
});
document.addEventListener("keydown", (e) => {
  const pad = e.target.closest?.(".xy");
  if (pad) {
    const [i, k] = pad.dataset.xy.split(".");
    const v = preset.graph.strips[+i][k], st = e.shiftKey ? 0.25 : 0.05, up = -PADS[k].down;
    const d = { ArrowLeft: [-st, 0], ArrowRight: [st, 0], ArrowUp: [0, st * up], ArrowDown: [0, -st * up] }[e.key];
    if (d) { e.preventDefault(); setPad(+i, k, v.x + d[0], v.y + d[1]); }
    else if (e.key === "Home") { e.preventDefault(); setPad(+i, k, PADS[k].def.x, PADS[k].def.y); }
    return;
  }
  const tab = e.target.closest?.("[data-padtab]");
  const step = { ArrowRight: 1, ArrowLeft: -1 }[e.key];
  if (tab && step) {
    const keys = Object.keys(PADS);
    padTab = keys[(keys.indexOf(padTab) + step + keys.length) % keys.length];
    redrawFx(`pt-${padTab}`);
  }
});
// The panel is modal; refresh the console behind it (tone knobs, shaping dot) when it closes.
$("#fx").addEventListener("close", () => rerender());

function toggleMute(kind, i) {
  const o = (kind === "strip" ? preset.graph.strips : preset.graph.buses)[i];
  o.mute = !o.mute;
  syncPressed(`[data-mute="${kind}-${i}"]`, o.mute);
  pushGraph();
}
function toggleSolo(i) {
  const s = preset.graph.strips[i];
  s.solo = !s.solo;
  syncPressed(`[data-solo="${i}"]`, s.solo);
  for (const c of $$(`.ec[data-ch="strip-${i}"]`)) c.dataset.solo = s.solo; // Easy cards grey out when another input is soloed
  pushGraph();
}

document.addEventListener("click", async (e) => {
  const t = e.target.closest("button, [data-heard]");
  if (!t) return;
  const d = t.dataset;
  if (d.rt) {
    if (lpFired) { lpFired = false; return; } // the hold opened the route dialog
    const [i, k] = d.rt.split("-").map(Number);
    const s = preset.graph.strips[i];
    s.routes[k] = !s.routes[k];
    syncPressed(`[data-rt="${i}-${k}"]`, s.routes[k]);
    syncRoutesHint();
    pushGraph();
  } else if (d.mute) {
    const [kind, i] = d.mute.split("-");
    toggleMute(kind, +i);
  } else if (d.solo) {
    toggleSolo(+d.solo);
  } else if (d.copyset) {
    const [kind, i] = d.copyset.split("-");
    copyDlg(kind, +i);
  } else if (d.fx) {
    const [kind, i] = d.fx.split("-");
    openFx(kind, +i);
  } else if (d.padtab) {
    padTab = d.padtab;
    redrawFx(t.id);
  } else if (d.padreset) {
    const k = padTab;
    setPad(+d.padreset, k, PADS[k].def.x, PADS[k].def.y);
    redrawFx(t.id);
  } else if (d.tonereset) {
    const [kind, i] = d.tonereset.split("-");
    for (const b of BANDS) { // every copy of the knob updates in place; focus stays on this button
      const k = $(`[data-knob="${toneBase(kind, i)}.${b}"]`);
      if (k) setKnob(k, 0); else chOf(kind, +i).tone[b] = 0;
    }
    pushGraph();
  } else if (t.classList.contains("clip")) {
    t.classList.remove("on");
  } else if (d.del) {
    const [dir, k] = d.del.split("-");
    const list = dir === "in" ? preset.vban_in : preset.vban_out;
    const [gone] = list.splice(+k, 1);
    renderAll();
    restartIfRunning();
    toast(`Removed ${dir === "in" ? "incoming" : "outgoing"} stream ${gone.name || "(any)"}`, {
      action: "Undo", onAction: () => { list.splice(+k, 0, gone); renderAll(); restartIfRunning(); },
    });
  } else if (d.heard !== undefined) {
    const h = $("#heard")._list[+d.heard];
    addIn({ port: h.port, name: h.name, from: h.from });
    drawHeard($("#heard")._list);
  } else if (d.load) {
    const p = store.get("op.presets", {})[d.load];
    if (p) loadPreset(p.preset, `Loaded "${d.load}"`).then((ok) => ok && setActiveConfig(d.load));
  } else if (d.overwrite) {
    savePreset(d.overwrite);
    toast(`Updated "${d.overwrite}" with the current setup`);
  } else if (d.delete) {
    const saved = store.get("op.presets", {});
    const gone = saved[d.delete];
    delete saved[d.delete];
    store.set("op.presets", saved);
    renderPresets();
    toast(`Deleted "${d.delete}"`, { action: "Undo", onAction: () => { const s = store.get("op.presets", {}); s[d.delete] = gone; store.set("op.presets", s); renderPresets(); } });
  }
});

document.addEventListener("change", (e) => {
  const t = e.target;
  const d = t.dataset;
  if (d.eqp !== undefined) {
    const [kind, i] = d.eqp.split("-");
    if (!t.value) return; // "Custom" only reflects edits
    applyEqPreset(preset.graph, kind, +i, t.value);
    pushGraph();
    renderAll();
    if ($("#fx").open) redrawFx(t.id); else { toneDlg(kind, +i); document.getElementById(t.id)?.focus(); }
  } else if (d.in !== undefined) pickStripSource(+d.in, t.value, t); // easy.js: same flows as Add input
  else if (d.out !== undefined) pickBusOutput(+d.out, t.value, t);
  else if (d.path && t.type === "checkbox") {
    setPath(d.path, t.checked);
    t.closest(".fx-sec").classList.toggle("off", !t.checked);
    syncFxBadges();
    pushGraph();
  } else if (d.ni || d.no) {
    const [k, f] = (d.ni || d.no).split(".");
    const v = (d.ni ? preset.vban_in : preset.vban_out)[+k];
    v[f] = ["strip", "port", "jitter_ms", "bus", "channels"].includes(f) ? +t.value : t.value.trim();
    rerender();
    const bad = d.ni ? inIssue(v, +k) : outIssue(v);
    if (bad) toast("Fix the highlighted stream setting first; audio keeps its previous settings until then.", { kind: "err" });
    else restartIfRunning();
  }
});

$("#cables").addEventListener("click", async () => {
  try {
    const [p, n] = await invoke("auto_assign_cables", { preset });
    preset = withDefaults(p);
    renderAll();
    await pushGraph();
    await restartIfRunning();
    toast(n ? `Assigned ${n} virtual cable end${n > 1 ? "s" : ""} to In 6–8 and B1–B3.` : "No free virtual cables found. Install VB-Cable or similar, then try again.");
  } catch (e) { toast(`Cable scan failed: ${e}`, { kind: "err" }); }
});

$("#add-in").addEventListener("click", () => addIn());
$("#add-auto").addEventListener("click", () => addAuto());
$("#add-out").addEventListener("click", () => {
  preset.vban_out.push({ bus: HW, strip: null, to: "127.0.0.1:6980", name: uniqueStreamName("OpenPotato", outNames()), format: "int16", channels: 2, enabled: true });
  renderAll();
  restartIfRunning();
  $(`#no${preset.vban_out.length - 1}-to`)?.focus();
});

$("#scan-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const port = +$("#scan-port").value;
  const btn = $("#scan");
  btn.disabled = true;
  btn.lastElementChild.textContent = "Listening…";
  try {
    drawHeard(await invoke("vban_scan", { port, bind: preset.bind_ip ?? "" }), `No streams arrived on port ${port}. The sender must send to this PC's IP: ${$("#my-ip").textContent}`);
  } catch (err) {
    const st = await invoke("status").catch(() => null);
    const mine = (st?.heard ?? []).filter((h) => h.port === port);
    if (mine.length) drawHeard(mine);
    else drawHeard([], `Port ${port} is busy${running ? " (this session may be using it; its streams appear here as they arrive)" : ""}: ${err}`);
  }
  btn.disabled = false;
  btn.lastElementChild.textContent = "Find incoming streams";
});

const copy = async (text, what) => {
  try { await navigator.clipboard.writeText(text); toast(`${what} copied`); }
  catch { toast("Copy failed; select the text and press Ctrl+C.", { kind: "err" }); }
};
$("#copy-ip").addEventListener("click", () => copy($("#my-ip").textContent, "Address"));
$("#copy-json").addEventListener("click", () => copy(JSON.stringify(preset, null, 2), "Preset JSON"));

$("#save-form").addEventListener("submit", (e) => {
  e.preventDefault();
  const name = $("#save-name").value.trim();
  if (!name) return;
  const exists = name in store.get("op.presets", {});
  savePreset(name);
  setActiveConfig(name);
  $("#save-name").value = "";
  toast(exists ? `Updated "${name}"` : `Saved "${name}"`);
});

// Config file: the current setup, saved presets and app settings in one JSON file.
// Default: everything (current setup, all configs, settings); or one config.
async function exportConfig(one, presets, name = "openpotato-config.json") {
  const cfg = {
    app: "OpenPotato", kind: "config", version: 1, saved: new Date().toISOString(),
    preset: one ?? preset, presets: presets ?? store.get("op.presets", {}),
    settings: { mode: store.get("op.mode", "easy"), hotkeys: store.get("op.hotkeys", {}), discoverable: store.get("op.net.discoverable", true) },
  };
  try {
    const path = await invoke("save_file", { name, text: JSON.stringify(cfg, null, 2) });
    if (path) toast(`Config saved to ${path}`);
  } catch (e) { toast(`Could not save the config: ${e}`, { kind: "err" }); }
}

// Accepts an OpenPotato config, a bare preset (older exports) or a VoiceMeeter settings XML.
async function importConfig(f) {
  const text = await f.text();
  if (/\.xml$/i.test(f.name) || text.trimStart().startsWith("<")) {
    if ($("#hotkeys").open) $("#hotkeys").close();
    if (typeof openMigrate === "function") return openMigrate(f); // review before importing
    let r;
    try { r = await invoke("import_voicemeeter", { xml: text }); }
    catch (e) { toast(`${f.name}: ${e}`, { kind: "err" }); return; }
    const [p, notes] = r;
    if (await loadPreset(p, `Imported VoiceMeeter settings from ${f.name}`) && notes.length)
      toast(notes.join(" "), { ms: 12000 });
    return;
  }
  let c;
  try { c = JSON.parse(text); } catch { toast(`${f.name} is not an OpenPotato config or VoiceMeeter file.`, { kind: "err" }); return; }
  const base = f.name.replace(/\.json$/i, "");
  // Imported setups are kept as configs, so they show up in Settings › Configs.
  const keep = (name) => { savePreset(name, "file"); setActiveConfig(name); renderPresets(); };
  if (c?.app !== "OpenPotato" || !c.preset) { if (await loadPreset(c, `Imported ${f.name}`)) keep(base); return; }
  if (!(await loadPreset(c.preset, `Imported ${f.name}`))) return;
  let usedName = base;
  if (c.presets && typeof c.presets === "object") {
    const valid = Object.entries(c.presets).filter(([, v]) => v && typeof v.preset === "object" && v.preset)
      .map(([n, v]) => [n, { ...v, source: v.source ?? "file" }]);
    store.set("op.presets", { ...store.get("op.presets", {}), ...Object.fromEntries(valid) }); // same names are replaced
    if (valid.length === 1) usedName = valid[0][0]; // a single exported config: use its own name
  }
  if (store.get("op.presets", {})[usedName]) { setActiveConfig(usedName); renderPresets(); } else keep(usedName);
  const st = c.settings ?? {};
  if (typeof st.discoverable === "boolean") store.set("op.net.discoverable", st.discoverable); // used on next start
  if (st.hotkeys && typeof st.hotkeys === "object") { hk = { ...hk, ...st.hotkeys }; applyHotkeys(); }
  if (st.mode === "easy" || st.mode === "advanced") setMode(st.mode);
}

document.addEventListener("click", (e) => {
  const b = e.target.closest("[data-cfg]");
  if (!b) return;
  if (b.dataset.cfg === "export") exportConfig();
  else $("#import-file").click();
});

$("#import-file").addEventListener("change", async (e) => {
  const f = e.target.files[0];
  e.target.value = "";
  if (f) importConfig(f);
});

$("#reset").addEventListener("click", async () => {
  if (!(await confirmDialog("Reset to defaults?", "This clears every device choice, route, effect and network stream in the current setup. Saved presets are kept.", "Reset"))) return;
  const before = structuredClone(preset);
  await loadPreset({}, "Setup reset to defaults");
  setActiveConfig(null);
  toast("Changed your mind?", { action: "Undo reset", onAction: () => loadPreset(before, "Previous setup restored"), ms: 8000 });
});
$("#rerun-setup").addEventListener("click", () => openSetup());

// Shortcuts. Single keys are ignored while typing or when a dialog is open.
document.addEventListener("keydown", (e) => {
  const k = e.key.toLowerCase();
  if (e.ctrlKey && k === "enter") { e.preventDefault(); toggleEngine(); return; }
  const easy = document.body.dataset.mode === "easy";
  if (e.ctrlKey && k === "s" && !easy) { e.preventDefault(); showView("presets"); $("#save-name").focus(); return; }
  const typing = e.target.closest('input:not([type="range"]):not([type="checkbox"]), select, textarea');
  if (typing || e.ctrlKey || e.altKey || e.metaKey || $("dialog[open]")) return;
  if (k === "?") openDialog($("#keys"));
  else if (k === "t") toggleTheme();
  else if (easy) return;
  else if ("1234".includes(k) && k) showView(VIEWS[+k - 1]);
  else if (k === "m") toggleMute(sel.kind, sel.i);
  else if (k === "s" && sel.kind === "strip") toggleSolo(sel.i);
  else if (k === "e") openFx(sel.kind, sel.i);
});

// ---------- Meters ----------
// Peaks arrive as linear values since the last poll. Display range -60..+3 dBFS, with a
// 24 dB/s fall and a 1.5 s peak hold that then sinks, like a hardware desk.
const levelFrac = (v) => (v <= 0.001 ? 0 : Math.min(1, Math.max(0, (20 * Math.log10(v) + 60) / 63)));
const shown = new Float32Array(16), held = new Float32Array(16), heldAt = new Float64Array(16);
let lastFrame = performance.now();

function drawMeter(slot, v, cover, hold, horizontal) {
  const now = performance.now();
  const f = levelFrac(v);
  const fall = ((now - lastFrame) / 1000) * (24 / 63);
  shown[slot] = Math.max(f, shown[slot] - fall);
  if (f >= held[slot]) { held[slot] = f; heldAt[slot] = now; }
  else if (now - heldAt[slot] > 1500) held[slot] = Math.max(f, held[slot] - fall / 2); // then sinks at 12 dB/s
  if (!cover) return;
  cover.style.transform = horizontal ? `scaleX(${1 - shown[slot]})` : `scaleY(${1 - shown[slot]})`;
  drawHold(hold, held[slot], horizontal);
}
// Peak-hold tick: a full-size layer whose leading edge is the tick, moved by transform only.
function drawHold(hold, h, horizontal) {
  if (!hold) return;
  hold.style.transform = horizontal ? `translateX(${(h - 1) * 100}%)` : `translateY(${(1 - h) * 100}%)`;
  hold.style.opacity = h > 0.01 ? "1" : "0";
}

async function meterLoop() {
  try {
    const m = await invoke("meters");
    m.strips.forEach((v, i) => {
      drawMeter(i, v, $(`#ms${i}`), $(`#hs${i}`), false);
      if (v >= 1) $(`#cs${i}`)?.classList.add("on");
      $(`#row${i}`)?.style.setProperty("--lvl", shown[i].toFixed(2));
    });
    m.buses.forEach((v, i) => drawMeter(8 + i, v, $(`#mb${i}`), $(`#hb${i}`), false));
    lastFrame = performance.now();
    drawEasyMeters();
  } catch { /* engine not ready */ }
  setTimeout(meterLoop, running ? 50 : 200);
}

async function statusLoop() {
  try {
    const st = await invoke("status");
    $("#my-ip").textContent = st.local_ip ?? "not on a network";
    if (st.running !== running) {
      running = st.running;
      setState(running ? "running" : "stopped", running ? ` / 1000} kHz` : "Stopped");
      renderNetwork();
    }
    if (st.running) { drawNet(st.net); persistClaims(st.claims); }
    drawListeners(st);
    if (st.running && st.heard.length && !$("#heard")._list) drawHeard(st.heard);
  } catch { /* ignore; next tick retries */ }
  setTimeout(statusLoop, 500);
}

// ---------- Now playing (header, both modes) ----------
let media = [], mediaId = null, mediaSig = "";
function renderMedia() {
  $("#media").hidden = !media.length;
  if (!media.length) return;
  const m = media.find((x) => x.id === mediaId) ?? media.find((x) => x.playing) ?? media[0];
  mediaId = m.id;
  const pick = $("#media-pick");
  const sig = JSON.stringify(media.map((x) => [x.id, x.app]));
  if (sig !== mediaSig && pick !== document.activeElement) {
    mediaSig = sig;
    pick.innerHTML = media.map((x) => `<option value="${esc(x.id)}">${esc(x.app)}</option>`).join("");
  }
  pick.value = m.id;
  pick.hidden = media.length < 2;
  const text = [m.title || "Unknown title", m.artist].filter(Boolean).join(" – ");
  $("#media-app").textContent = m.app;
  $("#media-title").textContent = text;
  $("#media-meta").title = `${m.app}: ${text}`;
  const pp = $("#media-pp"), what = m.playing ? "Pause" : "Play";
  if (pp.title !== what) {
    pp.innerHTML = icon(m.playing ? "pause" : "play");
    pp.title = what;
    pp.setAttribute("aria-label", what);
  }
}
async function mediaLoop() {
  clearTimeout(mediaLoop.t);
  if (!document.hidden) try { media = await invoke("media"); renderMedia(); } catch { /* no media support; block stays hidden */ }
  mediaLoop.t = setTimeout(mediaLoop, 1000);
}
$("#media-pick").addEventListener("change", (e) => { mediaId = e.target.value; renderMedia(); });
$("#media").addEventListener("click", async (e) => {
  const b = e.target.closest("[data-mc]");
  if (!b || !mediaId) return;
  try { await invoke("media_cmd", { id: mediaId, cmd: b.dataset.mc }); }
  catch (err) { toast(`Couldn't control playback: ${err}`, { kind: "err" }); return; }
  setTimeout(mediaLoop, 300);
});
document.addEventListener("visibilitychange", () => { if (!document.hidden) mediaLoop(); });

// ---------- Start-up ----------
// Runs after easy.js and settings.js have loaded (they add to this file's globals).
document.addEventListener("DOMContentLoaded", async () => {
  applyTheme(store.get("op.theme", null));
  matchMedia("(prefers-color-scheme: light)").addEventListener("change", () => applyTheme(store.get("op.theme", null)));
  try { preset = withDefaults(await invoke("normalize", { preset: store.get("op.session", {}) })); }
  catch { preset = withDefaults(await invoke("normalize", { preset: {} })); } // a corrupt saved session starts fresh
  try { devices = await invoke("devices"); }
  catch (e) { toast(`Could not list audio devices: ${e}`, { kind: "err" }); }
  const initialStatus = await invoke("status").catch(() => null);
  invoke("set_close_to_tray", { on: store.get("op.tray", true) }).catch(() => {});
  showView(store.get("op.view", "mixer"));
  running = initialStatus?.running ?? false;
  setState(running ? "running" : "stopped", running ? ` / 1000} kHz` : "Stopped");
  renderAll();
  drawHeard([], "Press Find incoming streams to see what other computers send here.");
  await pushGraph();
  meterLoop();
  statusLoop();
  mediaLoop();
  initEasy();
  initSettings();
  if (!store.get("op.welcomed", false)) openSetup();
  // Audio on at launch (Settings > General), once something is set up to play.
  else if (!running && store.get("op.autoAudio", true) && (usedStrips().length || usedBuses().length)) start();
  restoreUiState();
  await syncBackgroundUi();
  await flushSave();
  invoke("ui_ready").catch(() => {});
});

// Route buttons (A1…B3, matrix cells, Plays on chips): hold, right-click or Shift+Enter opens the route's volume.
let lpTimer, lpFired = false;
const routeOf = (t) => t.dataset.rt.split("-").map(Number);
document.addEventListener("pointerdown", (e) => {
  const t = e.target.closest("[data-rt]");
  lpFired = false;
  if (!t || e.button !== 0) return;
  lpTimer = setTimeout(() => { lpFired = true; routeDlg(...routeOf(t)); }, 500);
});
for (const ev of ["pointerup", "pointercancel", "pointerleave"]) document.addEventListener(ev, () => clearTimeout(lpTimer), true);
document.addEventListener("contextmenu", (e) => {
  const t = e.target.closest("[data-rt]");
  if (t) { e.preventDefault(); routeDlg(...routeOf(t)); }
});
document.addEventListener("keydown", (e) => {
  const t = e.target.closest?.("[data-rt]");
  if (t && e.key === "Enter" && e.shiftKey) { e.preventDefault(); routeDlg(...routeOf(t)); }
});
