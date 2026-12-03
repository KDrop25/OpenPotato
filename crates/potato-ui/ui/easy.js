// Easy mode: plain words over the same session the console (Advanced mode) edits.
// Loaded after app.js and uses its globals (preset, devices, running, helpers).
"use strict";

let mode = store.get("op.mode", "easy") === "advanced" ? "advanced" : "easy";
document.body.dataset.mode = mode;
let apps = [], media = [];
let cableIn = new Map(); // virtual cable playback name -> capture name
let addingSecond = false; // "Also play on another device" picked but no device yet
let pollTimer, pollTick = 0, pollErr = "";

function setMode(m) {
  mode = m;
  store.set("op.mode", m);
  document.body.dataset.mode = m;
  syncModeButton();
  renderAll();
  if (m === "easy") easyPoll();
}
const syncModeButton = () => ($("#mode").innerHTML = mode === "easy"
  ? `${icon("mixer")}<span>Advanced mixer</span>` : `${icon("easy")}<span>Easy mode</span>`);

// The user never sees routes here: the mic and any virtual input with a cable play on the
// chosen devices. Other routes are left alone.
function easyRoutes() {
  for (const i of [0, 5, 6, 7]) {
    if (i && !preset.inputs[i]) continue;
    for (const b of [0, 1]) if (preset.outputs[b]) preset.graph.strips[i].routes[b] = true;
  }
}

// ---------- Rendering ----------
const easyField = (id, text, control) => `<div class="field"><label for="${id}">${text}</label>${control}</div>`;

function volRow(kind, i, name) {
  const o = (kind === "strip" ? preset.graph.strips : preset.graph.buses)[i];
  const id = `e-g-${kind}-${i}`;
  return `<div class="e-vol">
    <label for="${id}">${name}</label><output data-db="${kind}-${i}">${dbText(o.gain)} dB</output>
    <input type="range" id="${id}" min="${FMIN}" max="${FMAX}" step="5" value="${toFader(o.gain)}" data-gain="${kind}-${i}" aria-valuetext="${dbText(o.gain)} dB" title="Double-click for 0 dB">
    <button class="tog mute e-mute" data-mute="${kind}-${i}" aria-pressed="${o.mute}" aria-label="Mute ${name.toLowerCase()}">Mute</button>
    <div class="hmeter" aria-hidden="true"><i class="cover" data-lvl="${kind === "strip" ? i : 8 + i}"></i></div>
  </div>`;
}

const toneRow = (kind, i, name) => `<div class="e-tone" role="group" aria-label="${name}">${toneSliders(kind, i, "e")}</div>`;

function renderEasy() {
  if (!preset) return;
  $("#e-mic").innerHTML =
    easyField("e-in-0", "Device", `<select class="input" id="e-in-0" data-ein="0">${opts(devices.inputs, preset.inputs[0], "No microphone")}</select>`) +
    volRow("strip", 0, "Volume") + toneRow("strip", 0, "Microphone tone");
  const second = preset.outputs[1] || addingSecond;
  $("#e-out").innerHTML =
    easyField("e-out-0", "Headphones or speakers", `<select class="input" id="e-out-0" data-eout="0">${opts(devices.outputs, preset.outputs[0], "Choose a device")}</select>`) +
    volRow("bus", 0, "Volume") + toneRow("bus", 0, "Sound tone") +
    (second
      ? `<div class="e-second">${easyField("e-out-1", "Also play on", `<div class="row"><select class="input" id="e-out-1" data-eout="1">${opts(devices.outputs, preset.outputs[1], "Choose a device")}</select>
          <button class="icon-btn" id="e-del2" aria-label="Stop playing on a second device" title="Remove">${icon("x")}</button></div>`)}
          ${volRow("bus", 1, "Second device volume")}</div>`
      : `<button class="btn e-add" id="e-add2">${icon("plus")}<span>Also play on another device</span></button>`);
  renderApps(true);
  renderMedia(true);
  syncPower();
}

function syncPower() {
  const b = $("#e-power");
  if (!b) return;
  b.setAttribute("aria-pressed", String(running));
  $("#e-power-text").textContent = running ? "Audio is on" : "Audio is off";
  const st = $("#state").dataset.state;
  $("#e-power-sub").textContent = st === "starting" ? "Starting…" : running ? $("#state-text").textContent.replace(/^Running · /, "Playing at ")
    : st === "error" ? "Couldn't start. Check your devices." : "Turn on to start";
}

