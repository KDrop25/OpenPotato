// Easy mode: inputs on the left, outputs on the right, one card each. All 8 strips and 8 buses
// are plain slots; preset.strip_meta / bus_meta say what each slot is (device, app, desktop,
// network, apps). Loaded after app.js and knob.js and uses their globals.
"use strict";

let mode = store.get("op.mode", "easy") === "advanced" ? "advanced" : "easy";
document.body.dataset.mode = mode;
let apps = [];
let opCables = []; // list_op_cables(): OpenPotato's own cables
let pollTimer, pollErr = "";
const repinned = new Set(); // pids already moved back onto their cable this session
// The two system devices the installer creates: "OpenPotato Desktop" is Windows' default
// playback (Desktop audio comes from it), "OpenPotato Mic" its default recording (To apps).
const DESKTOP = "Desktop", MIC = "Mic";
let defSt = null; // default_status(): which devices Windows uses now
let defAt = 0;
const DRIVER_NOTE = "The OpenPotato cable driver is needed for apps and PC sound.";
const EMPTY_S = { kind: "", name: "", app_exe: "", cable_instance: "", color: "" }, EMPTY_B = { kind: "", name: "", color: "" };

// The Advanced mixer lays out 8 channel strips side by side; narrower than this they get cramped.
const ADVANCED_MIN_WIDTH = 1100;
const applyMinWidth = () => invoke("set_min_width", { width: mode === "advanced" ? ADVANCED_MIN_WIDTH : 640 }).catch(() => {});
function setMode(m) {
  mode = m;
  store.set("op.mode", m);
  document.body.dataset.mode = m;
  applyMinWidth();
  syncModeButton();
  renderAll();
  if (m === "easy") easyPoll();
}
const syncModeButton = () => ($("#mode").innerHTML = mode === "easy"
  ? `${icon("mixer")}<span>Advanced mixer</span>` : `${icon("easy")}<span>Easy mode</span>`);

// ---------- Slots ----------
const sMeta = (i) => preset.strip_meta[i], bMeta = (b) => preset.bus_meta[b];
const stripUsed = (i) => !!(preset.inputs[i] || netIn(i) || sMeta(i).kind);
const busUsed = (b) => !!(preset.outputs[b] || netOut(b).length || bMeta(b).kind);
const ALL = [0, 1, 2, 3, 4, 5, 6, 7];
const usedStrips = () => shownSlots("strip", true), usedBuses = () => shownSlots("bus", true);
// Devices go to In 1-5 / A1-A5 first, everything virtual to In 6-8 / B1-B3 first, so the
// Advanced console's grouping still reads right.
const freeSlot = (used, virtual) => (virtual ? [5, 6, 7, 0, 1, 2, 3, 4] : ALL).find((k) => !used(k));
const stripKind = (i) => sMeta(i).kind || (netIn(i) ? "network" : "device");
const busKind = (b) => bMeta(b).kind || (!preset.outputs[b] && netOut(b).length ? "network" : "device");
const opCable = (name) => opCables.find((c) => c.name === name || c.name === `OpenPotato ${name}`); // older builds doubled the prefix
const isOpEnd = (n) => opCables.some((c) => c.playback === n || c.capture === n);
const sameExe = (a, b) => !!a && !!b && a.toLowerCase() === b.toLowerCase();

const stripName = (i) => sMeta(i).name || (netIn(i) ? netIn(i).name || "Network stream" : devName(preset.inputs[i])) || stripLabel(i);
const busName = (b) => bMeta(b).name || devName(preset.outputs[b]) || netOut(b)[0]?.to || BUS[b];
const IN_KIND = { device: ["mic", "Microphone or device"], app: ["app", "App"], desktop: ["apps", "Everything the PC plays"], network: ["network", "Network stream"] };
const OUT_KIND = { device: ["speaker", "Speakers or headphones"], apps: ["phone", "Calls and recording apps"], network: ["network", "Network"] };

function stripSub(i) {
  const k = stripKind(i), v = netIn(i);
  if (k === "network" && v) return `From ${(knownPeers.get(v.from) ? `${knownPeers.get(v.from)} (${v.from})` : v.from) || "any PC"} · port ${v.port}`;
  if (k === "device" && sMeta(i).name) return devName(preset.inputs[i]) || "No device";
  return IN_KIND[k][1];
}
function busSub(b) {
  const k = busKind(b);
  if (k === "network") { const to = netOut(b)[0]?.to; return !to ? "Network: no address yet" : busName(b) === to ? "Network" : `Network: ${to}`; }
  if (k === "device" && bMeta(b).name) return devName(preset.outputs[b]) || "No device";
  return OUT_KIND[k][1];
}

// Desktop audio must never play back into the cable it is captured from (an endless echo),
// nor into To apps by default: a call app plays to the default device and would hear itself.
function isEcho(i, b) {
  if (stripKind(i) !== "desktop") return false;
  if (busKind(b) === "apps") return true;
  if (!preset.outputs[b]) return false;
  const c = opCables.find((x) => x.capture === preset.inputs[i]) ?? opCable(DESKTOP);
  return preset.outputs[b] === c?.playback;
}

// Route every input to every output where either side is new.
function linkNew(oldS, oldB) {
  for (const i of usedStrips()) for (const b of usedBuses())
    if ((!oldS.includes(i) || !oldB.includes(b)) && !isEcho(i, b)) preset.graph.strips[i].routes[b] = true;
}

// Apply a structural change: new slots get routed (Easy only; Advanced routes by hand),
// everything re-renders, audio restarts.
async function change(fn, link = true) {
  const s = usedStrips(), b = usedBuses();
  fn();
  // New inputs and outputs (including auto-claimed streams) join the end of the list.
  for (const i of ALL) { if (stripUsed(i) && !s.includes(i)) moveToEnd("strip", i); if (busUsed(i) && !b.includes(i)) moveToEnd("bus", i); }
  if (link) linkNew(s, b);
  morph(renderAll); // motion.js: cards slide in and out
  await pushGraph();
  await restartIfRunning();
}

const putStrip = (i, input, meta) => { preset.inputs[i] = input; preset.strip_meta[i] = { ...EMPTY_S, ...meta }; };
const putBus = (b, output, meta) => { preset.outputs[b] = output; preset.bus_meta[b] = { ...EMPTY_B, ...meta }; };
const FLAT = () => ({ bass: 0, mid: 0, treble: 0 });

function clearStrip(i) {
  putStrip(i, null, {});
  preset.vban_in = preset.vban_in.filter((v) => v.strip !== i);
  preset.vban_out = preset.vban_out.filter((v) => v.strip !== i);
  const s = preset.graph.strips[i];
  Object.assign(s, { gain: 1, mute: false, solo: false, tone: FLAT() });
  s.routes.fill(false);
  s.gate.enabled = s.comp.enabled = false;
  for (const k in PADS) s[k] = { ...PADS[k].def };
}
function clearBus(b) {
  putBus(b, null, {});
  preset.vban_out = preset.vban_out.filter((v) => !(v.bus === b && v.strip == null));
  for (const s of preset.graph.strips) s.routes[b] = false;
  const o = preset.graph.buses[b];
  Object.assign(o, { gain: 1, mute: false, tone: FLAT() });
  o.eq.enabled = o.limiter.enabled = false;
}

// ---------- Rendering ----------
const sendsOf = (kind, i) => preset.vban_out.map((v, k) => [v, k])
  .filter(([v]) => (kind === "strip" ? v.strip === i : v.bus === i && v.strip == null));

