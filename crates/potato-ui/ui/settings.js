// Global keyboard shortcuts and the phone remote. Loaded after app.js and easy.js.
"use strict";

// ---------- Shortcut model ----------
const STEP = 20; // fader units (0.1 dB), so 2 dB
const VOL_KEYS = { AudioVolumeUp: "up", AudioVolumeDown: "down", AudioVolumeMute: "mute" };
const LONE_OK = /^(AudioVolume(Up|Down|Mute)|Media(PlayPause|TrackNext|TrackPrevious|Stop))$/; // may be bound without a modifier
const MODS = { Control: "Ctrl", Alt: "Alt", Shift: "Shift", Meta: "Super" };
const ACTIONS = {
  mute: "Mute on/off", up: "Volume up (+2 dB)", down: "Volume down (−2 dB)", solo: "Solo on/off",
  play_pause: "Play / pause", next: "Next track", prev: "Previous track", toggle: "Turn audio on/off",
};
const actionsFor = (t) => (t === "audio" ? ["toggle"] : t === "media" ? ["play_pause", "next", "prev"]
  : t.startsWith("strip") ? ["mute", "up", "down", "solo"] : ["mute", "up", "down"]);

const RATES = [[0, "Same as my devices"], [48000, "48 kHz"], [96000, "96 kHz (high quality)"], [192000, "192 kHz (highest)"]];
let hk = { enabled: false, volKeys: false, volTarget: "bus-0", binds: [], ...store.get("op.hotkeys", {}) };
let hkFailed = new Map(); // accel -> error from the backend
let hkErr = {}; // "bind-3" | "vol" -> validation message
let recording = null; // index of the bind being recorded

const chName = (t) => {
  const [kind, i] = t.split("-");
  const dev = kind === "strip" ? stripUsed(+i) && stripName(+i) : busUsed(+i) && busName(+i);
  return `${label(kind, +i)}${dev ? ` · ${dev}` : ""}`;
};
const channelTargets = () => [...preset.graph.strips.map((_, i) => `strip-${i}`), ...BUS.map((_, i) => `bus-${i}`)];
const targetOpts = (cur, all) => (all ? ["audio", "media"] : []).concat(channelTargets()).map((t) =>
  `<option value="${t}"${t === cur ? " selected" : ""}>${esc(t === "audio" ? "Audio on/off" : t === "media" ? "Media player" : chName(t))}</option>`).join("");

const KEY_NAMES = { AudioVolumeUp: "Volume up", AudioVolumeDown: "Volume down", AudioVolumeMute: "Volume mute",
  MediaPlayPause: "Play/Pause", MediaTrackNext: "Next track", MediaTrackPrevious: "Previous track", MediaStop: "Stop", Space: "Space" };
const prettyAccel = (a) => a.split("+").map((p) => KEY_NAMES[p] ?? p.replace(/^(Key|Digit)/, "").replace(/^Arrow/, "")).join(" + ");

// KeyboardEvent -> "Ctrl+Alt+KeyM" (global-hotkey format). null while only modifiers are down.
function accelOf(e) {
  if (e.key in MODS || /^(Control|Alt|Shift|Meta|OS)(Left|Right)?$/.test(e.code)) return null;
  const mods = [e.ctrlKey && "Ctrl", e.altKey && "Alt", e.shiftKey && "Shift", e.metaKey && "Super"].filter(Boolean);
  return [...mods, e.code].join("+");
}

function accelIssue(accel, k) {
  if (!accel.includes("+") && !LONE_OK.test(accel)) return "Add Ctrl, Alt, Shift or Win, so the key still types normally.";
  if (hk.binds.some((b, j) => j !== k && b.accel === accel)) return `${prettyAccel(accel)} is already used by another shortcut.`;
  if (hk.volKeys && accel in VOL_KEYS) return "The volume keys option already uses this key.";
  return "";
}