function drawEasyMeters() {
  if (mode !== "easy") return;
  for (const c of $$("#view-easy [data-lvl]")) c.style.transform = `scaleX(${1 - shown[+c.dataset.lvl]})`;
}

// "Plays on" choices; virtual cables that feed an OpenPotato input are named after it.
function playsOn(cur) {
  const name = (n) => {
    const k = preset.inputs.indexOf(cableIn.get(n));
    return k >= HW ? `OpenPotato (In ${k + 1})` : n;
  };
  const list = cur && !devices.outputs.includes(cur) ? [cur, ...devices.outputs] : devices.outputs;
  return `<option value="">Default device</option>` +
    list.map((n) => `<option value="${esc(n)}"${n === cur ? " selected" : ""}>${esc(name(n))}</option>`).join("");
}

const pct = (v) => `${Math.round(v * 100)}%`;

// Rebuild rows only when the set of apps changes; otherwise update in place so a slider
// being dragged or a menu being used is never replaced under the pointer.
let appsSig = "";
function renderApps(force) {
  const box = $("#e-apps");
  const list = [...apps].sort((a, b) => b.music - a.music || a.name.localeCompare(b.name));
  const sig = JSON.stringify([list.map((a) => [a.pid, a.name, a.music]), devices.outputs, preset.inputs]);
  if (force || sig !== appsSig) {
    appsSig = sig;
    const focus = document.activeElement?.id;
    box.innerHTML = list.length ? list.map((a) => `<div class="e-app">
      <div class="e-app-head"><strong>${esc(a.name)}</strong>${a.music ? `<span class="chip">${icon("music")}Music</span>` : ""}</div>
      <div class="hmeter" aria-hidden="true"><i class="cover" data-apeak="${a.pid}"></i></div>
      <label class="vh" for="ea-v-${a.pid}">${esc(a.name)} volume</label>
      <input type="range" id="ea-v-${a.pid}" min="0" max="100" step="1" data-av="${a.pid}">
      <button class="tog mute e-mute" id="ea-m-${a.pid}" data-am="${a.pid}" aria-label="Mute ${esc(a.name)}">Mute</button>
      <div class="field e-plays"><label for="ea-d-${a.pid}">Plays on</label><select class="input" id="ea-d-${a.pid}" data-ad="${a.pid}">${playsOn(a.device)}</select></div>
    </div>`).join("")
      : `<div class="empty"><strong>No apps are playing sound</strong><span>Start music, a video or a call and it shows up here.</span></div>`;
    if (focus) document.getElementById(focus)?.focus();
  }
  for (const a of list) {
    const v = $(`[data-av="${a.pid}"]`), m = $(`[data-am="${a.pid}"]`), d = $(`[data-ad="${a.pid}"]`);
    if (!v) continue;
    $(`[data-apeak="${a.pid}"]`).style.transform = `scaleX(${1 - levelFrac(a.peak)})`;
    if (v !== document.activeElement) v.value = Math.round(a.volume * 100);
    v.setAttribute("aria-valuetext", pct(a.volume));
    m.setAttribute("aria-pressed", String(a.muted));
    if (d !== document.activeElement) d.value = a.device ?? "";
  }
}

let mediaSig = "";
function renderMedia(force) {
  const sig = JSON.stringify(media);
  if (!force && sig === mediaSig) return;
  mediaSig = sig;
  const focus = document.activeElement?.id;
  const btn = (k, m, cmd, ic, text, cls = "") => `<button class="icon-btn e-mc${cls}" id="mc-${k}-${cmd}" data-mc="${k}" data-cmd="${cmd}" aria-label="${text}" title="${text}">${icon(ic)}</button>`;
  $("#e-media").innerHTML = media.length ? media.slice(0, 3).map((m, k) => `<div class="e-media">
      <div class="meta"><strong>${esc(m.title || "Unknown title")}</strong><span>${esc(m.artist || "Unknown artist")}</span><small>${esc(m.app)}</small></div>
      <div class="row" role="group" aria-label="${esc(m.title || m.app)} controls">
        ${btn(k, m, "prev", "prev", "Previous")}${btn(k, m, "play_pause", m.playing ? "pause" : "play", m.playing ? "Pause" : "Play", " primary")}${btn(k, m, "next", "next", "Next")}
      </div></div>`).join("")
    : `<div class="empty"><strong>Nothing is playing</strong><span>Music and videos from apps like Spotify or your browser show up here.</span></div>`;
  if (focus) document.getElementById(focus)?.focus();
}