function cardHTML(kind, i) {
  const s = kind === "strip", o = chOf(kind, i);
  const name = s ? stripName(i) : busName(i);
  const ic = (s ? IN_KIND[stripKind(i)] : OUT_KIND[busKind(i)])[0];
  const id = `ec-${kind}-${i}`;
  return `<article class="ec${tagColor(kind, i) ? " tagged" : ""}" data-ch="${kind}-${i}"${s ? ` data-solo="${o.solo}"` : ""}${offDev(kind, i) ? " data-off" : ""} aria-labelledby="${id}-n"${tagStyle(kind, i)}>
    <div class="ec-head">
      ${gripButton(kind, i, name)}<span class="ec-ico" aria-hidden="true">${icon(ic)}</span>
      <div class="ec-t"><h4 id="${id}-n" title="${esc(name)}">${esc(name)}</h4><small>${esc(s ? stripSub(i) : busSub(i))}</small></div>
      ${sendsOf(kind, i).map(([v, k]) => `<button class="net-pill" id="${id}-ns${k}" role="switch" data-netsw="${k}" aria-checked="${v.enabled !== false}"
        aria-label="Send ${esc(name)} over the network" title="Network: ${esc(v.to)}">${icon("network")}<span aria-hidden="true">${v.enabled !== false ? "On" : "Off"}</span></button>`).join("")}
      <button class="icon-btn sm" id="${id}-m" data-menu="${kind}-${i}" aria-haspopup="menu" aria-expanded="false" aria-label="More for ${esc(name)}" title="More">${icon("more")}</button>
    </div>${defWarn(kind, i)}
    <div class="ec-vol">
      <label class="vh" for="${id}-g">${esc(name)} volume</label>
      <input type="range" id="${id}-g" min="${FMIN}" max="${FMAX}" step="5" value="${toFader(o.gain)}" data-gain="${kind}-${i}" aria-valuetext="${dbText(o.gain)} dB" title="Volume (double-click for 0 dB)">
      <output class="${boost(o.gain)}" data-db="${kind}-${i}">${dbText(o.gain)} dB</output>${s ? "" : limBadge(i)}
      <button class="tog mute" id="${id}-mu" data-mute="${kind}-${i}" aria-pressed="${o.mute}" aria-label="Mute ${esc(name)}">Mute</button>
    </div>
    <div class="hmeter" aria-hidden="true"><i class="cover" data-lvl="${s ? i : 8 + i}"></i><i class="hold" data-hold="${s ? i : 8 + i}"></i></div>
  </article>`;
}

function renderEasy() {
  if (!preset) return;
  const S = usedStrips(), B = usedBuses();
  $("#e-ins").innerHTML = S.length ? S.map((i) => cardHTML("strip", i)).join("")
    : `<div class="empty"><strong>No inputs yet</strong><span>Add your microphone, an app or PC sound.</span></div>`;
  $("#e-outs").innerHTML = B.length ? B.map((b) => cardHTML("bus", b)).join("")
    : `<div class="empty"><strong>No outputs yet</strong><span>Add speakers, headphones or the network.</span></div>`;
  $("#e-ins-n").textContent = S.length ? `${S.length} of 8` : "";
  $("#e-outs-n").textContent = B.length ? `${B.length} of 8` : "";
  $("#e-add-in").disabled = S.length === 8;
  $("#e-add-out").disabled = B.length === 8;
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
  for (const h of $$("#view-easy [data-hold]")) drawHold(h, held[+h.dataset.hold], true);
}

// ---------- Card menu ----------
const menu = $("#e-menu");
let menuFor = null, menuClosed = null;
// Pressing the burger of the open menu light-dismisses it; remember that so the click that
// follows does not open it again.
document.addEventListener("pointerdown", (e) => {
  menuClosed = menu.matches(":popover-open") && e.target.closest("[data-menu]") === menuFor?.btn ? menuFor.btn : null;
}, true);

function openMenu(btn) {
  const [kind, n] = btn.dataset.menu.split("-"), i = +n;
  menuFor = { kind, i, btn };
  const item = (act, ic, text, cls = "") => `<button role="menuitem" tabindex="-1" class="${cls}" data-act="${act}">${icon(ic)}<span>${text}</span></button>`;
  menu.innerHTML = item("tone", "sliders", "Tone…") + (kind === "strip" ? item("plays", "speaker", "Plays on…") : "") +
    item("send", "network", "Send over network…") + item("copy", "copy", "Copy settings…") +
    item("rename", "edit", "Name and colour…") + (isSystem(kind, i) ? "" : `<hr>` + item("remove", "trash", "Remove", "danger"));
  menu.setAttribute("aria-label", btn.getAttribute("aria-label"));
  menu.showPopover();
  btn.setAttribute("aria-expanded", "true");
  const r = btn.getBoundingClientRect(), m = menu.getBoundingClientRect();
  menu.style.left = `${Math.max(8, Math.min(r.right - m.width, innerWidth - m.width - 8))}px`;
  menu.style.top = `${r.bottom + 4 + m.height > innerHeight - 8 ? Math.max(8, r.top - m.height - 4) : r.bottom + 4}px`;
  $("[role=menuitem]", menu).focus();
}
menu.addEventListener("toggle", (e) => {
  if (e.newState !== "closed" || !menuFor) return;
  menuFor.btn.setAttribute("aria-expanded", "false");
  if (document.activeElement === document.body) menuFor.btn.focus(); // Esc: back to the burger
});
menu.addEventListener("keydown", (e) => {
  const items = $$("[role=menuitem]", menu), k = items.indexOf(document.activeElement);
  const next = { ArrowDown: k + 1, ArrowUp: k - 1, Home: 0, End: items.length - 1 }[e.key];
  if (next !== undefined) { e.preventDefault(); items[(next + items.length) % items.length].focus(); }
  else if (e.key === "Tab") menu.hidePopover();
});
menu.addEventListener("click", (e) => {
  const t = e.target.closest("[data-act]");
  if (!t) return;
  const { kind, i, btn } = menuFor;
  menu.hidePopover();
  btn.focus(); // dialogs return focus here
  ({ tone: toneDlg, plays: playsDlg, send: sendDlg, copy: copyDlg, rename: renameDlg, remove: removeCard })[t.dataset.act](kind, i);
});

// ---------- Easy dialog (add, tone, plays on, send, rename) ----------
const dlg = $("#e-dlg");
let dlgData = {}; // lists shown in the open dialog, indexed by data-v

function openDlg(title, html, focus) {
  $("#e-dlg-title").textContent = title;
  $("#e-dlg-body").innerHTML = html;
  if (!dlg.open) openDialog(dlg);
  ($(focus ?? "[data-act], input, select, button:not([data-close])", $("#e-dlg-body")) ?? $("[data-close]", dlg)).focus();
}
const tile = (act, ic, title, hint, v = "", off = "") => `<button class="tile" data-act="${act}"${v !== "" ? ` data-v="${v}"` : ""}${off ? ` disabled title="${off}"` : ""}>
  <span class="ec-ico" aria-hidden="true">${icon(ic)}</span><span><strong>${esc(title)}</strong>${hint ? `<small>${esc(off || hint)}</small>` : ""}</span></button>`;
const backBtn = (act) => `<button class="btn ghost sm back" data-act="${act}">${icon("back")}<span>Back</span></button>`;
const NOTE = `<p class="note" id="e-note" role="status"></p>`;

function setNote(text, err = false) {
  const n = $("#e-note");
  if (!n) return;
  n.textContent = text;
  n.classList.toggle("err", err);
}
function busy(text) {
  for (const c of $$("button, input, select", $("#e-dlg-body"))) c.disabled = true;
  setNote(text);
}
function unbusy() { for (const c of $$("button, input, select", $("#e-dlg-body"))) if (!c.title) c.disabled = false; }
// A cable could not be made. Driver trouble opens the driver guide, which runs `retry` after
// installing it.
function driverFail(e, retry) {
  unbusy();
  setNote(`${DRIVER_NOTE} ${e}`, true);
  if (isDriverErr(e)) driverGuide(retry);
  else toast(`${DRIVER_NOTE} (${e})`, { kind: "err" });
}
function done(msg) {
  if (dlg.open) dlg.close();
  toast(msg);
}
const full = (what) => toast(`All 8 ${what} are in use. Remove one first.`, { kind: "err" });

// at: a strip index when the Advanced console picks a source for that strip; otherwise the
// next free one is used.
function addInputDlg(at) {
  if (at !== undefined) dlgData.at = at;
  const desk = usedStrips().some((i) => stripKind(i) === "desktop");
  openDlg("Add input", `<div class="tiles">
    ${tile("in-device", "mic", "Microphone or device", "A microphone, line-in or other recording device")}
    ${tile("in-app", "app", "App", "Music, a game or a browser, on its own cable")}
    ${tile("in-desktop", "apps", "Desktop audio", "Everything your PC plays", "", desk ? "Already added" : "")}
    ${tile("in-net", "network", "Network stream", "Audio another computer sends here")}
  </div>`);
}
function addOutputDlg() {
  const toApps = usedBuses().some((b) => busKind(b) === "apps");
  openDlg("Add output", `<div class="tiles">
    ${tile("out-device", "speaker", "Speakers or headphones", "Hear the mix on this PC")}
    ${tile("out-apps", "phone", "To apps (calls/recording)", "Discord, Zoom or OBS hear the mix as a microphone", "", toApps ? "Already added" : "")}
    ${tile("out-net", "network", "Network", "Send the mix to another computer")}
  </div>`);
}