// ---------- Shortcut dialog ----------
function hotkeysHTML() {
  const err = (key) => (hkErr[key] ? `<span class="err" role="alert">${esc(hkErr[key])}</span>` : "");
  const fail = (a) => (a && hkFailed.has(a) ? `<span class="err" role="alert">Couldn't use ${esc(prettyAccel(a))}: ${esc(hkFailed.get(a))}</span>` : "");
  const volFail = hk.volKeys ? Object.keys(VOL_KEYS).map(fail).join("") : "";
  return `<h3>Keyboard shortcuts</h3>
    <label class="switch"><span>Global keyboard shortcuts</span><input type="checkbox" role="switch" id="hk-on"${hk.enabled ? " checked" : ""}></label>
    <p class="muted">They work even while OpenPotato is in the background.${hk.enabled ? "" : " Turn this on to use the shortcuts below."}</p>
    <div class="hk-sec">
      <label class="switch"><span>Use keyboard volume keys for OpenPotato</span><input type="checkbox" role="switch" id="hk-vol"${hk.volKeys ? " checked" : ""}></label>
      <div class="field"><label for="hk-vt">Volume keys control</label><select class="input" id="hk-vt">${targetOpts(hk.volTarget, false)}</select></div>
      <p class="hint">While this is on, the volume keys change OpenPotato instead of the Windows volume.</p>
      ${err("vol")}${volFail}
    </div>
    <h3>Your shortcuts</h3>
    ${hk.binds.length ? `<div class="hk-list">${hk.binds.map((b, k) => `<div class="hk-row">
      <div class="field"><label for="hk-t${k}">Control</label><select class="input" id="hk-t${k}" data-hkt="${k}">${targetOpts(b.target, true)}</select></div>
      <div class="field"><label for="hk-a${k}">Action</label><select class="input" id="hk-a${k}" data-hka="${k}">${actionsFor(b.target).map((a) => `<option value="${a}"${a === b.action ? " selected" : ""}>${ACTIONS[a]}</option>`).join("")}</select></div>
      <div class="field"><label for="hk-k${k}">Keys</label><button class="keycap${recording === k ? " rec" : ""}${b.accel ? "" : " none"}" id="hk-k${k}" data-rec="${k}" aria-describedby="hk-k${k}-h">${recording === k ? "Press keys…" : b.accel ? esc(prettyAccel(b.accel)) : "Click to set"}</button><span class="vh" id="hk-k${k}-h">Press to record a new key combination. Escape cancels.</span></div>
      <button class="icon-btn" data-hkdel="${k}" aria-label="Remove shortcut ${k + 1}" title="Remove">${icon("trash")}</button>
      ${err(`bind-${k}`)}${fail(b.accel)}
    </div>`).join("")}</div>`
      : `<div class="empty"><strong>No shortcuts yet</strong><span>For example: Ctrl + Alt + M to mute your microphone from any app.</span></div>`}
    <div class="row"><button class="btn" id="hk-add">${icon("plus")}<span>Add shortcut</span></button></div>
    <h3 class="set-h">Audio quality</h3>
    <div class="row wrap"><label for="set-rate">Mixing rate</label>
      <select id="set-rate" class="input">${RATES.map(([v, t]) => `<option value="${v}"${(preset.sample_rate ?? 0) === v ? " selected" : ""}>${t}</option>`).join("")}</select></div>
    <p class="hint">OpenPotato mixes and sends network audio at this rate. Each device keeps the highest rate Windows runs it at (Sound settings, device, Advanced) and is converted, so any choice works with any device.</p>
    <h3 class="set-h">Window</h3>
    <label class="switch"><span>Keep running in the tray when I close the window</span><input type="checkbox" role="switch" id="set-tray"${store.get("op.tray", true) ? " checked" : ""}></label>
    <p class="hint">Audio keeps playing; click the OpenPotato icon near the clock to open it again, or right-click it to quit.</p>
    <h3 class="set-h">PC sound</h3>
    ${pcSound.auto === null ? "" : `<label class="switch"><span>Start OpenPotato when I sign in</span><input type="checkbox" role="switch" id="set-auto"${pcSound.auto ? " checked" : ""}></label>
    <p class="hint">While OpenPotato is your PC's sound device, PC sound only plays while it runs.</p>`}
    ${pcSound.st ? `<p class="muted">Windows plays through <strong>${esc(pcSound.st.playback ?? "unknown")}</strong> and records from <strong>${esc(pcSound.st.recording ?? "unknown")}</strong>.</p>` : ""}
    <div class="row wrap"><button class="btn" id="set-restore"${pcSound.st && !pcSound.st.saved_playback && !pcSound.st.saved_recording ? " disabled" : ""}>Restore my previous sound devices</button>
      <span class="muted">Puts back the speakers and microphone Windows used before OpenPotato.</span></div>
    <h3 class="set-h">Setup</h3>
    <div class="row"><button class="btn" data-setup>Run setup again</button><span class="muted">Walks through devices, cables, network and shortcuts.</span></div>
    <h3 class="set-h">Config file</h3>
    <div class="row wrap"><button class="btn" data-cfg="export">Export config</button><button class="btn" data-cfg="import">Import config</button><button class="btn" data-migrate>Move from VoiceMeeter…</button>
      <span class="muted">Moves your setup, saved presets and shortcuts to another PC. Import also reads VoiceMeeter settings files (.xml).</span></div>`;
}

// Autostart and Windows default devices; read fresh each time Settings opens.
let pcSound = { auto: null, st: null };
async function loadPcSound() {
  const [auto, st] = await Promise.all([invoke("get_autostart").catch(() => null), invoke("default_status").catch(() => null)]);
  pcSound = { auto, st };
  renderHotkeys();
}

function renderHotkeys() {
  const d = $("#hotkeys");
  if (!d.open) return;
  const id = document.activeElement?.id;
  $("#hk-body").innerHTML = hotkeysHTML();
  if (id) document.getElementById(id)?.focus();
}

async function applyHotkeys() {
  store.set("op.hotkeys", hk);
  const accels = hk.enabled
    ? [...new Set([...hk.binds.map((b) => b.accel).filter(Boolean), ...(hk.volKeys ? Object.keys(VOL_KEYS) : [])])] : [];
  hkFailed = new Map();
  try {
    const r = await invoke("set_hotkeys", { accels });
    for (const f of r?.failed ?? []) hkFailed.set(f.accel, f.error);
    if (hkFailed.size && !$("#hotkeys").open) toast(`${hkFailed.size} keyboard shortcut${hkFailed.size > 1 ? "s" : ""} could not be set. Open Keyboard shortcuts to see why.`, { kind: "err" });
  } catch (e) { toast(`Keyboard shortcuts: ${e}`, { kind: "err" }); }
  renderHotkeys();
}

const hkBody = $("#hk-body");
hkBody.addEventListener("change", (e) => {
  const t = e.target, d = t.dataset;
  if (t.id === "hk-on") hk.enabled = t.checked;
  else if (t.id === "hk-vt") hk.volTarget = t.value;
  else if (t.id === "hk-vol") {
    const clash = t.checked && hk.binds.find((b) => b.accel in VOL_KEYS);
    hkErr.vol = clash ? `${prettyAccel(clash.accel)} is used by one of your shortcuts. Remove it first.` : "";
    hk.volKeys = t.checked && !clash;
  } else if (d.hkt) {
    const b = hk.binds[+d.hkt];
    b.target = t.value;
    if (!actionsFor(b.target).includes(b.action)) b.action = actionsFor(b.target)[0];
  } else if (d.hka) hk.binds[+d.hka].action = t.value;
  else if (t.id === "set-tray") {
    store.set("op.tray", t.checked);
    invoke("set_close_to_tray", { on: t.checked }).catch(() => {});
    return;
  } else if (t.id === "set-rate") {
    preset.sample_rate = +t.value;
    restartIfRunning();
    toast(`Mixing rate: ${t.selectedOptions[0].textContent}`);
    return;
  } else if (t.id === "set-auto") {
    invoke("set_autostart", { on: t.checked }).then(() => (pcSound.auto = t.checked))
      .catch((err) => { t.checked = !t.checked; toast(`Couldn't change start at sign-in: ${err}`, { kind: "err" }); });
    return;
  } else return;
  applyHotkeys();
});

