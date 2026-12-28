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
const groupOf = (id) => (preset.groups ?? []).find((x) => x.id === id);
function newGroup(name) {
  preset.groups ??= [];
  const grp = { id: Math.random().toString(36).slice(2, 10), name, members: [], level_db: 0 };
  preset.groups.push(grp);
  return grp;
}

const RATES = [[0, "Same as my devices"], [48000, "48 kHz"], [96000, "96 kHz (high quality)"], [192000, "192 kHz (highest)"]];
let hk = { enabled: false, volKeys: false, volTarget: "bus-0", binds: [], ...store.get("op.hotkeys", {}) };
let hkFailed = new Map(); // accel -> error from the backend
let hkErr = {}; // "bind-3" | "vol" -> validation message
let recording = null; // index of the bind being recorded

const chName = (t) => {
  if (t.startsWith("group-")) return `Group: ${groupOf(t.slice(6))?.name ?? "(deleted)"}`;
  const [kind, i] = t.split("-");
  const dev = kind === "strip" ? stripUsed(+i) && stripName(+i) : busUsed(+i) && busName(+i);
  return `${label(kind, +i)}${dev ? ` · ${dev}` : ""}`;
};
const channelTargets = () => [...(preset.groups ?? []).map((x) => `group-${x.id}`), ...preset.graph.strips.map((_, i) => `strip-${i}`), ...BUS.map((_, i) => `bus-${i}`)];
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
const SET_TABS = [
  ["general", "General", "gear", "Window and start-up"],
  ["audio", "Audio", "sliders", "Quality and engine"],
  ["sound", "PC sound", "speaker", "Windows devices"],
  ["configs", "Configs", "folder", "Saved and imported setups"],
  ["shortcuts", "Shortcuts", "keys", "Keyboard control"],
  ["pcs", "Other PCs", "apps", "Control OpenPotato elsewhere"], // pcs.js
  ["setup", "Setup", "wand", "Setup and reset"],
];
let setTab = store.get("op.settab", "general");
if (!SET_TABS.some(([k]) => k === setTab)) setTab = "general";
let cfgRen = null; // name of the config being renamed

const SOURCE = { voicemeeter: "From VoiceMeeter", file: "Imported file", saved: "Saved here" };
function configsHTML() {
  const saved = store.get("op.presets", {}), active = activeConfig();
  const names = Object.keys(saved).sort((a, b) => (b === active) - (a === active) || saved[b].at - saved[a].at);
  const row = (n) => {
    const c = saved[n], p = c.preset ?? {};
    const devs = [...(p.inputs ?? []), ...(p.outputs ?? [])].filter(Boolean).length;
    const nets = (p.vban_in?.length ?? 0) + (p.vban_out?.length ?? 0);
    const on = n === active;
    const title = cfgRen === n
      ? `<form class="cfg-ren" data-cfgrenform="${esc(n)}"><label class="vh" for="cfg-ren">New name</label><input class="input sm" id="cfg-ren" maxlength="60" value="${esc(n)}" required><button class="btn sm primary">Rename</button><button type="button" class="btn sm ghost" data-cfgact="cancel">Cancel</button></form>`
      : `<strong>${esc(n)}</strong>${on ? `<span class="badge ok">In use</span>` : ""}<span class="badge">${esc(SOURCE[c.source] ?? SOURCE.saved)}</span>`;
    return `<li class="cfg${on ? " on" : ""}"><div class="cfg-main"><div class="cfg-title">${title}</div>
      <small class="muted">${devs} device${devs === 1 ? "" : "s"} · ${nets} network stream${nets === 1 ? "" : "s"} · ${esc(new Date(c.at).toLocaleString())}</small></div>
      <div class="cfg-acts">${on ? `<button class="btn sm" data-cfgact="update" data-n="${esc(n)}" title="Save the current setup into this config">Save changes</button>` : `<button class="btn sm primary" data-cfgact="use" data-n="${esc(n)}">Use</button>`}
        <button class="icon-btn sm" data-cfgact="rename" data-n="${esc(n)}" aria-label="Rename ${esc(n)}" title="Rename">${icon("edit")}</button>
        <button class="icon-btn sm" data-cfgact="dup" data-n="${esc(n)}" aria-label="Duplicate ${esc(n)}" title="Duplicate">${icon("copy")}</button>
        <button class="icon-btn sm" data-cfgact="export" data-n="${esc(n)}" aria-label="Export ${esc(n)} to a file" title="Export to a file">${icon("down")}</button>
        <button class="icon-btn sm" data-cfgact="delete" data-n="${esc(n)}" aria-label="Delete ${esc(n)}" title="Delete">${icon("trash")}</button></div></li>`;
  };
  return `<p class="hint">A config is a whole setup: devices, routing, levels, effects and network streams. Switch between them here; imports from VoiceMeeter and config files land here too.</p>
    <div class="set-card"><div class="row wrap"><span>${active ? `Using <strong>${esc(active)}</strong>` : "The current setup isn't saved as a config yet."}</span></div>
      <form class="row wrap" id="cfg-new"><label class="vh" for="cfg-name">Config name</label><input class="input" id="cfg-name" maxlength="60" placeholder="Name, e.g. Streaming" required><button class="btn primary">${icon("plus")}<span>Save current setup as a config</span></button></form></div>
    ${names.length ? `<ul class="cfg-list">${names.map(row).join("")}</ul>` : `<div class="empty"><strong>No configs yet</strong><span>Save one for streaming and another for calls, or bring your VoiceMeeter setup over.</span></div>`}
    <div class="row wrap"><button class="btn" data-migrate>${icon("wand")}<span>Move from VoiceMeeter…</span></button>
      <button class="btn" data-cfg="import">${icon("up")}<span>Import a file…</span></button>
      <button class="btn" data-cfg="export">${icon("down")}<span>Export everything</span></button></div>
    <p class="hint">Import reads OpenPotato configs (.json) and VoiceMeeter settings (.xml). Export everything saves all configs and shortcuts in one file for another PC.</p>`;
}