// Devices not yet in the mix (OpenPotato's own cables never are offered).
const freeDevs = (dir) => (dir === "in" ? devices.inputs : devices.outputs).filter((n) => !isOpEnd(n) && !(dir === "in" ? preset.inputs : preset.outputs).includes(n));
function deviceStep(dir) {
  dlgData.list = freeDevs(dir);
  openDlg(dir === "in" ? "Add a microphone or device" : "Add speakers or headphones", `${backBtn(dir === "in" ? "add-in" : "add-out")}
    ${dlgData.list.length ? `<div class="tiles">${dlgData.list.map((n, k) => tile(`pick-${dir}`, dir === "in" ? "mic" : "speaker", devName(n), "", k)).join("")}</div>`
      : `<div class="empty"><strong>Nothing new to add</strong><span>Every ${dir === "in" ? "recording" : "playback"} device is already added. Plug one in and try again.</span></div>`}`, "[data-v]");
}

// One entry per app (music first), and whether it already has an input.
function uniqApps() {
  const seen = new Set();
  return [...apps].sort((a, b) => b.music - a.music || a.name.localeCompare(b.name))
    .filter((a) => !seen.has(a.exe.toLowerCase()) && seen.add(a.exe.toLowerCase()));
}
const appAdded = (a) => preset.strip_meta.some((m) => m.kind === "app" && sameExe(m.app_exe, a.exe));
function appStep() {
  dlgData.list = uniqApps();
  openDlg("Add an app", `${backBtn("add-in")}
    <p class="muted">Each app gets its own virtual cable, so you can mix it on its own. Windows asks for permission to create it.</p>
    ${dlgData.list.length ? `<div class="tiles">${dlgData.list.map((a, k) => tile("pick-app", a.music ? "music" : "app", a.name, a.music ? "Music" : a.exe, k, appAdded(a) ? "Already added" : "")).join("")}</div>`
      : `<div class="empty"><strong>No apps are playing sound</strong><span>Start the app and play something, then refresh.</span><button class="btn sm" data-act="in-app">Refresh</button></div>`}
    ${NOTE}`, "[data-v]:not(:disabled)");
}

function confirmStep(title, back, text, act, button) {
  openDlg(title, `${backBtn(back)}<p>${text}</p>${NOTE}<div class="dlg-actions"><button class="btn primary" data-act="${act}">${button}</button></div>`, `[data-act="${act}"]`);
}

const desktopStep = () => confirmStep("Add desktop audio", "add-in", "OpenPotato becomes your PC's sound output, so everything the PC plays comes in here and you mix it like any input. Your previous output is remembered and comes back when you remove this.", "pick-desktop", "Add desktop audio");

function netInStep() {
  openDlg("Add a network stream", `${backBtn("add-in")}
    <section class="stack"><div class="row"><h3>Streams arriving here</h3><span class="spacer"></span><button class="btn sm" data-act="net-scan">${icon("radar")}<span>Find</span></button></div><div id="e-heard" class="heard"></div></section>
    <section class="stack"><div class="row"><h3>OpenPotato PCs</h3><span class="spacer"></span><button class="btn sm" data-act="net-peers">${icon("radar")}<span>Search</span></button></div><div id="e-peers" class="heard"></div></section>
    <section class="stack"><div class="row"><h3>Everything arriving here</h3><span class="spacer"></span><button class="btn sm" data-act="net-auto">${icon("plus")}<span>Listen</span></button></div><p class="muted">Each source another PC sends (Spotify, desktop audio…) gets its own input.</p></section>
    <form class="stack" data-form="net-in"><h3>Or enter it yourself</h3><div class="fields">
      <div class="field"><label for="en-port">Port</label><input class="input mono" id="en-port" name="port" type="number" min="1" max="65535" value="6980" required></div>
      <div class="field"><label for="en-name">Stream name</label><input class="input" id="en-name" name="name" maxlength="16" placeholder="Every stream, each as its own input"></div>
      <div class="field"><label for="en-from">Sender IP</label><input class="input mono" id="en-from" name="from" placeholder="Any sender" aria-describedby="en-err"></div>
    </div><span class="err" id="en-err" role="alert"></span><div class="dlg-actions"><button class="btn primary">Add stream</button></div></form>`, "[data-act=net-scan]");
  liveHeard();
}

function netOutStep() {
  openDlg("Send to the network", `${backBtn("add-out")}
    <section class="stack"><div class="row"><h3>OpenPotato PCs</h3><span class="spacer"></span><button class="btn sm" data-act="net-peers">${icon("radar")}<span>Search</span></button></div><div id="e-peers" class="heard"></div></section>
    <form class="stack" data-form="net-out"><h3>Or enter an address</h3>${sendFields({ to: "", format: "int16" })}
      <div class="dlg-actions"><button class="btn primary">Add output</button></div></form>`, "[data-act=net-peers]");
}

const QUALITY = { int16: "Standard (16-bit)", int24: "High (24-bit)", float32: "Lossless (32-bit float)" };
const sendFields = (v) => `<div class="field"><label for="es-to">Address (IP:port)</label>
    <input class="input mono" id="es-to" name="to" value="${esc(v.to)}" placeholder="192.168.1.20:6980" required aria-describedby="es-err"></div>
  <span class="err" id="es-err" role="alert"></span>
  <div class="field"><label for="es-fmt">Quality</label><select class="input" id="es-fmt" name="format">${Object.entries({ ...{ [v.format]: v.format }, ...QUALITY })
    .map(([f, t]) => `<option value="${f}"${f === v.format ? " selected" : ""}>${t}</option>`).join("")}</select></div>`;

// Rows for vban_scan / peers results. what: "heard" | "peer-in" | "peer-out" | "peer-fill"
function drawFound(box, list, what, empty) {
  dlgData[what] = list;
  if (what.startsWith("peer")) for (const p of list) knownPeers.set(p.ip, p.name);
  const b = $(`#${box}`);
  if (!b) return;
  const btn = { heard: "Add", "peer-in": "Listen to this PC", "peer-out": "Send here", "peer-fill": "Use" }[what];
  b.innerHTML = list.length ? list.map((x, k) => `<div class="heard-item"><div><strong>${esc(x.name || "(unnamed)")}</strong><br>
      <span class="mono muted">${esc(what === "heard" ? `${x.from} → :${x.port} · ${x.channels} ch` : `${x.ip} · ${x.app} ${x.version}`)}</span></div>
      <button type="button" class="btn sm" data-act="pick-${what}" data-v="${k}">${btn}</button></div>`).join("") : `<p class="muted">${esc(empty)}</p>`;
}

async function find(btn, cmd, args, box, what, empty) {
  btn.disabled = true;
  try { drawFound(box, await invoke(cmd, args), what, empty); }
  catch (e) { drawFound(box, [], what, `Search failed: ${e}`); }
  btn.disabled = false;
}

// ---------- Adding ----------
const target = () => dlgData.at; // read before any await: the dialog may close meanwhile
const slotFor = (at) => at ?? freeSlot(stripUsed, true);

// Undo what a strip's source set up in Windows (app cable and pin, default playback) and its
// network stream. Throws if Windows refuses, so the caller keeps the strip as it is.
async function releaseStrip(i) {
  if (i === undefined || !stripUsed(i)) return;
  const m = sMeta(i), k = stripKind(i);
  if (k === "app") {
    // The app goes back to Windows' default output first, then the running engine lets go of the cable:
    // Windows will not remove a cable device that is still open, which is why deleting failed while audio ran.
    for (const a of apps) if (sameExe(a.exe, m.app_exe)) await invoke("set_app_device", { pid: a.pid, device: null }).catch(() => {});
    if (m.cable_instance && running) {
      preset.vban_in = preset.vban_in.filter((v) => v.strip !== i);
      putStrip(i, null, {});
      await pushGraph();
      await start();
    }
    if (m.cable_instance) {
      try { await removeCableRetry(m.cable_instance); }
      catch (e) {
        // Never block the removal: the input is gone; say plainly what Windows refused.
        console.warn("remove_cable failed", m.cable_instance, String(e));
        toast(`Removed ${m.name || "the input"}, but Windows would not remove its virtual cable (${String(e).replace(/^Error: /, "")}). Close the app that was using it, then restart OpenPotato to clear it.`, { kind: "err", ms: 12000 });
      }
      opCables = opCables.filter((c) => c.instance !== m.cable_instance);
    }
  }
  preset.vban_in = preset.vban_in.filter((v) => v.strip !== i);
  putStrip(i, null, {});
}