hkBody.addEventListener("click", async (e) => {
  const t = e.target.closest("button");
  if (!t) return;
  if (t.id === "hk-add") {
    hk.binds.push({ target: "strip-0", action: "mute", accel: "" });
    recording = hk.binds.length - 1;
    renderHotkeys();
    $(`#hk-k${recording}`).focus();
  } else if (t.dataset.rec) {
    recording = recording === +t.dataset.rec ? null : +t.dataset.rec;
    renderHotkeys();
  } else if (t.id === "set-restore") {
    t.disabled = true;
    const r = await Promise.allSettled([invoke("restore_default_playback"), invoke("restore_default_recording")]);
    const bad = r.find((x) => x.status === "rejected");
    toast(bad ? `Couldn't restore everything: ${bad.reason}` : "Your previous speakers and microphone are back as the Windows defaults.", { kind: bad ? "err" : "" });
    await loadPcSound();
    $("#set-restore")?.focus();
  } else if (t.dataset.hkdel) {
    hk.binds.splice(+t.dataset.hkdel, 1);
    hkErr = {};
    recording = null;
    applyHotkeys();
    ($("[data-hkdel]") ?? $("#hk-add")).focus();
  }
});

hkBody.addEventListener("keydown", (e) => {
  const k = e.target.dataset?.rec;
  if (k === undefined || recording !== +k) return;
  if (e.key === "Tab") { recording = null; renderHotkeys(); return; }
  e.preventDefault();
  e.stopPropagation(); // keep app shortcuts (Ctrl+Enter, ?) out of the recording
  if (e.key === "Escape") { recording = null; renderHotkeys(); return; }
  const accel = accelOf(e);
  if (!accel) { e.target.textContent = `${[e.ctrlKey && "Ctrl", e.altKey && "Alt", e.shiftKey && "Shift", e.metaKey && "Win"].filter(Boolean).join(" + ")} + …`; return; }
  const issue = accelIssue(accel, +k);
  hkErr[`bind-${k}`] = issue;
  recording = null;
  if (!issue) hk.binds[+k].accel = accel;
  applyHotkeys();
});
// Leaving the key field ends recording. Checked after the move, since a re-render refocuses the same field.
hkBody.addEventListener("focusout", () => setTimeout(() => {
  if (recording !== null && document.activeElement?.dataset?.rec != recording) { recording = null; renderHotkeys(); }
}));
$("#hotkeys").addEventListener("cancel", (e) => { if (recording !== null) e.preventDefault(); }); // Esc ends recording, not the dialog
$("#hotkeys").addEventListener("close", () => { recording = null; });