// ---------- Polling ----------
async function easyPoll() {
  clearTimeout(pollTimer);
  if (mode === "easy" && !document.hidden && preset) {
    const quiet = (e) => { if (`${e}` !== pollErr) { pollErr = `${e}`; toast(`Couldn't read what's playing: ${e}`, { kind: "err" }); } };
    try { apps = await invoke("apps"); renderApps(); } catch (e) { quiet(e); }
    if (pollTick++ % 2 === 0) try { media = await invoke("media"); renderMedia(); } catch (e) { quiet(e); }
  }
  pollTimer = setTimeout(easyPoll, 500); // ponytail: app peaks refresh at 2 Hz; faster needs a peaks-only command
}

const tryInvoke = (cmd, args, what) => invoke(cmd, args).catch((e) => { toast(`${what}: ${e}`, { kind: "err" }); throw e; });

// ---------- Events ----------
$("#mode").addEventListener("click", () => setMode(mode === "easy" ? "advanced" : "easy"));
$("#e-power").addEventListener("click", toggleEngine);
document.addEventListener("visibilitychange", () => { if (!document.hidden) easyPoll(); });

$("#view-easy").addEventListener("change", async (e) => {
  const t = e.target, d = t.dataset;
  if (d.ein !== undefined || d.eout !== undefined) {
    if (d.ein !== undefined) preset.inputs[+d.ein] = t.value || null;
    else { preset.outputs[+d.eout] = t.value || null; if (d.eout === "1") addingSecond = false; }
    easyRoutes();
    rerender();
    await pushGraph();
    restartIfRunning();
  } else if (d.ad) {
    const a = apps.find((x) => x.pid === +d.ad);
    if (a) a.device = t.value || null;
    tryInvoke("set_app_device", { pid: +d.ad, device: t.value || null }, "Couldn't move the app").catch(() => {});
  }
});

$("#view-easy").addEventListener("input", (e) => {
  const pid = e.target.dataset.av;
  if (!pid) return;
  const volume = +e.target.value / 100;
  const a = apps.find((x) => x.pid === +pid);
  if (a) a.volume = volume;
  e.target.setAttribute("aria-valuetext", pct(volume));
  tryInvoke("set_app_volume", { pid: +pid, volume }, "Couldn't change the app volume").catch(() => {});
});

$("#view-easy").addEventListener("click", async (e) => {
  const t = e.target.closest("button");
  if (!t) return;
  if (t.id === "e-add2") {
    addingSecond = true;
    renderEasy();
    $("#e-out-1").focus();
  } else if (t.id === "e-del2") {
    addingSecond = false;
    preset.outputs[1] = null;
    rerender();
    await pushGraph();
    restartIfRunning();
    $("#e-add2")?.focus();
  } else if (t.dataset.am) {
    const a = apps.find((x) => x.pid === +t.dataset.am);
    if (!a) return;
    a.muted = !a.muted;
    t.setAttribute("aria-pressed", String(a.muted));
    tryInvoke("set_app_mute", { pid: a.pid, muted: a.muted }, "Couldn't mute the app").catch(() => {});
  } else if (t.dataset.mc) {
    const m = media[+t.dataset.mc];
    if (!m) return;
    try { await tryInvoke("media_cmd", { id: m.id, cmd: t.dataset.cmd }, "Couldn't control playback"); } catch { return; }
    setTimeout(async () => { try { media = await invoke("media"); renderMedia(); } catch { /* next poll */ } }, 300);
  }
});

async function initEasy() {
  syncModeButton();
  try { cableIn = new Map((await invoke("cables")).map((c) => [c.playback, c.capture])); } catch { /* names stay plain */ }
  renderEasy();
  easyPoll();
}