// A cable can stay busy for a moment after the engine let go of it: try again a few times.
async function removeCableRetry(instance) {
  let err;
  for (const wait of [0, 700, 1800]) {
    if (wait) await new Promise((r) => setTimeout(r, wait));
    try { return await invoke("remove_cable", { instance }); } catch (e) { err = e; }
  }
  throw err;
}

// Device n becomes a new input (dir "in") or output; at: the strip it replaces (Advanced).
async function addDevice(dir, n, at) {
  const k = at ?? freeSlot(dir === "in" ? stripUsed : busUsed, false);
  if (k === undefined) return full(dir === "in" ? "inputs" : "outputs");
  try { await releaseStrip(at); } catch (e) { return driverFail(e); }
  await change(() => (dir === "in" ? putStrip(k, n, { kind: "device" }) : putBus(k, n, { kind: "device" })), at === undefined);
  done(`${devName(n)} added`);
}

async function addApp(a) {
  const at = target(), i = slotFor(at);
  if (i === undefined) return full("inputs");
  busy(`Creating a cable for ${a.name}. Approve the Windows prompt if it appears…`);
  let cable;
  try { cable = await invoke("create_cable", { name: a.name }); } catch (e) { return driverFail(e, () => addApp(a)); }
  try { await releaseStrip(at); }
  catch (e) { invoke("remove_cable", { instance: cable.instance }).catch(() => {}); return driverFail(e); }
  try { await invoke("set_app_device", { pid: a.pid, device: cable.playback }); }
  catch (e) {
    invoke("remove_cable", { instance: cable.instance }).catch(() => {}); // no half-made input
    unbusy();
    setNote(`Couldn't move ${a.name} onto its cable: ${e}`, true);
    return;
  }
  for (const x of apps) if (x.pid !== a.pid && sameExe(x.exe, a.exe)) invoke("set_app_device", { pid: x.pid, device: cable.playback }).catch(() => {});
  opCables.push(cable);
  repinned.add(a.pid);
  await change(() => putStrip(i, cable.capture, { kind: "app", name: a.name, app_exe: a.exe, cable_instance: cable.instance }), at === undefined);
  done(`${a.name} added. Its sound now comes in here.`);
}

async function ensureCable(name) {
  try { opCables = await invoke("list_op_cables"); } catch { /* keep what we have */ }
  let c = opCable(name);
  if (!c) { c = await invoke("create_cable", { name }); opCables.push(c); }
  return c;
}

async function addDesktop() {
  const at = target(), i = slotFor(at);
  if (i === undefined) return full("inputs");
  busy("Setting up desktop audio. Approve the Windows prompt if it appears…");
  try {
    const c = await ensureCable(DESKTOP);
    await releaseStrip(at);
    await invoke("set_default_playback", { device: c.playback });
    await change(() => putStrip(i, c.capture, { kind: "desktop", name: "Desktop audio" }), at === undefined);
  } catch (e) { return driverFail(e, addDesktop); }
  done("Desktop audio added. Everything your PC plays now comes in here.");
}

async function addToApps() {
  const b = freeSlot(busUsed, true);
  if (b === undefined) return full("outputs");
  busy("Setting up OpenPotato Mic. Approve the Windows prompt if it appears…");
  try {
    const c = await ensureCable(MIC);
    await invoke("set_default_recording", { device: c.capture });
    await change(() => putBus(b, c.playback, { kind: "apps", name: "To apps" }));
  } catch (e) { return driverFail(e, addToApps); }
  done("Apps now hear this mix as your microphone (OpenPotato Mic).");
}

// Listen for every stream a PC (or anyone) sends: each source becomes its own input as it is
// heard (net.rs claims a free input, persistClaims below saves it). No input is used up here.
async function addNetListener(fields, label) {
  const v = { strip: 8, port: 6980, name: "", from: "", jitter_ms: 60, enabled: true, auto: true, ...fields };
  const issue = v.from && !/^[0-9a-f.:]+$/i.test(v.from) ? "Sender must be an IP address, or empty for any." : "";
  if (issue) { if ($("#en-err")) $("#en-err").textContent = issue; else toast(issue, { kind: "err" }); return; }
  if (preset.vban_in.some((o) => o.auto && o.port === v.port && o.from === v.from)) return done("Already listening there.");
  // An older "any stream" input from the same sender merges its sources into one; it would take
  // every packet before the listener does, so it is replaced (its sources come back as inputs).
  const merged = preset.vban_in.filter((o) => !o.auto && !o.name && o.port === v.port && (!v.from || o.from === v.from));
  try { for (const o of merged) await releaseStrip(o.strip); } catch (e) { return toast(`Couldn't change ${stripLabel(merged[0].strip)}: ${e}`, { kind: "err" }); }
  await change(() => { for (const o of merged) clearStrip(o.strip); preset.vban_in.push(v); }, false);
  done(`Listening ${label ? `to ${label}` : "for every stream"} on port ${v.port}. Each source it sends appears here as its own input.${merged.length ? " The merged input it replaces is gone." : ""}`);
}

async function addNetIn(fields, name) {
  if (!fields.name) return addNetListener(fields, name);
  const have = netInFor(preset.vban_in, { port: 6980, name: "", from: "", ...fields });
  if (have && have.strip !== target()) return done(`${stripName(have.strip)} already listens for that stream.`);
  const at = target(), i = slotFor(at);
  if (i === undefined) return full("inputs");
  const v = { strip: i, port: 6980, name: "", from: "", jitter_ms: 60, enabled: true, auto: false, ...fields };
  const issue = v.from && !/^[0-9a-f.:]+$/i.test(v.from) ? "Sender must be an IP address, or empty for any." : "";
  if (issue) { if ($("#en-err")) $("#en-err").textContent = issue; else toast(issue, { kind: "err" }); return; }
  try { await releaseStrip(at); } catch (e) { return toast(`Couldn't change ${stripLabel(i)}: ${e}`, { kind: "err" }); }
  await change(() => { preset.vban_in.push(v); putStrip(i, null, { kind: "network", name: uniqueInputName(name || v.name || "Network stream", v.from) }); }, at === undefined);
  done(`Listening for ${name || v.name || "a stream"} on port ${v.port}.`);
}

async function addNetOut(to, format, name) {
  const issue = outIssue({ to });
  if (issue) { $("#es-err").textContent = issue; $("#es-to")?.setAttribute("aria-invalid", "true"); return; }
  const b = freeSlot(busUsed, true);
  if (b === undefined) return full("outputs");
  const stream = uniqueStreamName(await myStreamName(), outNames());
  await change(() => {
    preset.vban_out.push({ bus: b, strip: null, to, name: stream, format, channels: 2, enabled: true });
    putBus(b, null, { kind: "network", name: name || to });
  });
  done(`Sending the mix to ${name || to}. On that PC, add it as a network stream.`);
}

// ---------- Card actions ----------
const cardName = (kind, i) => (kind === "strip" ? stripName(i) : busName(i));

function toneDlg(kind, i) {
  const name = cardName(kind, i);
  openDlg(`Tone · ${name}`, `${eqPresetHTML(kind, i, "et")}<div class="tone-row lg" role="group" aria-label="${esc(name)} tone">${toneKnobs(kind, i, "et", "lg", name)}</div>
    <p class="muted">Drag a knob up or down (Shift for fine steps), scroll, or use the arrow keys. Double-click a knob to reset it.</p>
    ${loudnessHTML(kind, i, "et")}
    <div class="dlg-actions"><button class="btn ghost" data-tonereset="${kind}-${i}">Reset tone</button><span class="spacer"></span><button class="btn primary" data-close>Done</button></div>`, "[data-knob]");
}