// ---------- Running actions (hotkeys and phone) ----------
const channel = (kind, i) => (kind === "strip" ? preset.graph.strips : preset.graph.buses)[i];
function setMute(kind, i, on) { if (channel(kind, i).mute !== on) toggleMute(kind, i); }

function runAction(target, action) {
  if (target === "audio") return toggleEngine();
  if (target === "media") return invoke("media_cmd", { id: null, cmd: action }).catch((e) => toast(`Media: ${e}`, { kind: "err" }));
  const [kind, n] = target.split("-");
  const i = +n;
  if (!channel(kind, i)) return;
  if (action === "mute") toggleMute(kind, i);
  else if (action === "solo" && kind === "strip") toggleSolo(i);
  else if (action === "up" || action === "down") {
    const v = Math.max(FMIN, Math.min(FMAX, toFader(channel(kind, i).gain) + (action === "up" ? STEP : -STEP)));
    setLevel(kind, i, toGain(v));
  }
}

function onHotkey(accel) {
  if (!hk.enabled || !preset) return;
  if (hk.volKeys && VOL_KEYS[accel]) runAction(hk.volTarget, VOL_KEYS[accel]);
  for (const b of hk.binds) if (b.accel === accel) runAction(b.target, b.action);
}

// Phone actions are network input: check every field before touching the session.
function onRemote(a) {
  if (!a || typeof a !== "object" || !preset) return;
  const [kind, what] = String(a.type).split("_");
  const okI = Number.isInteger(a.i) && a.i >= 0 && a.i < 8;
  if (a.type === "audio") { if (typeof a.on === "boolean" && a.on !== running) toggleEngine(); }
  else if ((kind === "strip" || kind === "bus") && okI && what === "gain" && Number.isFinite(a.db)) {
    setLevel(kind, a.i, a.db <= -60 ? 0 : 10 ** (Math.min(6, a.db) / 20));
  } else if ((kind === "strip" || kind === "bus") && okI && what === "mute" && typeof a.on === "boolean") setMute(kind, a.i, a.on);
}

