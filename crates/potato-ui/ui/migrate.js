// Move from VoiceMeeter: pick a VoiceMeeter settings file (found automatically or chosen),
// review what it becomes, and import. Inputs fed by a virtual cable an app plays into
// (VoiceMeeter users route Spotify to CABLE-C by hand) can become that app's own OpenPotato
// cable. Uses the Easy dialog (openDlg/busy/done from easy.js). Loaded after easy.js.
"use strict";

let mig = null; // { files, xml, name, preset, notes, vmRunning, choice: {strip: exe|""} }

const bracket = (n) => (n ?? "").match(/\(([^()]*(?:\([^()]*\)[^()]*)*)\)\s*$/)?.[1] ?? "";
// Apps whose sound currently goes into the cable this input records from.
const appsOnCable = (input) => apps.filter((a) => a.device && bracket(a.device) && bracket(a.device) === bracket(input));
const isCableDev = (n) => /cable|virtual/i.test(n ?? "") && !isOpEnd(n);
const uniqApps = () => [...new Map(apps.map((a) => [a.exe.toLowerCase(), a])).values()];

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
  // Suggest an own cable for every input fed by a cable an app is playing into right now.
  for (let i = 0; i < 8; i++) {
    const dev = mig.preset.inputs[i];
    if (!isCableDev(dev)) continue;
    const on = appsOnCable(dev);
    mig.choice[i] = on.length ? on[0].exe : "";
  }
  migDraw();
}

function migDraw() {
  dlg.classList.add("wide");
  const p = mig.preset;
  const dot = (c) => `<i class="mig-dot"${/^#[0-9a-f]{6}$/i.test(c) ? ` style="--tag:${c}"` : ""} aria-hidden="true"></i>`;
  const inRow = (i) => {
    const m = p.strip_meta[i], dev = p.inputs[i], net = p.vban_in.find((v) => v.strip === i && v.enabled !== false);
    const from = m.kind === "desktop" ? "Everything the PC plays (OpenPotato Desktop)" : dev ? dev : net ? `Network: ${net.name || "any stream"} from ${net.from || "any PC"}` : "";
    if (!from) return "";
    const pick = isCableDev(dev) ? `<label class="vh" for="mig-c${i}">Source for ${esc(m.name || stripLabel(i))}</label>
      <select class="input sm" id="mig-c${i}" data-mig="${i}">
        <option value="">Keep using ${esc(devName(dev))}</option>
        ${uniqApps().map((a) => `<option value="${esc(a.exe)}"${mig.choice[i] && sameExe(mig.choice[i], a.exe) ? " selected" : ""}>${esc(a.name)}: its own OpenPotato cable${appsOnCable(dev).some((x) => sameExe(x.exe, a.exe)) ? " (recommended)" : ""}</option>`).join("")}
      </select>` : "";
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
    <label class="check"><input type="checkbox" id="mig-keep" checked> <span>Keep my current setup as the preset “Before VoiceMeeter import”</span></label>
    <div class="dlg-actions"><button type="button" class="btn ghost" data-act="mig-back">Back</button><span class="spacer"></span>
      <button type="button" class="btn primary" data-act="mig-apply">Import</button></div>
    ${NOTE}</div>`, "[data-act=mig-apply]");
}

async function migApply() {
  if ($("#mig-keep")?.checked) savePreset("Before VoiceMeeter import");
  const p = structuredClone(mig.preset);
  const conv = Object.entries(mig.choice).filter(([, exe]) => exe)
    .map(([i, exe]) => [+i, uniqApps().find((a) => sameExe(a.exe, exe))]).filter(([, a]) => a);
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
    Object.assign(p.strip_meta[i], { kind: "app", app_exe: a.exe, cable_instance: c.instance });
    opCables.push(c);
    for (const x of apps) if (sameExe(x.exe, a.exe)) invoke("set_app_device", { pid: x.pid, device: c.playback }).catch(() => {});
  });
  const ok = await loadPreset(p, `Imported ${mig.name}`);
  if (!ok) return unbusy();
  if (ensureSystem(true)) await change(() => ensureSystem(), false);
  done(cableErr ? `Imported. App cables were not created (${cableErr}); those inputs keep using VB-Cable.`
    : `Moved from VoiceMeeter${made.length ? `, with ${made.length} app cable${made.length > 1 ? "s" : ""}` : ""}.${mig.vmRunning ? " Close VoiceMeeter before turning audio on." : ""}`);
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
  if (mig && t.dataset.mig !== undefined) mig.choice[+t.dataset.mig] = t.value;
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
