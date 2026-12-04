// Move from VoiceMeeter: pick a VoiceMeeter settings file (found automatically or chosen),
// review what it becomes, and import. Inputs fed by a virtual cable an app plays into
// (VoiceMeeter users route Spotify to CABLE-C by hand) can become that app's own OpenPotato
// cable. Uses the Easy dialog (openDlg/busy/done from easy.js). Loaded after easy.js.
"use strict";

let mig = null; // { files, name, preset, notes, vmRunning, choice: {strip: {name, exe} | null}, typing: {strip: true} }

const bracket = (n) => (n ?? "").match(/\(([^()]*(?:\([^()]*\)[^()]*)*)\)\s*$/)?.[1] ?? "";
// Apps whose sound currently goes into the cable this input records from.
const appsOnCable = (input) => apps.filter((a) => a.device && bracket(a.device) && bracket(a.device) === bracket(input));
const isCableDev = (n) => /cable|virtual/i.test(n ?? "") && !isOpEnd(n);
const uniqApps = () => [...new Map(apps.map((a) => [a.exe.toLowerCase(), a])).values()];
// Apps people commonly give their own cable; only used to read a VoiceMeeter label, never to guess.
const KNOWN = ["Discord", "Spotify", "Chrome", "Firefox", "Edge", "OBS", "Teams", "Zoom", "Skype", "Steam", "VLC", "Slack", "TeamSpeak", "Mumble", "WhatsApp", "Telegram", "YouTube Music", "Apple Music", "Tidal", "Deezer"];
const exeOf = (name) => `${name.replace(/[^\w.-]+/g, "")}.exe`;
// The app a VoiceMeeter input label names, e.g. "Own Spotify" -> Spotify; running apps first.
function labelApp(label) {
  const l = (label ?? "").toLowerCase();
  if (!l) return null;
  const run = uniqApps().find((a) => l.includes(a.name.toLowerCase()) || l.includes(a.exe.toLowerCase().replace(/\.exe$/, "")));
  if (run) return { name: run.name, exe: run.exe };
  const k = KNOWN.filter((n) => l.includes(n.toLowerCase())).sort((a, b) => b.length - a.length)[0]; // "TeamSpeak", not "Teams"
  return k ? { name: k, exe: exeOf(k) } : null;
}
const keyOf = (c) => (c ? c.exe.toLowerCase() : "");

async function openMigrate(file) {
  mig = { files: [], choice: {} };
  try { apps = await invoke("apps"); } catch { /* apps are optional here */ }
  if (file) return migReview(file.name, await file.text());
  openDlg("Move from VoiceMeeter", `<p class="muted">Looking for VoiceMeeter settings on this PC…</p>`);
  try { mig.files = await invoke("voicemeeter_files"); } catch { mig.files = []; }
  migPick();
}

function migPick() {
  const when = (s) => (s ? new Date(s * 1000).toLocaleString() : "");
  openDlg("Move from VoiceMeeter", `<div class="stack">
    <p>OpenPotato reads VoiceMeeter's settings and builds the same desk: devices, names, routing, levels and network streams.</p>
    ${mig.files.length ? `<fieldset class="stack mig-files"><legend>Settings found on this PC</legend>
      ${mig.files.map((f, k) => `<label class="check"><input type="radio" name="mig-file" value="${k}"${k === 0 ? " checked" : ""}>
        <span><strong>${esc(f.path.split(/[\\/]/).pop())}</strong><br><small class="muted">${esc(f.path)} · ${esc(when(f.modified))}</small></span></label>`).join("")}
    </fieldset>` : `<div class="empty"><strong>No VoiceMeeter settings found</strong><span>In VoiceMeeter, use Menu › Save Settings, then choose that file here.</span></div>`}
    <div class="dlg-actions"><button type="button" class="btn" data-act="mig-browse">Choose a file…</button><span class="spacer"></span>
      <button type="button" class="btn primary" data-act="mig-next"${mig.files.length ? "" : " disabled"}>Next</button></div>
    ${NOTE}</div>`, "[data-act=mig-next]:not(:disabled), [data-act=mig-browse]");
}

async function migReview(name, xml) {
  let r;
  try { r = await invoke("import_voicemeeter", { xml }); }
  catch (e) { toast(`${name}: ${e}`, { kind: "err" }); return; }
  [mig.preset, mig.notes] = r;
  mig.name = name;
  mig.preset = withDefaults(await invoke("normalize", { preset: mig.preset }));
  try { mig.vmRunning = await invoke("voicemeeter_running"); } catch { mig.vmRunning = false; }
  // Suggest an app per cable input only from this user's own data: an app playing into that
  // cable right now, else the app the input's VoiceMeeter label names. Each app once.
  mig.typing = {};
  const taken = new Set();
  for (let i = 0; i < 8; i++) {
    const dev = mig.preset.inputs[i];
    if (!isCableDev(dev)) continue;
    const on = appsOnCable(dev)[0];
    const c = on ? { name: on.name, exe: on.exe } : labelApp(mig.preset.strip_meta[i].name);
    mig.choice[i] = c && !taken.has(keyOf(c)) ? c : null;
    if (mig.choice[i]) taken.add(keyOf(c));
  }
  migDraw();
}