async function eventLoop() {
  try {
    for (const ev of await invoke("poll_events")) {
      if (ev.kind === "hotkey") onHotkey(ev.accel);
      else if (ev.kind === "remote") onRemote(ev.action);
      else if (ev.kind === "tray") (ev.action === "toggle" ? toggleEngine() : restartEngine());
    }
  } catch { /* backend busy; next tick */ }
  setTimeout(eventLoop, 100);
}

// ---------- Phone remote ----------
const OFF = { running: false, url: "", qr_svg: "", clients: 0 };
let remote = { enabled: false, port: 8686, ...store.get("op.remote", {}) };
let remoteInfo = OFF;

function renderRemote() {
  $("#rm-on").checked = remoteInfo.running;
  $("#rm-port").value = remote.port;
  $("#rm-live").hidden = !remoteInfo.running;
  $("#rm-qr").innerHTML = remoteInfo.qr_svg; // trusted: generated by our own backend
  $("#rm-url").textContent = remoteInfo.url;
  const n = remoteInfo.clients;
  $("#rm-clients").textContent = n ? `${n} phone${n > 1 ? "s" : ""} connected` : "Waiting for a phone to connect…";
}

async function setRemote(on) {
  remote.enabled = on;
  try {
    if (on) remoteInfo = await invoke("remote_start", { port: remote.port, bind: preset?.bind_ip ?? "" });
    else { await invoke("remote_stop"); remoteInfo = OFF; }
  } catch (e) {
    toast(`Phone remote: ${e}`, { kind: "err" });
    remote.enabled = false;
    remoteInfo = OFF;
  }
  store.set("op.remote", remote);
  renderRemote();
}

const dbOf = (g) => (g <= 0 ? -60 : Math.round(200 * Math.log10(g)) / 10);
function mixerState() {
  const inUse = (kind, i) => (kind === "strip" ? stripUsed(i) : busUsed(i));
  const ch = (kind, i) => {
    const o = channel(kind, i);
    return { i, label: label(kind, i), name: kind === "strip" ? stripName(i) : busName(i), db: dbOf(o.gain), mute: o.mute,
      level: +shown[kind === "strip" ? i : 8 + i].toFixed(2) };
  };
  return {
    running,
    strips: preset.graph.strips.map((_, i) => i).filter((i) => inUse("strip", i)).map((i) => ch("strip", i)),
    buses: BUS.map((_, i) => i).filter((i) => inUse("bus", i)).map((i) => ch("bus", i)),
    names: { strips: preset.graph.strips.map((_, i) => ch("strip", i).name), buses: BUS.map((_, i) => ch("bus", i).name) },
  };
}

