// OpenPotato UI. Plain JS, no build step. All audio state lives in the Rust engine;
// this file keeps a copy of the preset, renders it, and sends changes back.
"use strict";
const { invoke } = window.__TAURI__.core;

const BUS = ["A1", "A2", "A3", "A4", "A5", "B1", "B2", "B3"];
const HW = 5; // In 1-5 and A1-A5 are hardware; In 6-8 and B1-B3 virtual
const VIEWS = ["mixer", "routing", "network", "presets"];
const FORMATS = ["int16", "int24", "int32", "float32", "float64"];
const FMIN = -600; // fader units are 0.1 dB; the bottom stop is silence
const FMAX = 60; // +6 dB (engine gain 2.0)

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
function dbText(g) {
  if (g <= 0) return "−∞";
  const d = Math.round(200 * Math.log10(g)) / 10;
  return (d > 0 ? "+" : d < 0 ? "−" : "") + Math.abs(d).toFixed(1);
}
const shortDev = (n) => (n ? n.replace(/\s*\([^)]*\)\s*$/, "") || n : "");
const isVirtualDev = (n) => /cable|virtual|voicemeeter|blackhole|loopback/i.test(n);
const stripLabel = (i) => `In ${i + 1}`;
const label = (kind, i) => (kind === "strip" ? stripLabel(i) : BUS[i]);
const netIn = (i) => preset.vban_in.find((v) => v.strip === i);
const netOut = (b) => preset.vban_out.filter((v) => v.bus === b);

function opts(list, selected, none) {
  const missing = selected && !list.includes(selected) ? [selected] : [];
  return `<option value="">${none}</option>` +
    missing.map((n) => `<option value="${esc(n)}" selected>${esc(n)} (not connected)</option>`).join("") +
    list.map((n) => `<option value="${esc(n)}"${n === selected ? " selected" : ""}>${esc(n)}</option>`).join("");
}

function toast(msg, { kind = "", action, onAction, ms = 5000 } = {}) {
  const t = document.createElement("div");
  t.className = `toast ${kind}`;
  t.setAttribute("role", kind === "err" ? "alert" : "status");
  t.innerHTML = `<span>${esc(msg)}</span>${action ? `<button class="btn sm">${esc(action)}</button>` : ""}`;
  const done = () => t.remove();
  if (action) $("button", t).addEventListener("click", () => { onAction(); done(); });
  $("#toasts").append(t);
  setTimeout(done, kind === "err" ? Math.max(ms, 8000) : ms);
}

let saveTimer;
function save() {
  clearTimeout(saveTimer);
  saveTimer = setTimeout(() => store.set("op.session", preset), 300);
}

// Live graph updates: at most one call in flight; the latest state wins.
let pushing = false, pushAgain = false;
async function pushGraph() {
  save();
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
}