function shortcutsHTML() {
  const err = (key) => (hkErr[key] ? `<span class="err" role="alert">${esc(hkErr[key])}</span>` : "");
  const fail = (a) => (a && hkFailed.has(a) ? `<span class="err" role="alert">Couldn't use ${esc(prettyAccel(a))}: ${esc(hkFailed.get(a))}</span>` : "");
  const volFail = hk.volKeys ? Object.keys(VOL_KEYS).map(fail).join("") : "";
  return `<div class="set-card"><label class="switch"><span>Global keyboard shortcuts</span><input type="checkbox" role="switch" id="hk-on"${hk.enabled ? " checked" : ""}></label>
    <p class="hint">They work even while OpenPotato is in the background.${hk.enabled ? "" : " Turn this on to use the shortcuts below."}</p></div>
    <div class="set-card">
      <label class="switch"><span>Use keyboard volume keys for OpenPotato</span><input type="checkbox" role="switch" id="hk-vol"${hk.volKeys ? " checked" : ""}></label>
      <div class="field"><label for="hk-vt">Volume keys control</label><select class="input" id="hk-vt">${targetOpts(hk.volTarget, false)}</select></div>
      <p class="hint">While this is on, the volume keys change OpenPotato instead of the Windows volume.</p>
      ${err("vol")}${volFail}
    </div>
    <h4>Your shortcuts</h4>
    ${hk.binds.length ? `<div class="hk-list">${hk.binds.map((b, k) => `<div class="hk-row">
      <div class="field"><label for="hk-t${k}">Control</label><select class="input" id="hk-t${k}" data-hkt="${k}">${targetOpts(b.target, true)}</select></div>
      <div class="field"><label for="hk-a${k}">Action</label><select class="input" id="hk-a${k}" data-hka="${k}">${actionsFor(b.target).map((a) => `<option value="${a}"${a === b.action ? " selected" : ""}>${ACTIONS[a]}</option>`).join("")}</select></div>
      <div class="field"><label for="hk-k${k}">Keys</label><button class="keycap${recording === k ? " rec" : ""}${b.accel ? "" : " none"}" id="hk-k${k}" data-rec="${k}" aria-describedby="hk-k${k}-h">${recording === k ? "Press keys…" : b.accel ? esc(prettyAccel(b.accel)) : "Click to set"}</button><span class="vh" id="hk-k${k}-h">Press to record a new key combination. Escape cancels.</span></div>
      <button class="icon-btn" data-hkdel="${k}" aria-label="Remove shortcut ${k + 1}" title="Remove">${icon("trash")}</button>
      ${err(`bind-${k}`)}${fail(b.accel)}
    </div>`).join("")}</div>`
      : `<div class="empty"><strong>No shortcuts yet</strong><span>For example: Ctrl + Alt + M to mute your microphone from any app.</span></div>`}
    <div class="row"><button class="btn" id="hk-add">${icon("plus")}<span>Add shortcut</span></button></div>
    ${groupsHTML()}`;
}