function playsDlg(kind, i) {
  const B = usedBuses();
  openDlg(`${stripName(i)} plays on`, B.length
    ? `<div class="plays" role="group" aria-label="Outputs">${B.map((b) => {
        const echo = isEcho(i, b);
        return `<div class="plays-row"><button class="tog chip-t" data-rt="${i}-${b}" aria-pressed="${preset.graph.strips[i].routes[b]}"${echo ? ` disabled title="This is where desktop audio comes from; playing it here would echo"` : ""}>${icon(OUT_KIND[busKind(b)][0])}<span>${esc(busName(b))}</span></button>
          ${echo ? "" : routeSliderHTML(i, b, "pd")}${limBadge(b)}</div>`;
      }).join("")}</div><p class="muted">Lit outputs play this input. Each slider sets its volume on that output only; above 0 dB the output's limiter keeps it from clipping.</p><div class="dlg-actions"><button class="btn primary" data-close>Done</button></div>`
    : `<div class="empty"><strong>No outputs yet</strong><span>Add speakers, headphones or the network first.</span></div>`, ".chip-t:not(:disabled)");
  syncLimitBadges();
}

// One input on one output: on/off, its own volume, and a shortcut group.
function routeDlg(i, b) {
  const s = preset.graph.strips[i], G = preset.groups ?? [];
  openDlg(`${stripLabel(i)} → ${BUS[b]}`, `<p class="muted">${esc(stripName(i))} on ${esc(busName(b))}</p>
    <label class="switch"><span>Plays here</span><input type="checkbox" role="switch" data-rtsw="${i}-${b}"${s.routes[b] ? " checked" : ""}></label>
    <div class="row">${routeSliderHTML(i, b, "rd")}${limBadge(b)}</div>
    <div class="field"><label for="rd-grp">Add to a shortcut group</label><select class="input" id="rd-grp" data-addgrp="${i}-${b}"><option value="">Choose…</option>
      ${G.map((x) => `<option value="${esc(x.id)}">${esc(x.name)}</option>`).join("")}<option value="new">New group</option></select></div>
    <div class="dlg-actions"><button class="btn primary" data-close>Done</button></div>`, `#rd-rdb-${i}-${b}`);
  syncLimitBadges();
}
document.addEventListener("change", (e) => {
  const d = e.target.dataset;
  if (d.rtsw) { const [i, b] = d.rtsw.split("-").map(Number); setRoute(i, b, e.target.checked); }
  else if (d.addgrp && e.target.value) {
    const [i, b] = d.addgrp.split("-").map(Number), m = { kind: "route", strip: i, bus: b };
    const grp = e.target.value === "new" ? newGroup(`${stripName(i)} on ${busName(b)}`) : preset.groups.find((x) => x.id === e.target.value);
    if (!grp.members.some((n) => sameMember(n, m))) grp.members.push(m);
    save();
    e.target.value = "";
    toast(`Added to "${grp.name}". Give it a shortcut in Settings, Shortcuts.`);
  }
});

function sendDlg(kind, i) {
  const [[v, k] = [{ to: "", format: "int16", enabled: true }, -1]] = sendsOf(kind, i);
  openDlg(`Send ${cardName(kind, i)} over the network`, `<form class="stack" data-form="send" data-k="${k}" data-target="${kind}-${i}">
    ${sendFields(v)}
    <div class="row"><button type="button" class="btn sm" data-act="net-peers">${icon("radar")}<span>Find OpenPotato PCs</span></button></div>
    <div id="e-peers" class="heard"></div>
    <label class="switch"><span>Sending</span><input type="checkbox" role="switch" name="on"${v.enabled !== false ? " checked" : ""}></label>
    <div class="dlg-actions">${k >= 0 ? `<button type="button" class="btn danger" data-act="send-del" data-v="${k}">Stop and remove</button>` : ""}<span class="spacer"></span><button class="btn primary">Save</button></div>
  </form>`, "#es-to");
}

function renameDlg(kind, i) {
  const cur = tagColor(kind, i), m = kind === "strip" ? sMeta(i) : bMeta(i);
  const cable = kind === "strip" && m.kind === "app" && m.cable_instance;
  const sw = (c, label) => `<label class="swatch"${c ? ` style="--sw:${c}"` : ""} title="${label}"><input type="radio" name="color" value="${c}"${c === cur ? " checked" : ""}><span class="vh">${label}</span></label>`;
  openDlg("Name and colour", `<form class="stack" data-form="rename" data-target="${kind}-${i}">
    <div class="field"><label for="er-name">Name</label><input class="input" id="er-name" name="name" maxlength="40" value="${esc(cardName(kind, i))}" required></div>
    <fieldset class="swatches"><legend>Colour</legend>${sw("", "No colour")}${COLORS.map((c, k) => sw(c, `Colour ${k + 1}`)).join("")}</fieldset>
    ${cable ? `<label class="check"><input type="checkbox" name="win"> <span>Also rename its Windows device (Speakers / Microphone "OpenPotato <em>name</em>"). Windows asks for permission.</span></label>` : ""}
    <div class="dlg-actions"><button type="button" class="btn ghost" data-close>Cancel</button><button class="btn primary">Save</button></div></form>`, "#er-name");
  $("#er-name").select();
}

async function removeCard(kind, i) {
  const name = cardName(kind, i), k = kind === "strip" ? stripKind(i) : busKind(i);
  const extra = { app: " Its virtual cable is removed too; Windows may ask for permission.", desktop: " Windows goes back to your previous sound output.",
    apps: " Windows goes back to your previous microphone." }[k] ?? "";
  if (await confirmDialog(`Remove ${name}?`, `It stops playing through OpenPotato.${extra}`, "Remove")) await removeNow(kind, i);
}
async function removeNow(kind, i) {
  const name = cardName(kind, i), k = kind === "strip" ? stripKind(i) : busKind(i);
  try {
    if (kind === "strip") await releaseStrip(i);
    else if (k === "apps") await invoke("restore_default_recording");
  } catch (e) { toast(`Couldn't remove ${name}: ${e}`, { kind: "err" }); return; }
  await change(() => (kind === "strip" ? clearStrip(i) : clearBus(i)));
  toast(`Removed ${name}`);
}

function toggleSend(k) {
  const v = preset.vban_out[k];
  v.enabled = v.enabled === false;
  renderAll();
  restartIfRunning();
}

// ---------- Advanced console: the same sources, picked per strip ----------
// The strip's input <select>: devices, then the Easy sources. App and desktop strips show
// their name as the selected entry.
const ownSource = (i) => stripUsed(i) && stripKind(i) !== "device"; // app, desktop or network
function stripSelectHTML(i) {
  const desk = usedStrips().find((j) => stripKind(j) === "desktop");
  const devs = devices.inputs.filter((n) => !isOpEnd(n));
  const name = stripKind(i) === "network" ? `Network: ${stripName(i)}` : stripName(i);
  return (ownSource(i) ? `<option value="@cur" selected>${esc(name)}</option>` + opts(devs, null, "No input")
    : opts(devs, preset.inputs[i], "No input")) +
    `<optgroup label="Other sources"><option value="@app">Application…</option>` +
    `<option value="@desktop"${desk !== undefined && desk !== i ? ` disabled>Desktop audio (on ${stripLabel(desk)})` : ">Desktop audio"}</option>` +
    `<option value="@net">Network stream…</option></optgroup>`;
}
function busSelectHTML(b) {
  const cur = preset.outputs[b], devs = devices.outputs.filter((n) => !isOpEnd(n));
  return busKind(b) === "apps" ? `<option value="${esc(cur ?? "")}" selected>${esc(busName(b))}</option>` + opts(devs, null, "No output")
    : opts(devs, cur, busKind(b) === "network" ? "Network only" : "No output");
}
// Kind badge for console card headers (nothing for plain devices).
function kindBadge(kind, i) {
  const k = kind === "strip" ? stripKind(i) : busKind(i);
  if (k === "device" || (kind === "strip" ? !stripUsed(i) : !busUsed(i) || k === "network")) return ""; // network buses already show the VBAN tag
  const [ic, text] = (kind === "strip" ? IN_KIND : OUT_KIND)[k];
  return `<span class="kind" title="${esc(text)}">${icon(ic)}<span class="vh">${esc(text)}</span></span>`;
}

async function pickStripSource(i, v, sel) {
  const cur = ownSource(i) ? "@cur" : preset.inputs[i] ?? "", k = stripKind(i);
  sel.value = cur; // stays as it is until the new source is really set up
  if (v === cur) return;
  if ((k === "app" || k === "desktop") && !(await confirmDialog(`Replace ${stripName(i)}?`,
    k === "app" ? "Its virtual cable is removed and the app goes back to its usual output. Windows may ask for permission."
      : "Windows goes back to your previous sound output.", "Replace"))) return;
  if (v === "@app" || v === "@desktop" || v === "@net") {
    dlgData = { at: i };
    if (v === "@app") { try { apps = await invoke("apps"); } catch { /* show what we have */ } appStep(); }
    else if (v === "@desktop") desktopStep();
    else netInStep();
    return;
  }
  try { await releaseStrip(i); } catch (e) { return toast(`Couldn't change ${stripLabel(i)}: ${e}`, { kind: "err" }); }
  await change(() => putStrip(i, v || null, v ? { kind: "device" } : {}), false);
}