function publishLoop() {
  if (remoteInfo.running && preset) invoke("publish_state", { state: mixerState() }).catch(() => {});
  setTimeout(publishLoop, 250);
}

async function remoteStatusLoop() {
  if (remote.enabled) {
    try {
      const st = await invoke("remote_status");
      if (st.running !== remoteInfo.running || st.clients !== remoteInfo.clients || st.url !== remoteInfo.url) { remoteInfo = st; renderRemote(); }
    } catch { /* next tick */ }
  }
  setTimeout(remoteStatusLoop, 2000);
}

$("#rm-on").addEventListener("change", (e) => setRemote(e.target.checked));
$("#rm-port").addEventListener("change", (e) => {
  const p = +e.target.value;
  const bad = !Number.isInteger(p) || p < 1024 || p > 65535;
  $("#rm-port-err").textContent = bad ? "Use a port from 1024 to 65535." : "";
  e.target.setAttribute("aria-invalid", String(bad));
  if (bad) return;
  remote.port = p;
  store.set("op.remote", remote);
  if (remoteInfo.running) invoke("remote_stop").catch(() => {}).then(() => setRemote(true)); // restart on the new port
});
$("#rm-copy").addEventListener("click", () => copy(remoteInfo.url, "Link"));

// ---------- Open buttons (header and easy view) ----------
document.addEventListener("click", (e) => {
  const t = e.target.closest("[data-open]");
  if (!t) return;
  if (t.dataset.open === "hotkeys") { hkErr = {}; openDialog($("#hotkeys")); renderHotkeys(); loadPcSound(); }
  else if (t.dataset.open === "remote") { renderRemote(); openDialog($("#remote")); checkFirewall(); }
});

// ---------- Network: adapter, discovery, firewall ----------
let fw = null, fwPublic = false; // firewall_status() result; "also allow on Public" choice
let adapters = [];
let peers = null;
let discoverable = store.get("op.net.discoverable", true);
// The name other PCs see for streams from here: the host name, VBAN's 16 printable bytes.
const myStreamName = async () => ((await invoke("status").catch(() => null))?.host_name ?? "").replace(/[^ -~]/g, "").slice(0, 16) || "OpenPotato";

function renderFirewall() {
  const html = !fw || fw.allowed ? "" : `<div class="fw-banner">
    <div class="stack"><strong>${icon("shield")}Windows Firewall may block incoming audio and the phone remote</strong>
      ${fw.network_public ? `<label class="check"><input type="checkbox" data-fwpublic${fwPublic ? " checked" : ""}> <span>Also allow on this network (it is marked Public). Windows treats it as public; only tick this at home.</span></label>` : ""}</div>
    <button class="btn primary" data-fwallow>Allow OpenPotato</button></div>`;
  for (const slot of $$(".fw-slot")) slot.innerHTML = html;
}
async function checkFirewall() {
  try { fw = await invoke("firewall_status"); } catch { fw = null; }
  renderFirewall();
}

function renderBind() {
  const cur = preset.bind_ip ?? "";
  const list = adapters.some((a) => a.ip === cur) || !cur ? adapters : [...adapters, { name: "Not connected", ip: cur }];
  $("#net-bind").innerHTML = `<option value="">All adapters</option>` +
    list.map((a) => `<option value="${esc(a.ip)}"${a.ip === cur ? " selected" : ""}>${esc(a.name)} (${esc(a.ip)})</option>`).join("");
}