// What goes on cable input i: keep the VB-Cable, or give one app its own OpenPotato cable.
function cablePick(i, m, dev) {
  const cur = mig.choice[i];
  const usedElsewhere = (c) => Object.entries(mig.choice).some(([j, x]) => +j !== i && keyOf(x) === keyOf(c));
  const opts = new Map(); // exe -> {name, exe, why}
  const add = (c, why) => { if (c && !opts.has(keyOf(c))) opts.set(keyOf(c), { ...c, why }); };
  for (const a of appsOnCable(dev)) add({ name: a.name, exe: a.exe }, "plays into this cable now");
  add(labelApp(m.name), "your label");
  add(cur, "");
  for (const a of uniqApps()) add({ name: a.name, exe: a.exe }, "running");
  const typing = mig.typing[i];
  return `<label class="vh" for="mig-c${i}">What uses ${esc(devName(dev))}</label>
    <select class="input sm" id="mig-c${i}" data-mig="${i}">
      <option value=""${!cur && !typing ? " selected" : ""}>Keep using ${esc(devName(dev))}</option>
      ${[...opts.values()].map((c) => `<option value="${esc(c.exe)}"${!typing && keyOf(cur) === keyOf(c) ? " selected" : ""}${usedElsewhere(c) ? " disabled" : ""}>${esc(c.name)} : own cable${c.why ? ` (${esc(c.why)})` : ""}${usedElsewhere(c) ? " (already on another input)" : ""}</option>`).join("")}
      <option value="other"${typing ? " selected" : ""}>Another app…</option>
    </select>
    ${typing ? `<label class="vh" for="mig-o${i}">App name</label><input class="input sm" id="mig-o${i}" data-migname="${i}" placeholder="App name, e.g. Discord" value="${esc(cur?.name ?? "")}" maxlength="40">` : ""}
    ${cur && !uniqApps().some((a) => keyOf(a) === keyOf(cur)) ? `<small class="hint">${esc(cur.name)} isn't making sound right now; it moves onto its cable the first time it does.</small>` : ""}`;
}

function migDraw() {
  dlg.classList.add("wide");
  const p = mig.preset;
  const dot = (c) => `<i class="mig-dot"${/^#[0-9a-f]{6}$/i.test(c) ? ` style="--tag:${c}"` : ""} aria-hidden="true"></i>`;
  const inRow = (i) => {
    const m = p.strip_meta[i], dev = p.inputs[i], net = p.vban_in.find((v) => v.strip === i && v.enabled !== false);
    const from = m.kind === "desktop" ? "Everything the PC plays (OpenPotato Desktop)" : dev ? dev : net ? `Network: ${net.name || "any stream"} from ${net.from || "any PC"}` : "";
    if (!from) return "";
    const pick = isCableDev(dev) ? cablePick(i, m, dev) : "";
    return `<li>${dot(m.color)}<div><strong>${esc(m.name || stripLabel(i))}</strong><small class="muted">${esc(from)}</small>${pick}</div></li>`;
  };
  const outRow = (b) => {
    const m = p.bus_meta[b], dev = p.outputs[b];
    const to = m.kind === "apps" ? "Calls and recording apps (OpenPotato Mic)" : dev || (p.vban_out.some((v) => v.bus === b) ? "Network" : "");
    return to ? `<li>${dot(m.color)}<div><strong>${esc(m.name || BUS[b])}</strong><small class="muted">${esc(to)}</small></div></li>` : "";
  };
  const nIn = p.vban_in.length, nOut = p.vban_out.length;
  openDlg("Review your VoiceMeeter setup", `<div class="stack">
    ${mig.vmRunning ? `<p class="ec-warn" role="status">${icon("shield")}<span>VoiceMeeter is running and keeps your devices to itself. Close it (right-click its icon near the clock, Exit) before turning audio on here.</span><button type="button" class="btn sm" data-act="mig-recheck">Check again</button></p>` : ""}
    <div class="mig-cols"><section><h3>Inputs</h3><ul class="mig-list">${[0, 1, 2, 3, 4, 5, 6, 7].map(inRow).join("")}</ul></section>
      <section><h3>Outputs</h3><ul class="mig-list">${[0, 1, 2, 3, 4, 5, 6, 7].map(outRow).join("")}</ul></section></div>
    <p class="muted">${nIn} incoming and ${nOut} outgoing network stream${nIn + nOut === 1 ? "" : "s"}, with the same addresses and names.</p>
    ${mig.notes.length ? `<details><summary>What changes (${mig.notes.length})</summary><ul class="su-list">${mig.notes.map((n) => `<li>${esc(n)}</li>`).join("")}</ul></details>` : ""}
    <label class="check"><input type="checkbox" id="mig-keep" checked> <span>Keep my current setup as the config “Before VoiceMeeter import”</span></label>
    <p class="hint">The imported setup is saved as a config too; manage both in Settings › Configs.</p>
    <div class="dlg-actions"><button type="button" class="btn ghost" data-act="mig-back">Back</button><span class="spacer"></span>
      <button type="button" class="btn primary" data-act="mig-apply">Import</button></div>
    ${NOTE}</div>`, "[data-act=mig-apply]");
}