async function pickBusOutput(b, v, sel) {
  const cur = preset.outputs[b] ?? "";
  sel.value = cur;
  if (v === cur) return;
  if (busKind(b) === "apps" && !(await confirmDialog(`Replace ${busName(b)}?`, "Apps that record from OpenPotato Mic stop hearing this mix.", "Replace"))) return;
  const net = netOut(b).length > 0;
  await change(() => putBus(b, v || null, v ? { kind: "device" } : net ? { kind: "network", name: bMeta(b).name } : {}), false);
}

// ---------- Polling (apps, for the picker and re-pinning) ----------
// Windows keeps an app on its cable by exe path, but a new process may still start elsewhere;
// move it back once per pid.
function repin() {
  for (const m of preset.strip_meta) {
    if (m.kind !== "app" || !m.app_exe) continue;
    const play = opCables.find((c) => c.instance === m.cable_instance)?.playback;
    if (!play) continue;
    for (const a of apps) if (sameExe(a.exe, m.app_exe) && a.device !== play && !repinned.has(a.pid)) {
      repinned.add(a.pid);
      invoke("set_app_device", { pid: a.pid, device: play }).catch(() => {});
    }
  }
}

async function easyPoll() {
  clearTimeout(pollTimer);
  if (mode === "easy" && !document.hidden && preset) {
    pollDefaults();
    try { apps = await invoke("apps"); repin(); }
    catch (e) { if (`${e}` !== pollErr) { pollErr = `${e}`; toast(`Couldn't list apps: ${e}`, { kind: "err" }); } }
  }
  pollTimer = setTimeout(easyPoll, 500);
}

// ---------- Events ----------
$("#mode").addEventListener("click", () => morph(() => setMode(mode === "easy" ? "advanced" : "easy")));
$("#e-power").addEventListener("click", toggleEngine);
$("#e-add-in").addEventListener("click", () => addInputDlg());
$("#e-add-out").addEventListener("click", () => addOutputDlg());
dlg.addEventListener("close", () => { dlgData = {}; });
document.addEventListener("visibilitychange", () => { if (!document.hidden) easyPoll(); });

$("#view-easy").addEventListener("click", (e) => {
  const t = e.target.closest("button");
  if (!t) return;
  if (t.dataset.menu) {
    if (menuClosed === t) { menuClosed = null; return; } // this press closed its own menu
    openMenu(t);
  } else if (t.dataset.netsw !== undefined) toggleSend(+t.dataset.netsw);
  else if (t.dataset.fixdef) fixDefault(t.dataset.fixdef);
});

dlg.addEventListener("click", async (e) => {
  const t = e.target.closest("[data-act]");
  if (!t || t.disabled) return;
  const v = +t.dataset.v, form = t.closest("form");
  switch (t.dataset.act) {
    case "add-in": return addInputDlg();
    case "add-out": return addOutputDlg();
    case "in-device": return deviceStep("in");
    case "out-device": return deviceStep("out");
    case "in-app":
      try { apps = await invoke("apps"); } catch { /* show what we have */ }
      return appStep();
    case "in-desktop": return desktopStep();
    case "out-apps": return confirmStep("Send to apps", "add-out", "OpenPotato Mic becomes your PC's default microphone, so call and recording apps hear this mix. Your previous microphone is remembered and comes back when you remove this.", "pick-apps", "Use OpenPotato Mic");
    case "in-net": return netInStep();
    case "out-net": return netOutStep();
    case "pick-in": return addDevice("in", dlgData.list[v], target());
    case "pick-out": return addDevice("out", dlgData.list[v]);
    case "pick-app": return addApp(dlgData.list[v]);
    case "pick-desktop": return addDesktop();
    case "pick-apps": return addToApps();
    case "net-scan": return find(t, "vban_scan", { port: 6980, bind: preset.bind_ip ?? "" }, "e-heard", "heard", "No streams arrived on port 6980. The other PC must send to this PC's address.");
    case "net-peers": {
      const what = form?.dataset.form === "send" ? "peer-fill" : $("[data-form=net-out]") ? "peer-out" : "peer-in";
      return find(t, "peers", { bind: preset.bind_ip ?? "" }, "e-peers", what, "No other OpenPotato PCs found. They need “Let other PCs find this one” turned on.");
    }
    case "copy-apply": return applyCopyDlg();
    case "net-auto": return addNetListener({ port: 6980 });
    case "listen-del": {
      const k = +v, who = preset.vban_in[k]?.from || "any PC";
      await change(() => preset.vban_in.splice(k, 1), false);
      return toast(`Stopped listening for new streams from ${who}. Inputs already created stay.`);
    }
    case "heard-all": return addAllHeard();
    case "pick-heard": { const h = dlgData.heard.find((x) => x.key === v) ?? dlgData.heard[v]; return addNetIn({ port: h.port, name: h.name, from: h.from }, h.name); }
    case "pick-peer-in": { const p = dlgData["peer-in"][v]; return addNetIn({ from: p.ip, port: p.vban_port ?? 6980 }, p.name); }
    case "pick-peer-out": { const p = dlgData["peer-out"][v]; return addNetOut(`${p.ip}:${p.vban_port ?? 6980}`, $("#es-fmt").value, p.name); }
    case "pick-peer-fill": { const p = dlgData["peer-fill"][v]; $("#es-to").value = `${p.ip}:${p.vban_port ?? 6980}`; return $("#es-to").focus(); }
    case "send-del": {
      preset.vban_out.splice(v, 1);
      renderAll();
      restartIfRunning();
      return done("Network sending removed");
    }
  }
});

dlg.addEventListener("submit", async (e) => {
  e.preventDefault();
  const f = e.target, d = f.dataset, val = (n) => f.elements[n]?.value.trim() ?? "";
  if (d.form === "net-in") {
    $("#en-err").textContent = "";
    return addNetIn({ port: +val("port"), name: val("name"), from: val("from") });
  }
  if (d.form === "net-out") return addNetOut(val("to"), val("format"));
  const [kind, n] = d.target.split("-"), i = +n;
  if (d.form === "rename") {
    const m = kind === "strip" ? sMeta(i) : bMeta(i);
    m.kind ||= kind === "strip" ? stripKind(i) : busKind(i);
    m.name = val("name");
    m.color = f.elements.color?.value ?? "";
    if (f.elements.win?.checked && m.cable_instance) {
      busy("Renaming the Windows device. Approve the Windows prompt if it appears…");
      let c;
      try { c = await invoke("rename_cable", { instance: m.cable_instance, name: m.name }); }
      catch (e) { unbusy(); return setNote(`Couldn't rename the Windows device: ${e}`, true); }
      opCables = opCables.filter((x) => x.instance !== c.instance).concat([{ ...c, instance: c.instance.toUpperCase() }]);
      preset.inputs[i] = c.capture; // the endpoint names follow the device name
      for (const a of apps) if (sameExe(a.exe, m.app_exe)) invoke("set_app_device", { pid: a.pid, device: c.playback }).catch(() => {});
      renderAll();
      await pushGraph();
      await restartIfRunning();
      return done(`Renamed to ${m.name}, in Windows too`);
    }
    renderAll();
    save();
    return done(`Saved ${m.name}`);
  }
  if (d.form === "send") {
    const to = val("to"), issue = outIssue({ to });
    $("#es-err").textContent = issue;
    $("#es-to").setAttribute("aria-invalid", String(!!issue));
    if (issue) return $("#es-to").focus();
    const k = +d.k, old = preset.vban_out[k];
    const v = { ...old, bus: kind === "bus" ? i : 0, strip: kind === "strip" ? i : null, to, format: val("format"), channels: 2, enabled: f.elements.on.checked,
      name: old?.name ?? uniqueStreamName(kind === "strip" ? cardName(kind, i) : await myStreamName(), outNames()) };
    if (k >= 0) preset.vban_out[k] = v; else preset.vban_out.push(v);
    renderAll();
    restartIfRunning();
    done(v.enabled ? `Sending ${cardName(kind, i)} to ${to}` : "Network sending saved, turned off");
  }
});