function renderPeers(note) {
  const box = $("#peers");
  if (!peers) { box.innerHTML = ""; return; }
  box.innerHTML = peers.length ? peers.map((p, k) => `<div class="peer">
      <div><strong>${esc(p.name)}</strong><br><span class="mono muted">${esc(p.ip)} · ${esc(p.app)} ${esc(p.version)}</span></div>
      <div class="field"><label for="pb-${k}">Send which output</label><select class="input" id="pb-${k}">${busChoices(0)}</select></div>
      <div class="row wrap"><button class="btn sm" data-psend="${k}">Send my audio here</button><button class="btn sm" data-plisten="${k}">Listen to this PC</button></div>
    </div>`).join("") + `<p class="muted">The other PC must then press <em>Find incoming streams</em> and <em>Add</em> (or <em>Listen to this PC</em>) on its side.</p>`
    : `<p class="muted">${esc(note ?? "No other OpenPotato PCs found. They must be on the same network with “Let other PCs find this one” on.")}</p>`;
}

async function setDiscoverable(on) {
  discoverable = on;
  store.set("op.net.discoverable", on);
  for (const el of $$("[data-disc]")) el.checked = on;
  try { await invoke("set_discoverable", { on }); } catch (e) { toast(`Discovery: ${e}`, { kind: "err" }); }
}

document.addEventListener("click", async (e) => {
  const t = e.target.closest("[data-fwallow], [data-psend], [data-plisten], #peer-scan");
  if (!t) return;
  if (t.hasAttribute("data-fwallow")) {
    t.disabled = true;
    try {
      fw = await invoke("allow_firewall", { public: fwPublic });
      toast(fw.allowed ? "OpenPotato is allowed through Windows Firewall." : "Windows Firewall still blocks OpenPotato.", { kind: fw.allowed ? "" : "err" });
    } catch (err) { toast(`Firewall: ${err}`, { kind: "err" }); t.disabled = false; return; }
    renderFirewall();
  } else if (t.id === "peer-scan") {
    t.disabled = true;
    t.lastElementChild.textContent = "Searching…";
    try { peers = await invoke("peers", { bind: preset.bind_ip ?? "" }); renderPeers(); }
    catch (err) { peers = []; renderPeers(`Search failed: ${err}`); }
    t.disabled = false;
    t.lastElementChild.textContent = "Search";
  } else if (t.dataset.psend) {
    const p = peers[+t.dataset.psend], bus = +$(`#pb-${t.dataset.psend}`).value;
    const name = await myStreamName();
    preset.vban_out.push({ bus, strip: null, to: `${p.ip}:${p.vban_port}`, name, format: "int16", channels: 2, enabled: true });
    renderAll();
    restartIfRunning();
    toast(`Sending ${BUS[bus]} to ${p.name}. On ${p.name}, press Find incoming streams, then Add.`);
  } else if (t.dataset.plisten) {
    const p = peers[+t.dataset.plisten];
    addIn({ from: p.ip, name: "" });
    toast(`Listening to ${p.name} on ${stripLabel(preset.vban_in.at(-1).strip)}. Change the input in the stream's settings if you like.`);
  }
});
document.addEventListener("change", (e) => {
  const t = e.target;
  if (t.hasAttribute("data-fwpublic")) { fwPublic = t.checked; for (const c of $$("[data-fwpublic]")) c.checked = fwPublic; }
  else if (t.hasAttribute("data-disc")) setDiscoverable(t.checked);
  else if (t.id === "net-bind") {
    preset.bind_ip = t.value;
    save();
    restartIfRunning();
    if (remoteInfo.running) invoke("remote_stop").catch(() => {}).then(() => setRemote(true)); // rebind the phone page too
  }
});

async function initNetwork() {
  $("#discoverable").toggleAttribute("data-disc", true);
  $("#discoverable").checked = discoverable;
  try { adapters = await invoke("adapters"); } catch { /* only "All adapters" */ }
  renderBind();
  invoke("set_discoverable", { on: discoverable }).catch(() => {});
}

function initSettings() {
  initNetwork();
  if (hk.enabled) applyHotkeys();
  if (remote.enabled) setRemote(true);
  eventLoop();
  publishLoop();
  remoteStatusLoop();
}