// Groups: one shortcut moves several routes and faders together. Members clamp one by one at −60/+12 dB.
function groupsHTML() {
  const G = preset.groups ?? [], S = usedStrips(), B = usedBuses();
  const box = (x, key, text) => {
    const m = parseMember(key), on = x.members.some((n) => sameMember(n, m));
    return `<input type="checkbox" data-gm="${esc(x.id)}" data-m="${key}"${on ? " checked" : ""} aria-label="${esc(text)}">`;
  };
  return `<h4>Groups</h4><p class="hint">A group moves several volumes with one shortcut, for example Spotify and Discord on your speakers and headphones. Pick it as the control of a shortcut or of the volume keys. A volume in two groups moves with both.</p>
    ${G.map((x) => {
      const shared = x.members.filter((m) => G.some((o) => o !== x && o.members.some((n) => sameMember(n, m)))).length;
      return `<div class="set-card"><div class="row"><label class="vh" for="gn-${esc(x.id)}">Group name</label><input class="input grow" id="gn-${esc(x.id)}" data-gname="${esc(x.id)}" value="${esc(x.name)}" maxlength="40">
        <button class="icon-btn" data-gdel="${esc(x.id)}" aria-label="Delete group ${esc(x.name)}" title="Delete">${icon("trash")}</button></div>
        ${S.length && B.length ? `<table class="grp-grid"><caption class="vh">Inputs on outputs in ${esc(x.name)}</caption><tr><th scope="col">Input on</th>${B.map((b) => `<th scope="col">${esc(busName(b))}</th>`).join("")}</tr>
          ${S.map((i) => `<tr><th scope="row">${esc(stripName(i))}</th>${B.map((b) => `<td>${box(x, `r${i}-${b}`, `${stripName(i)} on ${busName(b)}`)}</td>`).join("")}</tr>`).join("")}</table>` : ""}
        <div class="row wrap"><span class="muted">Whole faders:</span>${[...S.map((i) => [`s${i}`, stripName(i)]), ...B.map((b) => [`b${b}`, busName(b)])]
          .map(([k, n]) => `<label class="check">${box(x, k, n)} <span>${esc(n)}</span></label>`).join("")}</div>
        <p class="hint">${x.members.length} member${x.members.length === 1 ? "" : "s"}${shared ? `, ${shared} also in another group (changes add up)` : ""}.</p></div>`;
    }).join("")}
    <div class="row"><button class="btn" id="grp-add">${icon("plus")}<span>New group</span></button></div>`;
}
const parseMember = (k) => (k[0] === "r" ? (([s, b]) => ({ kind: "route", strip: s, bus: b }))(k.slice(1).split("-").map(Number))
  : { kind: k[0] === "s" ? "strip" : "bus", i: +k.slice(1) });