async function start() {
  setState("starting", "Starting…");
  try {
    await invoke("start", { preset });
    running = true;
    const st = await invoke("status");
    setState("running", `Running · ${st.rate / 1000} kHz`);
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

// ---------- Mixer view ----------
function scaleHTML() {
  const at = (db) => ((db + 60) / 63) * 100;
  return [0, -12, -24, -48].map((d) => `<span style="bottom:${at(d)}%">${d}</span>`).join("");
}

function stripHTML(s, i) {
  const vb = netIn(i);
  const fx = s.gate.enabled || s.comp.enabled;
  const name = stripLabel(i);
  const src = vb
    ? `<p class="src" title="Fed by network stream ${esc(vb.name || "(any)")} on port ${vb.port}">${icon("network")}<span>${esc(vb.name || "Any stream")} :${vb.port}</span></p>`
    : `<label class="vh" for="dev-in-${i}">Input device for ${name}</label>
       <select id="dev-in-${i}" class="dev${preset.inputs[i] ? "" : " none"}" data-in="${i}" title="${esc(preset.inputs[i] || "No input device")}">${opts(devices.inputs, preset.inputs[i], "No input")}</select>`;
  return `<article class="strip${i >= HW ? " virtual" : ""}" data-sel="strip-${i}" aria-labelledby="sn${i}">
    <div class="strip-head">
      <h3 id="sn${i}">${name}</h3><span class="tag">${i >= HW ? "Virtual" : "Hardware"}</span>
      <button class="icon-btn sm${fx ? " active" : ""}" data-fx="strip-${i}" aria-label="${name} gate and compressor" title="Gate and compressor (E)">${icon("sliders")}</button>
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
    <output class="db" id="gs${i}">${dbText(s.gain)} dB</output>
    <div class="ms">
      <button class="tog mute" data-mute="strip-${i}" aria-pressed="${s.mute}" title="Mute (M)">M</button>
      <button class="tog solo" data-solo="${i}" aria-pressed="${s.solo}" title="Solo: hear only soloed inputs (S)">S</button>
    </div>
    <div class="routes" role="group" aria-label="${name} plays on">
      ${BUS.map((b, k) => `<button class="tog" data-rt="${i}-${k}" aria-pressed="${s.routes[k]}" title="Send ${name} to ${b}${preset.outputs[k] ? ` (${esc(shortDev(preset.outputs[k]))})` : ""}">${b}</button>`).join("")}
    </div>
  </article>`;
}

function laneHTML(b, i) {
  const fx = b.eq.enabled || b.limiter.enabled;
  const nets = netOut(i);
  return `<article class="lane${i >= HW ? " virtual" : ""}" data-sel="bus-${i}" aria-labelledby="bn${i}">
    <div class="lane-id"><h3 id="bn${i}">${BUS[i]}</h3><span class="tag">${i >= HW ? "Virtual" : "Hardware"}</span>
      ${nets.length ? `<span class="net-tag" title="Also sent over the network to ${esc(nets.map((n) => n.to).join(", "))}">${icon("network")}VBAN</span>` : ""}</div>
    <div><label class="vh" for="dev-out-${i}">Output device for ${BUS[i]}</label>
      <select id="dev-out-${i}" class="dev${preset.outputs[i] ? "" : " none"}" data-out="${i}" title="${esc(preset.outputs[i] || "No output device")}">${opts(devices.outputs, preset.outputs[i], "No output")}</select></div>
    <div class="mix">
      <div class="hmeter" aria-hidden="true"><i class="cover" id="mb${i}"></i><i class="hold" id="hb${i}"></i></div>
      <input class="fader h" type="range" min="${FMIN}" max="${FMAX}" step="5" value="${toFader(b.gain)}" data-gain="bus-${i}" aria-label="${BUS[i]} volume" aria-valuetext="${dbText(b.gain)} dB" title="Volume (double-click for 0 dB)">
    </div>
    <output class="db" id="gb${i}">${dbText(b.gain)} dB</output>
    <button class="tog mute" data-mute="bus-${i}" aria-pressed="${b.mute}" title="Mute (M)">M</button>
    <button class="icon-btn sm${fx ? " active" : ""}" data-fx="bus-${i}" aria-label="${BUS[i]} EQ and limiter" title="EQ and limiter (E)">${icon("sliders")}</button>
  </article>`;
}

function renderMixer() {
  $("#strips").innerHTML = preset.graph.strips.map(stripHTML).join("");
  $("#buses").innerHTML = preset.graph.buses.map(laneHTML).join("");
  markSel();
}

// ---------- Routing view ----------
function renderMatrix() {
  const g = preset.graph;
  $("#matrix").innerHTML = `<table class="matrix">
    <caption class="vh">Routing: inputs are rows, outputs are columns</caption>
    <thead><tr><td></td>${BUS.map((b, k) => `<th scope="col">${b}<small title="${esc(preset.outputs[k] || "")}">${esc(shortDev(preset.outputs[k]) || "—")}</small></th>`).join("")}</tr></thead>
    <tbody>${g.strips.map((s, i) => {
      const vb = netIn(i);
      const src = vb ? `VBAN ${vb.name || "any"} :${vb.port}` : shortDev(preset.inputs[i]) || "No input";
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

function streamInHTML(v, k) {
  const issue = inIssue(v, k);
  const id = (f) => `ni${k}-${f}`;
  return `<article class="stream" aria-labelledby="${id("t")}">
    <div class="stream-head"><h4 id="${id("t")}">${esc(v.name || "Any stream")} → ${stripLabel(v.strip)}</h4><span class="pill" id="ns-in-${k}" data-s="waiting">${running ? "Waiting" : "Stopped"}</span>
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
    <div class="stream-head"><h4 id="${id("t")}">${BUS[v.bus]} → ${esc(v.name)} @ ${esc(v.to)}</h4><span class="pill" id="ns-out-${k}" data-s="waiting">${running ? "Waiting" : "Stopped"}</span>
      <button class="icon-btn sm" data-del="out-${k}" aria-label="Remove outgoing stream ${esc(v.name)}" title="Remove">${icon("trash")}</button></div>
    <div class="fields">
      ${fieldHTML(id("bus"), "Sends output", `<select class="input" id="${id("bus")}" data-no="${k}.bus">${busChoices(v.bus)}</select>`)}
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
    `<div class="empty"><strong>No incoming streams</strong><span>Receive audio another computer sends you. Use <em>Find streams</em> to see what is arriving, or add one by hand.</span></div>`;
  $("#net-out").innerHTML = preset.vban_out.length ? preset.vban_out.map(streamOutHTML).join("") :
    `<div class="empty"><strong>No outgoing streams</strong><span>Send any output (A1–B3) to another computer running OpenPotato or another VBAN app.</span></div>`;
  const n = preset.vban_in.length + preset.vban_out.length;
  $("#net-count").hidden = !n;
  $("#net-count").textContent = n;
}

const freeStrip = () => [5, 6, 7, 0, 1, 2, 3, 4].find((i) => !preset.inputs[i] && !netIn(i)) ?? 7;

function addIn(fields = {}) {
  preset.vban_in.push({ strip: freeStrip(), port: 6980, name: "", from: "", jitter_ms: 20, ...fields });
  renderAll();
  restartIfRunning();
  $(`#ni${preset.vban_in.length - 1}-name`)?.focus();
}

let lastNet = new Map(); // "in-0" -> [bytes, time], for bitrate
function drawNet(stats) {
  const now = performance.now();
  for (const n of stats) {
    const key = `${n.dir}-${n.index}`;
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
      (n.dir === "in" ? `<span>${n.late} late</span><span>jitter ${n.jitter_ms.toFixed(2)} ms</span><span>buffer ${n.buffer_ms.toFixed(0)} ms</span>` : "") +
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
    const devs = [...p.inputs, ...p.outputs].filter(Boolean).length;
    const nets = p.vban_in.length + p.vban_out.length;
    return `<div class="preset"><div class="meta"><strong>${esc(n)}</strong><small>${devs} device${devs === 1 ? "" : "s"} · ${nets} network stream${nets === 1 ? "" : "s"} · saved ${new Date(saved[n].at).toLocaleString()}</small></div>
      <div class="row"><button class="btn sm primary" data-load="${esc(n)}">Load</button><button class="btn sm" data-overwrite="${esc(n)}">Update</button>
      <button class="icon-btn sm" data-delete="${esc(n)}" aria-label="Delete preset ${esc(n)}" title="Delete">${icon("trash")}</button></div></div>`;
  }).join("") : `<div class="empty"><strong>No saved presets yet</strong><span>Save one setup for streaming, another for calls, and switch between them here.</span></div>`;
}

async function loadPreset(p, what) {
  try {
    preset = await invoke("normalize", { preset: p });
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

function savePreset(name) {
  const saved = store.get("op.presets", {});
  saved[name] = { at: Date.now(), preset: structuredClone(preset) };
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

// ---------- Effects drawer ----------
function slider(path, text, min, max, step, val, unit, log = false) {
  const id = "fx-" + path.replace(/\./g, "-");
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

function fxHTML(kind, i) {
  if (kind === "strip") {
    const s = preset.graph.strips[i], p = `graph.strips.${i}`;
    return `<section class="fx-sec${s.gate.enabled ? "" : " off"}">${sw(`${p}.gate.enabled`, "Noise gate", s.gate.enabled)}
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
  return `<section class="fx-sec${b.eq.enabled ? "" : " off"}">${sw(`${p}.eq.enabled`, "Equalizer", b.eq.enabled)}
      ${b.eq.bands.map((band, k) => `<div class="band"><h4>${k + 1} · ${names[band.kind] ?? band.kind}</h4>
        ${slider(`${p}.eq.bands.${k}.freq`, "Frequency", 20, 20000, 1, band.freq, "Hz", true)}
        ${slider(`${p}.eq.bands.${k}.gain_db`, "Gain", -18, 18, 0.5, band.gain_db, "dB")}
        ${slider(`${p}.eq.bands.${k}.q`, "Width (Q)", 0.1, 10, 0.05, band.q, "Q")}</div>`).join("")}</section>
    <section class="fx-sec${b.limiter.enabled ? "" : " off"}">${sw(`${p}.limiter.enabled`, "Limiter", b.limiter.enabled)}
      <p class="muted">Stops the output from ever going above the ceiling. Useful before a stream or recording.</p>
      ${slider(`${p}.limiter.ceiling_db`, "Ceiling", -24, 0, 0.5, b.limiter.ceiling_db, "dB")}</section>`;
}

function openFx(kind, i) {
  sel = { kind, i };
  markSel();
  $("#fx-title").textContent = kind === "strip" ? `${stripLabel(i)} · gate and compressor` : `${BUS[i]} · EQ and limiter`;
  $("#fx-body").innerHTML = fxHTML(kind, i);
  openDialog($("#fx"));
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
    if (e.target === d && d.id !== "welcome") d.close(); // backdrop click
    if (e.target.closest("[data-close]")) d.close();
  });
}

// Effect buttons light up while any effect on that channel is on.
function syncFxBadges() {
  preset.graph.strips.forEach((s, i) => $(`[data-fx="strip-${i}"]`)?.classList.toggle("active", s.gate.enabled || s.comp.enabled));
  preset.graph.buses.forEach((b, i) => $(`[data-fx="bus-${i}"]`)?.classList.toggle("active", b.eq.enabled || b.limiter.enabled));
}

// ---------- First-run setup ----------
async function openWelcome() {
  let cables = [];
  try { cables = await invoke("cables"); } catch { /* listed as 0 */ }
  const ins = devices.inputs.filter((n) => !isVirtualDev(n));
  const outs = devices.outputs.filter((n) => !isVirtualDev(n));
  $("#found").textContent = `Found ${devices.inputs.length} input${devices.inputs.length === 1 ? "" : "s"}, ${devices.outputs.length} output${devices.outputs.length === 1 ? "" : "s"} and ${cables.length} virtual cable${cables.length === 1 ? "" : "s"}${cables.length ? ` (${cables.map((c) => c.name).join(", ")})` : ""}.`;
  $("#w-mic").innerHTML = opts(devices.inputs, preset.inputs[0] ?? ins[0], "None");
  $("#w-out").innerHTML = opts(devices.outputs, preset.outputs[0] ?? outs[0], "None");
  $("#w-ncables").textContent = cables.length;
  $("#w-cables").checked = $("#w-send").checked = cables.length > 0;
  $("#w-cables").disabled = $("#w-send").disabled = !cables.length;
  openDialog($("#welcome"));
}

$("#welcome").addEventListener("close", async () => {
  store.set("op.welcomed", true);
  if ($("#welcome").returnValue !== "apply") return;
  preset.inputs[0] = $("#w-mic").value || null;
  preset.outputs[0] = $("#w-out").value || null;
  if ($("#w-cables").checked) {
    try { [preset] = await invoke("auto_assign_cables", { preset }); } catch (e) { toast(`Virtual cables: ${e}`, { kind: "err" }); }
  }
  if ($("#w-send").checked && preset.outputs[HW]) preset.graph.strips[0].routes[HW] = true;
  renderAll();
  await pushGraph();
  toast("Setup done. Press Start (Ctrl+Enter) when you're ready.");
});

// ---------- Views and theme ----------
function showView(v) {
  for (const t of $$('[role="tab"]')) {
    const on = t.dataset.view === v;
    t.setAttribute("aria-selected", on);
    t.tabIndex = on ? 0 : -1;
    $(`#view-${t.dataset.view}`).hidden = !on;
  }
  store.set("op.view", v);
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

function renderAll() { renderMixer(); renderMatrix(); renderNetwork(); renderPresets(); }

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
  const g = toGain(+el.value);
  (kind === "strip" ? preset.graph.strips : preset.graph.buses)[+i].gain = g;
  el.setAttribute("aria-valuetext", `${dbText(g)} dB`);
  $(`#g${kind === "strip" ? "s" : "b"}${i}`).textContent = `${dbText(g)} dB`;
  pushGraph();
}

document.addEventListener("input", (e) => {
  const t = e.target;
  if (t.dataset.gain) setGain(t);
  if (t.dataset.path && t.type === "range") {
    const v = t.hasAttribute("data-log") ? 20 * 1000 ** (+t.value / 1000) : +t.value;
    setPath(t.dataset.path, v);
    $(`#${t.id}-o`).textContent = fmt(v, t.dataset.unit);
    pushGraph();
  }
});

document.addEventListener("dblclick", (e) => {
  const t = e.target.closest("[data-gain]");
  if (t) { t.value = 0; setGain(t); }
});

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
  pushGraph();
}

document.addEventListener("click", async (e) => {
  const t = e.target.closest("button, [data-heard]");
  if (!t) return;
  const d = t.dataset;
  if (d.rt) {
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
  } else if (d.fx) {
    const [kind, i] = d.fx.split("-");
    openFx(kind, +i);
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
    if (p) loadPreset(p.preset, `Loaded "${d.load}"`);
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
  if (d.in !== undefined) { preset.inputs[+d.in] = t.value || null; rerender(); restartIfRunning(); }
  else if (d.out !== undefined) { preset.outputs[+d.out] = t.value || null; rerender(); restartIfRunning(); }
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
    preset = p;
    renderAll();
    await pushGraph();
    await restartIfRunning();
    toast(n ? `Assigned ${n} virtual cable end${n > 1 ? "s" : ""} to In 6–8 and B1–B3.` : "No free virtual cables found. Install VB-Cable or similar, then try again.");
  } catch (e) { toast(`Cable scan failed: ${e}`, { kind: "err" }); }
});

$("#add-in").addEventListener("click", () => addIn());
$("#add-out").addEventListener("click", () => {
  preset.vban_out.push({ bus: HW, to: "127.0.0.1:6980", name: "OpenPotato", format: "int16", channels: 2 });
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
    drawHeard(await invoke("vban_scan", { port }), `No VBAN streams arrived on port ${port}.`);
  } catch (err) {
    const st = await invoke("status").catch(() => null);
    const mine = (st?.heard ?? []).filter((h) => h.port === port);
    if (mine.length) drawHeard(mine);
    else drawHeard([], `Port ${port} is busy${running ? " (this session may be using it; its streams appear here as they arrive)" : ""}: ${err}`);
  }
  btn.disabled = false;
  btn.lastElementChild.textContent = "Listen";
});

const copy = async (text, what) => {
  try { await navigator.clipboard.writeText(text); toast(`${what} copied`); }
  catch { toast("Copy failed; select the text and press Ctrl+C.", { kind: "err" }); }
};
$("#copy-ip").addEventListener("click", () => copy($("#my-ip").textContent, "Address"));
$("#copy-fw").addEventListener("click", () => copy($("#fw-cmd").textContent, "Command"));
$("#copy-json").addEventListener("click", () => copy(JSON.stringify(preset, null, 2), "Preset JSON"));

$("#save-form").addEventListener("submit", (e) => {
  e.preventDefault();
  const name = $("#save-name").value.trim();
  if (!name) return;
  const exists = name in store.get("op.presets", {});
  savePreset(name);
  $("#save-name").value = "";
  toast(exists ? `Updated "${name}"` : `Saved "${name}"`);
});

$("#export").addEventListener("click", () => {
  const a = document.createElement("a");
  a.href = URL.createObjectURL(new Blob([JSON.stringify(preset, null, 2)], { type: "application/json" }));
  a.download = "openpotato-preset.json";
  a.click();
  setTimeout(() => URL.revokeObjectURL(a.href), 1000);
});

$("#import-file").addEventListener("change", async (e) => {
  const f = e.target.files[0];
  e.target.value = "";
  if (!f) return;
  let p;
  try { p = JSON.parse(await f.text()); } catch { toast(`${f.name} is not valid JSON.`, { kind: "err" }); return; }
  loadPreset(p, `Imported ${f.name}`);
});

$("#reset").addEventListener("click", async () => {
  if (!(await confirmDialog("Reset to defaults?", "This clears every device choice, route, effect and network stream in the current setup. Saved presets are kept.", "Reset"))) return;
  const before = structuredClone(preset);
  await loadPreset({}, "Setup reset to defaults");
  toast("Changed your mind?", { action: "Undo reset", onAction: () => loadPreset(before, "Previous setup restored"), ms: 8000 });
});
$("#rerun-setup").addEventListener("click", openWelcome);

// Shortcuts. Single keys are ignored while typing or when a dialog is open.
document.addEventListener("keydown", (e) => {
  const k = e.key.toLowerCase();
  if (e.ctrlKey && k === "enter") { e.preventDefault(); toggleEngine(); return; }
  if (e.ctrlKey && k === "s") { e.preventDefault(); showView("presets"); $("#save-name").focus(); return; }
  const typing = e.target.closest('input:not([type="range"]):not([type="checkbox"]), select, textarea');
  if (typing || e.ctrlKey || e.altKey || e.metaKey || $("dialog[open]")) return;
  if ("1234".includes(k) && k) showView(VIEWS[+k - 1]);
  else if (k === "?") openDialog($("#keys"));
  else if (k === "t") toggleTheme();
  else if (k === "m") toggleMute(sel.kind, sel.i);
  else if (k === "s" && sel.kind === "strip") toggleSolo(sel.i);
  else if (k === "e") openFx(sel.kind, sel.i);
});

// ---------- Meters ----------
// Peaks arrive as linear values since the last poll. Display range -60..+3 dBFS, with a
// 24 dB/s fall and a 1.5 s peak hold, like a hardware desk.
const levelFrac = (v) => (v <= 0.001 ? 0 : Math.min(1, Math.max(0, (20 * Math.log10(v) + 60) / 63)));
const shown = new Float32Array(16), held = new Float32Array(16), heldAt = new Float64Array(16);
let lastFrame = performance.now();

function drawMeter(slot, v, cover, hold, horizontal) {
  const now = performance.now();
  const f = levelFrac(v);
  const fall = ((now - lastFrame) / 1000) * (24 / 63);
  shown[slot] = Math.max(f, shown[slot] - fall);
  if (f >= held[slot] || now - heldAt[slot] > 1500) { held[slot] = f; heldAt[slot] = now; }
  if (!cover) return;
  cover.style.transform = horizontal ? `scaleX(${1 - shown[slot]})` : `scaleY(${1 - shown[slot]})`;
  hold.style.setProperty("--h", held[slot]);
  hold.style.opacity = held[slot] > 0.01 ? ".85" : "0";
}

async function meterLoop() {
  try {
    const m = await invoke("meters");
    m.strips.forEach((v, i) => {
      drawMeter(i, v, $(`#ms${i}`), $(`#hs${i}`), false);
      if (v >= 1) $(`#cs${i}`)?.classList.add("on");
      $(`#row${i}`)?.style.setProperty("--lvl", shown[i].toFixed(2));
    });
    m.buses.forEach((v, i) => drawMeter(8 + i, v, $(`#mb${i}`), $(`#hb${i}`), true));
    lastFrame = performance.now();
  } catch { /* engine not ready */ }
  setTimeout(meterLoop, running ? 50 : 200);
}

async function statusLoop() {
  try {
    const st = await invoke("status");
    $("#my-ip").textContent = st.local_ip ?? "not on a network";
    if (st.running) drawNet(st.net);
    if (st.running && st.heard.length && !$("#heard")._list) drawHeard(st.heard);
  } catch { /* ignore; next tick retries */ }
  setTimeout(statusLoop, 500);
}

// ---------- Start-up ----------
(async () => {
  applyTheme(store.get("op.theme", null));
  matchMedia("(prefers-color-scheme: light)").addEventListener("change", () => applyTheme(store.get("op.theme", null)));
  try { preset = await invoke("normalize", { preset: store.get("op.session", {}) }); }
  catch { preset = await invoke("normalize", { preset: {} }); } // a corrupt saved session starts fresh
  try { devices = await invoke("devices"); }
  catch (e) { toast(`Could not list audio devices: ${e}`, { kind: "err" }); }
  showView(store.get("op.view", "mixer"));
  setState("stopped", "Stopped");
  renderAll();
  drawHeard([], "Press Listen to look for streams.");
  await pushGraph();
  meterLoop();
  statusLoop();
  if (!store.get("op.welcomed", false)) openWelcome();
})();