// Desktop audio and To apps are always there while the system devices exist. Returns
// whether the preset changed (dry: only check).
function ensureSystem(dry = false) {
  const d = opCable(DESKTOP), m = opCable(MIC);
  let changed = false;
  if (d) {
    const i = ALL.find((k) => sMeta(k).kind === "desktop"), at = i ?? freeSlot(stripUsed, true);
    if (at !== undefined && preset.inputs[at] !== d.capture) {
      changed = true;
      if (!dry) putStrip(at, d.capture, { kind: "desktop", name: sMeta(at).kind === "desktop" ? sMeta(at).name : "Desktop audio" });
    }
  }
  if (m) {
    const b = ALL.find((k) => bMeta(k).kind === "apps"), at = b ?? freeSlot(busUsed, true);
    if (at !== undefined && preset.outputs[at] !== m.playback) {
      changed = true;
      if (!dry) putBus(at, m.playback, { kind: "apps", name: bMeta(at).kind === "apps" ? bMeta(at).name : "To apps" });
    }
  }
  return changed;
}
const isSystem = (kind, i) => (kind === "strip" ? stripKind(i) === "desktop" && !!opCable(DESKTOP) : busKind(i) === "apps" && !!opCable(MIC));

// Is Windows still using OpenPotato's devices? (A new headset or the user may have changed it.)
function defWarn(kind, i) {
  if (!defSt || !isSystem(kind, i)) return "";
  const [cur, want, flow, what] = kind === "strip"
    ? [defSt.playback, opCable(DESKTOP).playback, "playback", "PC sound goes to"]
    : [defSt.recording, opCable(MIC).capture, "recording", "Apps record from"];
  if (!cur || cur === want) return "";
  return `<p class="ec-warn" role="status">${icon("shield")}<span>${what} <strong>${esc(cur)}</strong>, not OpenPotato.</span>
    <button class="btn sm" data-fixdef="${flow}">Fix</button></p>`;
}
async function pollDefaults(force = false) {
  if (!force && Date.now() - defAt < 2000) return;
  defAt = Date.now();
  const old = defSt;
  try { defSt = await invoke("default_status"); } catch { defSt = null; }
  if (JSON.stringify(defSt) === JSON.stringify(old)) return;
  // Re-rendering would close an open menu or pull focus; try again on the next poll.
  if (menu.matches(":popover-open") || $("dialog[open]")) { defSt = old; defAt = 0; return; }
  renderEasy();
}
async function fixDefault(flow) {
  const c = opCable(flow === "playback" ? DESKTOP : MIC);
  if (!c) return;
  try { await invoke(flow === "playback" ? "set_default_playback" : "set_default_recording", { device: flow === "playback" ? c.playback : c.capture }); }
  catch (e) { return toast(`Couldn't change the Windows default: ${e}`, { kind: "err" }); }
  await pollDefaults(true);
  toast(flow === "playback" ? "PC sound goes through OpenPotato again" : "Apps record from OpenPotato Mic again");
}

async function initEasy() {
  syncModeButton();
  applyMinWidth(); // also when the app starts straight in Advanced
  try { opCables = await invoke("list_op_cables"); } catch { /* no driver: app and desktop inputs explain when used */ }
  if (ensureSystem(true)) await change(() => ensureSystem());
  renderEasy();
  pollDefaults(true);
  easyPoll();
}


// An input's label: the stream name, with the sender after it when another input already has it.
const uniqueInputName = (name, from) => (usedStrips().some((j) => stripName(j) === name) ? `${name} · ${knownPeers.get(from) ?? from}`.slice(0, 40) : name);

// ---------- Streams heard by automatic listeners ----------
// The engine hands each new (sender, stream name) a free input; save it as a named entry so its
// volume, mute, EQ, routing and jitter come back after a restart (which binds the same input).
function persistClaims(claims) {
  let changed = false;
  for (const c of claims) {
    if (preset.vban_in.some((v) => !v.auto && v.strip === c.strip && v.name === c.name && v.from === c.from)) continue;
    if (preset.inputs[c.strip] || preset.vban_in.some((v) => !v.auto && v.strip === c.strip)) continue; // taken meanwhile
    preset.vban_in.push({ strip: c.strip, port: c.port, name: c.name, from: c.from, jitter_ms: c.jitter_ms, enabled: true, auto: false });
    putStrip(c.strip, null, { kind: "network", name: uniqueInputName(c.name || "Unnamed stream", c.from) });
    moveToEnd("strip", c.strip);
    if (mode === "easy") for (const b of usedBuses()) if (!isEcho(c.strip, b)) preset.graph.strips[c.strip].routes[b] = true;
    changed = true;
  }
  if (changed) { renderAll(); pushGraph(); }
}

// Silent network inputs step back (grey, "No audio"); streams that found no free input are listed.
let listenSig = "";
function drawListeners(st) {
  for (const n of st.net) {
    if (n.dir !== "in" || (n.auto && !n.claimed)) continue;
    $(`[data-ch="strip-${n.strip}"]`)?.toggleAttribute("data-idle", n.state === "timeout" || n.state === "waiting");
  }
  const rows = preset.vban_in.map((v, k) => [v, k]).filter(([v]) => v.auto && v.enabled !== false).map(([v, k]) => {
    const lost = st.heard.filter((h) => h.port === v.port && (!v.from || h.from === v.from)
      && !preset.vban_in.some((o) => !o.auto && o.port === h.port && o.name === h.name && (!o.from || o.from === h.from)));
    const warn = st.running && lost.length && !st.claims.some((c) => lost.some((h) => h.name === c.name && h.from === c.from)) ? lost : [];
    // The listener itself is silent. Only the "no free input" warning is shown (with the way to stop it).
    if (!warn.length) return "";
    return `<div class="listen warn"><span>${icon("network")} <strong>No free input for ${esc(warn.map((h) => h.name || "(unnamed)").join(", "))}.</strong> Remove an input to make room.</span>
      <button class="btn sm" data-act="listen-del" data-v="${k}" aria-label="Stop listening for streams from ${esc(v.from || "any PC")}">Stop</button></div>`;
  });
  const html = rows.join("");
  if (html !== listenSig) { listenSig = html; $("#e-listen").innerHTML = html; }
}


// ---------- Copy settings (copy.js) ----------
// One input or output's preferences onto others, with a preview of what changes and an Undo.
const copyRules = { canRoute: (s, b) => !isEcho(s, b) };
const copyLabel = Object.fromEntries(COPY_PARTS.map((x) => [x.id, x.label]));
function copyDlg(kind, i) {
  dlgData.copy = { kind, i };
  const parts = COPY_PARTS.filter((x) => x.on.includes(kind));
  const others = [...usedStrips().map((j) => ["strip", j]), ...usedBuses().map((j) => ["bus", j])].filter(([k, j]) => !(k === kind && j === i));
  openDlg(`Copy settings from ${cardName(kind, i)}`, `
    <p class="muted">Names, devices and network addresses are never copied. Between an input and an output only volume, tone and loudness apply.</p>
    <fieldset class="stack"><legend class="label">What to copy</legend>${parts.map((x) => `<label class="check"><input type="checkbox" data-copy="part" value="${x.id}" checked><span>${esc(x.label)}</span></label>`).join("")}</fieldset>
    <fieldset class="stack"><legend class="label">Copy to</legend>${others.map(([k, j]) => `<label class="check"><input type="checkbox" data-copy="to" value="${k}-${j}"><span>${esc(cardName(k, j))} <small class="muted">${k === "strip" ? "input" : "output"}</small></span></label>`).join("") || `<p class="muted">There is nothing else to copy to.</p>`}</fieldset>
    <div id="e-copy-prev" class="note" role="status" aria-live="polite"></div>
    <div class="dlg-actions"><button class="btn primary" data-act="copy-apply" disabled>Copy</button></div>`, "[data-copy=to]");
  drawCopyPreview();
}
function copySel() {
  const d = $("#e-dlg-body");
  return { parts: $$("[data-copy=part]:checked", d).map((c) => c.value), targets: $$("[data-copy=to]:checked", d).map((c) => c.value.split("-")).map(([k, j]) => [k, +j]) };
}
function drawCopyPreview() {
  const { kind, i } = dlgData.copy, { parts, targets } = copySel();
  const pv = previewCopy(preset, kind, i, targets, parts, copyRules), n = pv.filter((r) => r.parts.length).length;
  $("#e-copy-prev").innerHTML = pv.length ? pv.map((r) => `<div><strong>${esc(cardName(r.kind, r.i))}</strong>: ${r.parts.length ? r.parts.map((id) => esc(copyLabel[id])).join(", ") : "nothing changes"}</div>`).join("") : "Pick where to copy to.";
  const b = $("[data-act=copy-apply]");
  b.disabled = !n;
  b.textContent = n ? `Copy to ${n} ${n === 1 ? "item" : "items"}` : "Copy";
}
$("#e-dlg").addEventListener("change", (e) => { if (e.target.closest("[data-copy]") && dlgData.copy) drawCopyPreview(); });
async function applyCopyDlg() {
  const { kind, i } = dlgData.copy, { parts, targets } = copySel(), snap = copySnapshot(preset);
  const res = applyCopy(preset, kind, i, targets, parts, copyRules).filter((r) => r.parts.length);
  if (!res.length) return;
  const net = res.some((r) => r.parts.some((p) => p === "jitter" || p === "send")); // these need the engine restarted
  const refresh = async () => { renderAll(); await pushGraph(); if (net) await restartIfRunning(); };
  if (dlg.open) dlg.close();
  await refresh();
  toast(`Copied ${cardName(kind, i)}'s settings to ${res.length} ${res.length === 1 ? "item" : "items"}`, {
    action: "Undo", ms: 12000, onAction: async () => { copyRestore(preset, snap); await refresh(); toast("Copy undone"); },
  });
}