async function migApply() {
  if ($("#mig-keep")?.checked) savePreset("Before VoiceMeeter import");
  const p = structuredClone(mig.preset);
  const conv = Object.entries(mig.choice).filter(([, c]) => c?.name).map(([i, c]) => [+i, c]);
  busy(conv.length ? "Creating a cable for each app. Approve the Windows prompt if it appears…" : "Importing…");
  let made = [], cableErr = "";
  if (conv.length) {
    try { made = await invoke("create_cables", { names: conv.map(([, a]) => a.name) }); }
    catch (e) { cableErr = `${e}`; }
  }
  conv.forEach(([i, a], k) => {
    const c = made[k];
    if (!c) return; // no cable: the input keeps using its VB-Cable, which still works
    p.inputs[i] = c.capture;
    Object.assign(p.strip_meta[i], { kind: "app", app_exe: a.exe, cable_instance: c.instance, name: p.strip_meta[i].name || a.name });
    opCables.push(c);
    for (const x of apps) if (sameExe(x.exe, a.exe)) invoke("set_app_device", { pid: x.pid, device: c.playback }).catch(() => {});
  });
  const ok = await loadPreset(p, `Imported ${mig.name}`);
  if (!ok) return unbusy();
  if (ensureSystem(true)) await change(() => ensureSystem(), false);
  const cname = `VoiceMeeter: ${mig.name.replace(/\.xml$/i, "")}`;
  savePreset(cname, "voicemeeter");
  setActiveConfig(cname);
  done(cableErr ? `Imported. App cables were not created (${cableErr}); those inputs keep using VB-Cable.`
    : `Moved from VoiceMeeter${made.length ? `, with ${made.length} app cable${made.length > 1 ? "s" : ""}` : ""}.${mig.vmRunning ? " Close VoiceMeeter before turning audio on." : ""}`);
  if (isDriverErr(cableErr)) driverGuide(); // after installing it, importing again gives each app its cable
}

dlg.addEventListener("click", async (e) => {
  const t = e.target.closest("[data-act]");
  if (!t || t.disabled || !mig) return;
  switch (t.dataset.act) {
    case "mig-browse": return $("#vm-file").click();
    case "mig-next": {
      const f = mig.files[+($("[name=mig-file]:checked")?.value ?? 0)];
      return f && migReview(f.path.split(/[\\/]/).pop(), f.xml);
    }
    case "mig-back": return migPick();
    case "mig-recheck":
      try { mig.vmRunning = await invoke("voicemeeter_running"); } catch { /* keep */ }
      return migDraw();
    case "mig-apply": return migApply();
  }
});
dlg.addEventListener("change", (e) => {
  const t = e.target;
  if (!mig || t.dataset.mig === undefined) return;
  const i = +t.dataset.mig;
  mig.typing[i] = t.value === "other";
  if (t.value === "other") mig.choice[i] = null;
  else if (!t.value) mig.choice[i] = null;
  else {
    const a = uniqApps().find((x) => sameExe(x.exe, t.value));
    const l = labelApp(mig.preset.strip_meta[i].name);
    mig.choice[i] = a ? { name: a.name, exe: a.exe } : l && sameExe(l.exe, t.value) ? l : mig.choice[i];
  }
  migDraw();
  $(`#mig-${t.value === "other" ? "o" : "c"}${i}`)?.focus();
});
dlg.addEventListener("input", (e) => {
  const t = e.target;
  if (!mig || t.dataset.migname === undefined) return;
  const name = t.value.trim();
  const run = uniqApps().find((a) => a.name.toLowerCase() === name.toLowerCase() || sameExe(a.exe, name) || sameExe(a.exe, `${name}.exe`));
  mig.choice[+t.dataset.migname] = !name ? null : run ? { name: run.name, exe: run.exe } : { name, exe: exeOf(name) };
});
$("#vm-file").addEventListener("change", async (e) => {
  const f = e.target.files[0];
  e.target.value = "";
  if (f) migReview(f.name, await f.text());
});
document.addEventListener("click", (e) => {
  if (!e.target.closest("[data-migrate]")) return;
  if ($("#hotkeys").open) $("#hotkeys").close();
  openMigrate();
});
dlg.addEventListener("close", () => { mig = null; dlg.classList.remove("wide"); });