function setPaneHTML() {
  switch (setTab) {
    case "general": return `<div class="set-card">
        <label class="switch"><span>Turn audio on when OpenPotato opens</span><input type="checkbox" role="switch" id="set-autoaudio"${store.get("op.autoAudio", true) ? " checked" : ""}></label>
        <p class="hint">OpenPotato starts mixing as soon as it opens (or when Windows starts it), so you don't have to press the power button.</p>
        <label class="switch"><span>Keep running in the tray when I close the window</span><input type="checkbox" role="switch" id="set-tray"${store.get("op.tray", true) ? " checked" : ""}></label>
        <p class="hint">Audio keeps playing. Click the OpenPotato icon near the clock to open it again, or right-click it to quit.</p>
        <label class="switch"><span>Keep the phone remote on when OpenPotato starts, if it was on when it closed</span><input type="checkbox" role="switch" id="set-remote-keep"${store.get("op.remoteKeep", true) ? " checked" : ""}></label></div>
      ${pcSound.auto === null ? "" : `<div class="set-card"><label class="switch"><span>Start OpenPotato when I sign in</span><input type="checkbox" role="switch" id="set-auto"${pcSound.auto ? " checked" : ""}></label>
        <p class="hint">Starts quietly in the tray. While OpenPotato is your PC's sound device, PC sound only plays while it runs.</p></div>`}
      ${updHTML()}`;
    case "audio": return `<div class="set-card"><div class="field"><label for="set-rate">Mixing rate</label>
        <select id="set-rate" class="input">${RATES.map(([v, t]) => `<option value="${v}"${(preset.sample_rate ?? 0) === v ? " selected" : ""}>${t}</option>`).join("")}</select></div>
        <p class="hint">OpenPotato mixes and sends network audio at this rate. Each device keeps the highest rate Windows runs it at (Sound settings, device, Advanced) and is converted, so any choice works with any device.</p></div>
      <div class="set-card"><div class="row wrap"><span class="grow"><strong>Audio engine</strong><br><span class="hint">${running ? "Running." : "Off."} Restarting finds new or reconnected devices and reopens everything.</span></span>
        <button class="btn" data-restart>${icon("restart")}<span>Restart audio engine</span></button></div></div>`;
    case "sound": return `<div class="set-card">
        ${pcSound.st ? `<p>Windows plays through <strong>${esc(pcSound.st.playback ?? "unknown")}</strong> and records from <strong>${esc(pcSound.st.recording ?? "unknown")}</strong>.</p>` : `<p class="muted">Checking Windows sound devices…</p>`}
        <div class="row wrap"><button class="btn" id="set-restore"${pcSound.st && !pcSound.st.saved_playback && !pcSound.st.saved_recording ? " disabled" : ""}>Restore my previous sound devices</button></div>
        <p class="hint">Puts back the speakers and microphone Windows used before OpenPotato.</p></div>
      <div class="set-card drv-card">${driverHTML()}</div>`;
    case "configs": return configsHTML();
    case "shortcuts": return shortcutsHTML();
    case "pcs": return pcsHTML();
    case "setup": return `<div class="set-card"><div class="row wrap"><span class="grow"><strong>First-time setup</strong><br><span class="hint">Walks through devices, cables, network and shortcuts.</span></span><button class="btn" data-setup>Run setup again</button></div></div>
      <div class="set-card"><div class="row wrap"><span class="grow"><strong>Coming from VoiceMeeter?</strong><br><span class="hint">Brings its devices, names, routing and streams over, with a review first.</span></span><button class="btn" data-migrate>${icon("wand")}<span>Move from VoiceMeeter…</span></button></div></div>
      <div class="set-card"><div class="row wrap"><span class="grow"><strong>Reset the current setup</strong><br><span class="hint">Clears devices, routes, effects and streams. Saved configs are kept.</span></span><button class="btn danger" data-reset>Reset to defaults</button></div></div>`;
  }
  return "";
}

function hotkeysHTML() {
  const [, title, , sub] = SET_TABS.find(([k]) => k === setTab);
  return `<div class="set-wrap"><nav class="set-nav" role="tablist" aria-label="Settings sections" aria-orientation="vertical">
    ${SET_TABS.map(([k, t, ic, d]) => `<button role="tab" id="set-tab-${k}" data-settab="${k}" aria-selected="${k === setTab}" aria-controls="set-pane" tabindex="${k === setTab ? 0 : -1}">${icon(ic)}<span><span>${t}</span><small>${d}</small></span></button>`).join("")}
  </nav><section class="set-pane" id="set-pane" role="tabpanel" aria-labelledby="set-tab-${setTab}"><header><h3>${title}</h3><p class="muted">${sub}</p></header>${setPaneHTML()}</section></div>`;
}

// Autostart and Windows default devices; read fresh each time Settings opens.
let pcSound = { auto: null, st: null };
async function loadPcSound() {
  const [auto, st] = await Promise.all([invoke("get_autostart").catch(() => null), invoke("default_status").catch(() => null)]);
  pcSound = { auto, st };
  renderHotkeys();
  loadDriver();
}

function renderHotkeys() {
  const d = $("#hotkeys");
  if (!d.open) return;
  const id = document.activeElement?.id;
  $("#hk-body").innerHTML = hotkeysHTML();
  if (id) document.getElementById(id)?.focus();
}

function syncBackgroundUi() {
  return invoke("set_background_ui", { on: hk.enabled || remote.enabled }).catch(() => {});
}

async function applyHotkeys() {
  store.set("op.hotkeys", hk);
  syncBackgroundUi();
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
  if (d.gm) {
    const grp = groupOf(d.gm), m = parseMember(d.m);
    grp.members = grp.members.filter((n) => !sameMember(n, m));
    if (t.checked) grp.members.push(m);
    save();
    return renderHotkeys();
  }
  if (d.gname) {
    groupOf(d.gname).name = t.value.trim() || groupOf(d.gname).name;
    save();
    return renderHotkeys();
  }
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
  else if (t.id === "set-autoaudio") {
    store.set("op.autoAudio", t.checked);
    return;
  } else if (t.id === "set-tray") {
    store.set("op.tray", t.checked);
    invoke("set_close_to_tray", { on: t.checked }).catch(() => {});
    return;
  } else if (t.id === "set-remote-keep") {
    store.set("op.remoteKeep", t.checked);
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

function goSetTab(k, focus) {
  setTab = k; cfgRen = null;
  store.set("op.settab", k);
  renderHotkeys();
  if (focus) $(`#set-tab-${k}`)?.focus();
}
hkBody.addEventListener("keydown", (e) => {
  const t = e.target.closest("[data-settab]");
  if (!t) return;
  const ks = SET_TABS.map(([k]) => k), n = ks.indexOf(t.dataset.settab);
  const to = { ArrowDown: n + 1, ArrowUp: n - 1, Home: 0, End: ks.length - 1 }[e.key];
  if (to === undefined) return;
  e.preventDefault();
  goSetTab(ks[(to + ks.length) % ks.length], true);
});
hkBody.addEventListener("submit", (e) => {
  e.preventDefault();
  const f = e.target;
  if (f.id === "cfg-new") {
    const name = $("#cfg-name").value.trim();
    if (!name) return;
    const exists = name in store.get("op.presets", {});
    savePreset(name);
    setActiveConfig(name);
    toast(exists ? `Updated "${name}"` : `Saved "${name}"`);
  } else if (f.dataset.cfgrenform) {
    const from = f.dataset.cfgrenform, to = $("#cfg-ren").value.trim();
    const saved = store.get("op.presets", {}), wasActive = store.get("op.active", null) === from;
    if (to && to !== from) {
      if (to in saved) { toast(`There is already a config called "${to}".`, { kind: "err" }); return; }
      saved[to] = saved[from]; delete saved[from];
      store.set("op.presets", saved);
      if (wasActive) setActiveConfig(to);
    }
    cfgRen = null;
  } else return;
  renderPresets();
  renderHotkeys();
});
async function configAction(act, n) {
  const saved = store.get("op.presets", {}), c = saved[n];
  if (act === "cancel") { cfgRen = null; return renderHotkeys(); }
  if (!c) return;
  if (act === "use") { if (await loadPreset(c.preset, `Now using "${n}"`)) setActiveConfig(n); }
  else if (act === "update") { saved[n] = { ...c, at: Date.now(), preset: structuredClone(preset) }; store.set("op.presets", saved); toast(`Saved the current setup into "${n}"`); }
  else if (act === "rename") { cfgRen = n; renderHotkeys(); return $("#cfg-ren")?.select(); }
  else if (act === "dup") {
    let k = 2; while (`${n} (${k})` in saved) k++;
    saved[`${n} (${k})`] = { ...structuredClone(c), at: Date.now(), source: "saved" };
    store.set("op.presets", saved);
    toast(`Made a copy: "${n} (${k})"`);
  } else if (act === "export") return exportConfig(c.preset, { [n]: c }, `${n.replace(/[\\/:*?"<>|]+/g, " ").trim() || "config"}.json`);
  else if (act === "delete") {
    const was = activeConfig() === n;
    delete saved[n];
    store.set("op.presets", saved);
    if (was) setActiveConfig(null);
    toast(`Deleted "${n}"`, { action: "Undo", onAction: () => { const s2 = store.get("op.presets", {}); s2[n] = c; store.set("op.presets", s2); if (was) setActiveConfig(n); renderPresets(); renderHotkeys(); } });
  }
  renderPresets();
  renderHotkeys();
}

hkBody.addEventListener("click", async (e) => {
  const t = e.target.closest("button");
  if (!t) return;
  if (t.dataset.settab) return goSetTab(t.dataset.settab);
  if (t.dataset.cfgact) return configAction(t.dataset.cfgact, t.dataset.n);
  if (t.dataset.reset !== undefined) return $("#reset").click();
  if (t.id === "grp-add") {
    const grp = newGroup(`Group ${(preset.groups?.length ?? 0) + 1}`);
    save();
    renderHotkeys();
    return $(`#gn-${CSS.escape(grp.id)}`)?.select();
  }
  if (t.dataset.gdel) {
    const id = t.dataset.gdel, target = `group-${id}`;
    preset.groups = preset.groups.filter((x) => x.id !== id);
    hk.binds = hk.binds.filter((b) => b.target !== target);
    if (hk.volTarget === target) hk.volTarget = "bus-0";
    save();
    applyHotkeys();
    return $("#grp-add")?.focus();
  }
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
  if (target.startsWith("group-")) return runGroup(target.slice(6), action);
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
    setLevel(kind, a.i, a.db <= -60 ? 0 : 10 ** (Math.min(12, a.db) / 20));
  } else if ((kind === "strip" || kind === "bus") && okI && what === "mute" && typeof a.on === "boolean") setMute(kind, a.i, a.on);
  // Phone JSON is untrusted: every field is checked before it touches the mix.
  else if (a.type === "route_gain" && okI && okIdx(a.b) && Number.isFinite(a.db)) setRouteDb(a.i, a.b, a.db);
  else if (a.type === "route" && okI && okIdx(a.b) && typeof a.on === "boolean") setRoute(a.i, a.b, a.on);
  else if (a.type === "group" && typeof a.id === "string" && ["up", "down", "mute", "set"].includes(a.op)) {
    if (a.op !== "set" || Number.isFinite(a.db)) runGroup(a.id, a.op, a.db);
  } else if (a.type === "loudness" && (a.kind === "strip" || a.kind === "bus") && okIdx(a.i) && typeof a.on === "boolean") {
    setLoudness(a.kind, a.i, a.on, Number.isFinite(a.db) ? a.db : undefined);
  } else if (a.type === "scan") phoneScan();
  else if (a.type === "add" && ["in", "out", "app", "desktop", "net"].includes(a.what) && typeof a.key === "string") phoneAdd(a.what, a.key);
  else if (a.type === "remove" && (a.kind === "strip" || a.kind === "bus") && okIdx(a.i)) phoneRemove(a.kind, a.i);
}

// ---------- Route volumes, loudness and groups (math in groups.js) ----------
function syncRouteUI(i, b) {
  syncPressed(`[data-rt="${i}-${b}"]`, preset.graph.strips[i].routes[b]);
  const db = preset.graph.strips[i].route_db?.[b] ?? 0;
  for (const r of $$(`[data-rdb="${i}-${b}"]`)) if (r !== document.activeElement) r.value = db;
  for (const o of $$(`[data-rdbo="${i}-${b}"]`)) { o.textContent = routeDbText(db); o.classList.toggle("boost", db > 0); }
  syncLimitBadges();
}
function setRouteDb(i, b, db) {
  setMemberDb(preset.graph, { kind: "route", strip: i, bus: b }, db);
  syncRouteUI(i, b);
  pushGraph();
}
function setRoute(i, b, on) {
  preset.graph.strips[i].routes[b] = on;
  syncRouteUI(i, b);
  syncRoutesHint();
  pushGraph();
}
function setLoudness(kind, i, on, db) {
  const c = channel(kind, i);
  c.loudness = { ...(c.loudness ?? { db: 6 }), enabled: on, ...(db !== undefined ? { db: Math.max(0, Math.min(12, db)) } : {}) };
  syncLimitBadges();
  pushGraph();
}
function runGroup(id, op, db) {
  const grp = (preset.groups ?? []).find((x) => x.id === id);
  if (!grp) return;
  if (op === "mute") groupMute(preset.graph, grp);
  else if (op === "set") groupSet(preset.graph, grp, db);
  else groupNudge(preset.graph, grp, op === "up" ? STEP / 10 : -STEP / 10);
  // Faders and route controls everywhere show the new values.
  for (const m of grp.members.filter(validMember)) {
    if (m.kind === "route") syncRouteUI(m.strip, m.bus);
    else {
      setLevel(m.kind, m.i, channel(m.kind, m.i).gain);
      syncPressed(`[data-mute="${m.kind}-${m.i}"]`, channel(m.kind, m.i).mute);
    }
  }
  syncRoutesHint();
  pushGraph();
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
const OFF = { running: false, url: "", pair_url: "", key: "", qr_svg: "", clients: 0 };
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
    if (on) {
      // Same code every time, so links saved on phones and other PCs keep working.
      remoteInfo = await invoke("remote_start", { port: remote.port, bind: preset?.bind_ip ?? "", token: remote.token ?? null, key: remote.key ?? null });
      remote.token = new URL(remoteInfo.url).searchParams.get("t");
      remote.key = remoteInfo.key;
    } else { await invoke("remote_stop"); remoteInfo = OFF; }
  } catch (e) {
    toast(`Phone remote: ${e}`, { kind: "err" });
    remote.enabled = false;
    remoteInfo = OFF;
  }
  store.set("op.remote", remote);
  syncBackgroundUi();
  renderRemote();
}