// ---------- Streams arriving here: one live row per stream ----------
// One row per (sender, port, stream name): its level and channels, greyed when it goes quiet and
// dropped after a while. Scans port 6980 (or, while a session already listens there, reads what
// that session hears) until the dialog closes.
const knownPeers = new Map(); // sender IP -> PC name, from OpenPotato PC searches
const heardKey = (h) => `${h.from}|${h.port}|${h.name}`;
const heardAdded = (h) => preset.vban_in.some((v) => v.enabled !== false && v.port === h.port && (v.auto ? !v.from || v.from === h.from
  : (!v.name || v.name === h.name) && (!v.from || v.from === h.from)));
async function liveHeard() {
  const token = (dlgData.live = Symbol()), rows = new Map(), bind = preset.bind_ip ?? "";
  invoke("peers", { bind }).then((l) => { if (dlgData.live === token) drawFound("e-peers", l, "peer-in", "No other OpenPotato PCs found. They need “Let other PCs find this one” turned on."); }).catch(() => {});
  while (dlgData.live === token && dlg.open && $("#e-heard")) {
    const [list, scanned] = await heardNow(bind);
    if (dlgData.live !== token || !$("#e-heard")) return;
    const now = performance.now();
    for (const h of list) rows.set(heardKey(h), { ...h, key: heardKey(h), seen: now });
    for (const [k, r] of rows) if (now - r.seen > 10000) rows.delete(k);
    dlgData.heard = [...rows.values()].sort((a, b) => a.name.localeCompare(b.name) || a.from.localeCompare(b.from));
    drawLiveHeard(now);
    if (!scanned) await new Promise((r) => setTimeout(r, 500));
  }
}
// Streams arriving on port 6980; while a session already listens there, what it hears.
async function heardNow(bind) {
  try { return [await invoke("vban_scan", { port: 6980, bind }), true]; }
  catch { return [((await invoke("status").catch(() => null))?.heard ?? []).filter((h) => h.port === 6980 && h.age_ms < 1500), false]; }
}
function drawLiveHeard(now) {
  const rows = dlgData.heard ?? [], box = $("#e-heard");
  if (!box) return;
  const free = rows.filter((h) => !heardAdded(h));
  box.innerHTML = rows.length ? (free.length > 1 ? `<div class="row"><span class="spacer"></span><button type="button" class="btn sm" data-act="heard-all">${icon("plus")}<span>Add all ${free.length}</span></button></div>` : "") +
    rows.map((h) => {
      const idle = now - h.seen > 3000, who = knownPeers.get(h.from), added = heardAdded(h);
      return `<div class="heard-item${idle ? " idle" : ""}"><div><strong>${esc(h.name || "(unnamed)")}</strong>${idle ? ` <small class="muted">no audio</small>` : ""}<br>
        <span class="mono muted">${esc(who ? `${who} · ${h.from}` : h.from)} → :${h.port} · ${h.channels} ch</span>
        <div class="hmeter" aria-hidden="true"><i class="cover" style="transform:scaleX(${1 - (idle ? 0 : levelFrac(h.peak))})"></i></div></div>
        ${added ? `<span class="muted">Added</span>` : `<button type="button" class="btn sm" data-act="pick-heard" data-v="${esc(h.key)}">Add</button>`}</div>`;
    }).join("") : `<p class="muted">Listening on port 6980… Nothing is arriving yet. The other PC must send to this PC's address.</p>`;
}
async function addAllHeard() {
  for (const h of (dlgData.heard ?? []).filter((x) => !heardAdded(x))) {
    if (slotFor(target()) === undefined && h.name) { toast("No free input for the rest. Remove one first.", { kind: "err" }); return; }
    await addNetIn({ port: h.port, name: h.name, from: h.from }, h.name);
  }
}

// ---------- Phone remote: add and remove (settings.js checks the phone's JSON first) ----------
// The phone adds by key: a device name, an app exe or a heardKey, resolved here against what
// is really free, so a stale or forged key does nothing.
let phoneHeard = []; // streams the last phone scan found
let phoneScanning = false;
function phoneAdds() {
  const dev = (dir) => freeDevs(dir).map((n) => ({ key: n, name: devName(n) }));
  return { inputs: dev("in"), outputs: dev("out"),
    apps: uniqApps().filter((a) => !appAdded(a)).map((a) => ({ key: a.exe, name: a.name, music: !!a.music })),
    desktop: !usedStrips().some((i) => stripKind(i) === "desktop"),
    net: phoneHeard.filter((h) => !heardAdded(h)).map((h) => ({ key: heardKey(h), name: h.name || "(unnamed)", from: knownPeers.get(h.from) ?? h.from })),
    error: phoneErr && Date.now() - phoneErr.at < 20000 ? phoneErr.msg : null };
}
let phoneErr = null; // the last failed phone add (the PC shows it as a toast; the phone shows it too)
async function phoneScan() {
  if (phoneScanning) return;
  phoneScanning = true;
  try {
    const [d, a, [h]] = await Promise.all([invoke("devices").catch(() => null), invoke("apps").catch(() => null), heardNow(preset.bind_ip ?? "")]);
    if (d && JSON.stringify(d) !== JSON.stringify(devices)) { devices = d; renderAll(); }
    if (a) apps = a;
    phoneHeard = h;
  } finally { phoneScanning = false; }
}
// Phone adds run one at a time (an app's cable waits on a Windows prompt); error toasts raised
// while adding are passed back to the phone through phoneAdds().error.
let phoneQueue = Promise.resolve();
function phoneAdd(what, key) {
  phoneQueue = phoneQueue.then(async () => {
    const real = toast;
    toast = (msg, o) => { if (o?.kind === "err") phoneErr = { msg: String(msg), at: Date.now() }; return real(msg, o); };
    try { await phoneAddNow(what, key); } catch (e) { toast(String(e), { kind: "err" }); } finally { toast = real; }
  });
  return phoneQueue;
}
// The phone always takes the next free slot: once the key is known, drop any desktop dialog (and the strip it targets).
function closeForPhone() {
  if (dlg.open) dlg.close();
  dlgData = {};
}
async function phoneAddNow(what, key) {
  if (what === "in" || what === "out") { if (freeDevs(what).includes(key)) { closeForPhone(); return addDevice(what, key); } }
  else if (what === "app") { const a = uniqApps().find((x) => x.exe === key && !appAdded(x)); if (a) { closeForPhone(); return addApp(a); } }
  else if (what === "desktop") { if (phoneAdds().desktop) { closeForPhone(); return addDesktop(); } }
  else if (what === "net") {
    const h = phoneHeard.find((x) => heardKey(x) === key && !heardAdded(x));
    if (h) { closeForPhone(); return addNetIn({ port: h.port, name: h.name, from: h.from }, h.name); }
  }
}
// The phone asked "are you sure" already; system devices are not removable here either.
function phoneRemove(kind, i) {
  if ((kind === "strip" ? stripUsed(i) : busUsed(i)) && !isSystem(kind, i)) return removeNow(kind, i);
}