const r1 = (v) => Math.round(v * 10) / 10;
function mixerState() {
  const g = preset.graph;
  const inUse = (kind, i) => (kind === "strip" ? stripUsed(i) : busUsed(i));
  const ch = (kind, i) => {
    const o = channel(kind, i);
    return { i, label: label(kind, i), name: kind === "strip" ? stripName(i) : busName(i), db: r1(dbOf(o.gain)), mute: o.mute,
      level: +shown[kind === "strip" ? i : 8 + i].toFixed(2), loudness: o.loudness ?? { enabled: false, db: 6 },
      ...(kind === "strip" ? { routes: o.routes, route_db: (o.route_db ?? Array(8).fill(0)).map(r1) }
        : { auto_limit: o.auto_limit !== false, boosted: boosted(g, i), limiting: limiting(g, i) }),
      ...(isSystem(kind, i) ? { system: true } : {}) }; // the phone offers no Remove for these
  };
  return {
    running,
    strips: shownSlots("strip", true).map((i) => ch("strip", i)), // in the order shown on the PC
    buses: shownSlots("bus", true).map((i) => ch("bus", i)),
    names: { strips: g.strips.map((_, i) => ch("strip", i).name), buses: BUS.map((_, i) => ch("bus", i).name) },
    groups: (preset.groups ?? []).map((x) => ({ id: x.id, name: x.name, level_db: r1(x.level_db ?? 0), muted: groupMuted(g, x) })),
    add: phoneAdds(), // what the phone may add: only things not in the mix yet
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
$("#rm-new").addEventListener("click", () => { // revoke: old links stop working
  remote.token = remote.key = null;
  invoke("remote_stop").catch(() => {}).then(() => setRemote(true)).then(() => toast("New link made. Phones and PCs with the old link must add it again."));
});

// ---------- Room controls (phone: monitors, system volume, Bluetooth, other PCs; Windows only) ----------
let room = { enabled: false, keep_on: [], hosts: [], ...store.get("op.room", {}) };
let roomMons = null; // room_monitors() result; null = not loaded or unavailable

function pushRoom() {
  store.set("op.room", room);
  invoke("room_config", { cfg: { ...room, hosts: room.hosts.filter((h) => h.ssh.trim() && h.off.trim()) } }).catch(() => {});
}

async function renderRoom() {
  $("#room-on").checked = room.enabled;
  $("#room-more").hidden = !room.enabled;
  if (!room.enabled) return;
  try { roomMons ??= await invoke("room_monitors"); } catch { roomMons = []; }
  $("#room-mons").innerHTML = roomMons.length ? roomMons.map((m) => `<label class="check"><input type="checkbox" data-keep="${esc(m.id)}"${room.keep_on.includes(m.id) ? " checked" : ""}> <span>${esc(m.name)}</span></label>`).join("")
    : `<p class="hint">No monitors found that can be switched off.</p>`;
  $("#room-hosts").innerHTML = room.hosts.map((h, k) => `<div class="hk-row">
    <div class="field"><label for="rh-n${k}">Name</label><input class="input" id="rh-n${k}" data-rh="${k}" data-f="name" value="${esc(h.name)}" maxlength="40" placeholder="Office PC"></div>
    <div class="field"><label for="rh-s${k}">SSH host or alias</label><input class="input mono" id="rh-s${k}" data-rh="${k}" data-f="ssh" value="${esc(h.ssh)}" placeholder="user@192.168.1.20"></div>
    <div class="field"><label for="rh-o${k}">Screen-off command</label><input class="input mono" id="rh-o${k}" data-rh="${k}" data-f="off" value="${esc(h.off)}"></div>
    <button class="icon-btn" data-rhdel="${k}" aria-label="Remove ${esc(h.name || `PC ${k + 1}`)}" title="Remove">${icon("trash")}</button></div>`).join("")
    || `<p class="hint">Add a PC to turn its screens off from the phone. It needs SSH key login from this PC.</p>`;
}

$("#room-on").addEventListener("change", (e) => { room.enabled = e.target.checked; pushRoom(); renderRoom(); });
$("#room-add").addEventListener("click", () => { room.hosts.push({ name: "", ssh: "", off: "" }); renderRoom().then(() => $(`#rh-n${room.hosts.length - 1}`)?.focus()); });
$("#room-more").addEventListener("change", (e) => {
  const t = e.target;
  if (t.dataset.keep) room.keep_on = t.checked ? [...room.keep_on, t.dataset.keep] : room.keep_on.filter((id) => id !== t.dataset.keep);
  else if (t.dataset.rh) room.hosts[+t.dataset.rh][t.dataset.f] = t.value;
  else return;
  pushRoom();
});
$("#room-more").addEventListener("click", (e) => {
  const b = e.target.closest("[data-rhdel]");
  if (!b) return;
  room.hosts.splice(+b.dataset.rhdel, 1);
  pushRoom();
  renderRoom();
});

// ---------- Open buttons (header and easy view) ----------
document.addEventListener("click", (e) => {
  const t = e.target.closest("[data-open]");
  if (!t) return;
  if (t.dataset.open === "hotkeys") { hkErr = {}; openDialog($("#hotkeys")); renderHotkeys(); loadPcSound(); }
  else if (t.dataset.open === "remote") { renderRemote(); roomMons = null; renderRoom(); openDialog($("#remote")); checkFirewall(); }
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
    const name = uniqueStreamName(await myStreamName(), outNames());
    preset.vban_out.push({ bus, strip: null, to: `${p.ip}:${p.vban_port}`, name, format: "int16", channels: 2, enabled: true });
    renderAll();
    restartIfRunning();
    toast(`Sending ${BUS[bus]} to ${p.name}. On ${p.name}, press Find incoming streams, then Add.`);
  } else if (t.dataset.plisten) {
    const p = peers[+t.dataset.plisten];
    addAuto({ from: p.ip, port: p.vban_port ?? 6980 });
    toast(`Listening to ${p.name}. Each source it sends gets its own input.`);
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
  // remote.enabled is saved on every change, so it is the state from the last run.
  if (remote.enabled && store.get("op.remoteKeep", true)) setRemote(true);
  pushRoom();
  eventLoop();
  publishLoop();
  remoteStatusLoop();
}
