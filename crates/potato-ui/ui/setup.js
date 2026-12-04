// First-run setup: a full-window, step-by-step wizard. Everything it changes goes into the
// same session and settings the rest of the UI uses. Loaded last.
"use strict";

const SETUP_STEPS = ["Welcome", "Microphone", "Speakers or headphones", "Virtual cables", "Make OpenPotato your PC's sound device", "Network and phone", "Shortcuts", "Done"];
let suStep = 0, suTesting = false, suCables = [], suSecond = false, suFrame = 0, suBefore = "", suUsed = [[], []];
let suPc = { state: "", note: "", auto: true }; // the PC sound step: "" | "busy" | "done" | "err"
const suEnd = { mode: "easy", start: false, sendB1: false };

const radio = (name, value, text, on, hint = "") => `<label class="choice"><input type="radio" name="${name}" value="${value}"${on ? " checked" : ""}>
  <span><strong>${text}</strong>${hint ? `<small>${hint}</small>` : ""}</span></label>`;
const suSwitch = (id, text, on, attr = "") => `<label class="switch"><span>${text}</span><input type="checkbox" role="switch" id="${id}"${attr}${on ? " checked" : ""}></label>`;

function setupStepHTML() {
  switch (suStep) {
    case 0: {
      const t = store.get("op.theme", null) ?? "system";
      return `<p class="lead">OpenPotato mixes your microphone, apps and music and sends them to any speakers, headphones, apps or other PCs.</p>
        <p class="muted">A few quick questions and you're ready. You can change everything later, and skip any step.</p>
        <div class="row wrap"><button class="btn" type="button" id="su-vm">${icon("wand")}<span>Coming from VoiceMeeter? Bring its setup over</span></button></div>
        <fieldset class="choices"><legend>Theme</legend>${radio("su-theme", "light", "Light", t === "light")}${radio("su-theme", "dark", "Dark", t === "dark")}${radio("su-theme", "system", "Same as Windows", t === "system")}</fieldset>`;
    }
    case 1:
      return `<div class="field"><label for="su-mic">Microphone</label><select class="input" id="su-mic">${opts(devices.inputs, preset.inputs[0], "No microphone")}</select></div>
        <div class="stack"><span class="label">Level</span><div class="hmeter su-meter" aria-hidden="true"><i class="cover" data-sulvl="0"></i></div></div>
        ${running ? `<p class="muted">Audio is on, so the meter is live. Speak to see it move.</p>`
          : `<div class="row"><button class="btn" type="button" id="su-test" aria-pressed="${suTesting}">${suTesting ? "Stop test" : "Test microphone"}</button><span class="muted">Only shows the level. Nothing plays on your speakers.</span></div>`}`;
    case 2:
      return `<div class="field"><label for="su-out">Speakers or headphones</label><select class="input" id="su-out">${opts(devices.outputs, preset.outputs[0], "Choose a device")}</select></div>
        ${preset.outputs[1] || suSecond
          ? `<div class="field"><label for="su-out2">Also play on</label><select class="input" id="su-out2">${opts(devices.outputs, preset.outputs[1], "Nothing else")}</select></div>`
          : `<div class="row"><button class="btn" type="button" id="su-add2">${icon("plus")}<span>Also play on another device</span></button></div>`}
        <p class="muted">Your microphone and apps on virtual cables will play here.</p>`;
    case 3: {
      const used = (c) => preset.inputs.includes(c.capture) || preset.outputs.includes(c.playback);
      return `<p>A virtual cable is a pretend speaker: an app plays into it, and OpenPotato picks the sound up so you can mix it.</p>
        ${suCables.length ? `<ul class="cable-list">${suCables.map((c) => `<li><strong>${esc(c.name)}</strong><span class="muted">${used(c) ? "Connected" : "Not connected yet"}</span></li>`).join("")}</ul>
          <div class="row"><button class="btn primary" type="button" id="su-cables">${icon("wand")}<span>Connect them automatically</span></button></div>
          <label class="check"><input type="checkbox" id="su-b1"${suEnd.sendB1 ? " checked" : ""}> <span>Also send my microphone to a virtual cable, so call and recording apps can use it</span></label>`
          : `<div class="empty"><strong>No virtual cables found</strong><span>Install VB-Cable (free) or the OpenPotato cable driver (it needs Windows test mode), then run setup again from Settings. You can skip this.</span></div>`}`;
    }
    case 4:
      return `<p>OpenPotato can sit in front of Windows like a mixing desk:</p>
        <ul class="su-list"><li><strong>Desktop audio:</strong> everything your PC plays comes into OpenPotato first, as an input you can mix.</li>
          <li><strong>OpenPotato Mic:</strong> call and recording apps hear your mix as their microphone.</li></ul>
        <p class="muted">The installer sets this up. If Windows changed it since (a new headset can take over), press the button to put it back. Your previous speakers and microphone are remembered; Settings can put them back any time.</p>
        <div class="set-card drv-card">${driverHTML()}</div>
        ${suSwitch("su-auto", "Start OpenPotato when I sign in", suPc.auto)}
        <div class="row"><button class="btn primary" type="button" id="su-pc"${suPc.state === "busy" || suPc.state === "done" ? " disabled" : ""}>${suPc.state === "done" ? "Ready" : "Make OpenPotato my sound device"}</button></div>
        <p class="note${suPc.state === "err" ? " err" : ""}" id="su-pc-note" role="status">${esc(suPc.note)}</p>`;
    case 5:
      return `<div class="fw-slot"></div>
        ${suSwitch("su-disc", "Let other PCs running OpenPotato find this one", discoverable, " data-disc")}
        ${suSwitch("su-remote", "Phone remote", remoteInfo.running)}
        <p class="muted">Control volumes and music from your phone's browser. Phone and PC must be on the same Wi-Fi.</p>
        ${remoteInfo.running ? `<div class="qr">${remoteInfo.qr_svg}</div><p class="mono su-url">${esc(remoteInfo.url)}</p>` : ""}`;
    case 6:
      return `${suSwitch("su-hk", "Global keyboard shortcuts", hk.enabled)}
        <p class="muted">Use keys from any app. Add your own key combinations later in Settings.</p>
        ${suSwitch("su-vol", "Use keyboard volume keys for OpenPotato", hk.volKeys)}
        <p class="muted">The volume keys then change your main output instead of the Windows volume.</p>`;
    default:
      return `<p class="lead">All set.</p>
        <fieldset class="choices"><legend>How should OpenPotato look?</legend>
          ${radio("su-mode", "easy", "Easy (recommended)", suEnd.mode === "easy", "Big, simple controls for your microphone, speakers and apps.")}
          ${radio("su-mode", "advanced", "Advanced mixer", suEnd.mode === "advanced", "The full console: 8 inputs, 8 outputs, routing, effects and network.")}</fieldset>
        ${suSwitch("su-start", "Start audio now", suEnd.start)}`;
  }
}

function renderSetup(focusHead = true) {
  const n = SETUP_STEPS.length;
  $("#su-count").textContent = `Step ${suStep + 1} of ${n}`;
  $("#su-dots").innerHTML = SETUP_STEPS.map((_, k) => `<li class="${k < suStep ? "done" : k === suStep ? "now" : ""}"></li>`).join("");
  $("#setup-body").innerHTML = `<h2 id="su-h" tabindex="-1">${SETUP_STEPS[suStep]}</h2>${setupStepHTML()}`;
  $("#su-back").disabled = suStep === 0;
  $("#su-next").textContent = suStep === n - 1 ? "Finish" : "Next";
  if (SETUP_STEPS[suStep] === "Network and phone") { renderFirewall(); checkFirewall(); }
  if (focusHead) $("#su-h").focus();
}

function goStep(k) {
  if (suStep === 1 && k !== 1) stopTest();
  suStep = Math.max(0, Math.min(SETUP_STEPS.length - 1, k));
  renderSetup();
}

// Mic test: run the engine with every route off, so only the meter moves.
async function startTest() {
  const silent = structuredClone(preset);
  for (const s of silent.graph.strips) s.routes.fill(false);
  silent.vban_out = [];
  try { await invoke("start", { preset: silent }); suTesting = true; }
  catch (e) { toast(`Couldn't test the microphone: ${e}`, { kind: "err" }); }
  renderSetup(false);
  $("#su-test")?.focus();
}
async function stopTest() {
  if (!suTesting) return;
  suTesting = false;
  try { await invoke("stop"); } catch { /* already stopped */ }
}

function suMeter() {
  const c = $("#setup [data-sulvl]");
  if (c) c.style.transform = `scaleX(${1 - shown[0]})`;
  if ($("#setup").open) suFrame = requestAnimationFrame(suMeter);
}

async function openSetup() {
  if ($("#hotkeys").open) $("#hotkeys").close();
  suStep = 0;
  suSecond = false;
  suUsed = [usedStrips(), usedBuses()];
  suPc = { state: "", note: "", auto: true };
  // The installer normally did this already; then the step only confirms it.
  invoke("default_status").then((st) => {
    const d = opCable(DESKTOP), m = opCable(MIC);
    if (d && m && st?.playback === d.playback && st?.recording === m.capture && !suPc.state) {
      Object.assign(suPc, { state: "done", note: "Ready: PC sound runs through OpenPotato Desktop, and apps hear your mix as OpenPotato Mic." });
      if (suStep === 4) renderSetup(false);
    }
  }).catch(() => {});
  $("#setup").returnValue = "";
  suEnd.mode = mode;
  suEnd.start = running;
  if (!store.get("op.welcomed", false)) { // first run: suggest the first real devices
    preset.inputs[0] ??= devices.inputs.find((n) => !isVirtualDev(n)) ?? null;
    preset.outputs[0] ??= devices.outputs.find((n) => !isVirtualDev(n)) ?? null;
  }
  suBefore = JSON.stringify([preset.inputs, preset.outputs]);
  try { suCables = await invoke("cables"); } catch { suCables = []; }
  loadDriver();
  renderSetup(false);
  openDialog($("#setup"));
  $("#su-h").focus();
  suMeter();
}

// Each half is committed as soon as Windows accepts it, so a refusal halfway never leaves
// PC sound switched to OpenPotato without the Desktop audio input that receives it.
async function suMakeDefault() {
  const note = (state, text) => { suPc.state = state; suPc.note = text; renderSetup(false); $("#su-pc").focus(); };
  note("busy", "Setting up OpenPotato's sound devices. Approve the Windows prompt if it appears…");
  try {
    const d = await ensureCable(DESKTOP);
    await invoke("set_default_playback", { device: d.playback });
    const m = await ensureCable(MIC);
    await invoke("set_default_recording", { device: m.capture });
    ensureSystem();
    save();
    pollDefaults(true);
  } catch (e) {
    if (isDriverErr(e)) driverGuide(suMakeDefault);
    else toast(`${DRIVER_NOTE} (${e})`, { kind: "err" });
    return note("err", `${DRIVER_NOTE} ${e}`);
  }
  try { await invoke("set_autostart", { on: suPc.auto }); }
  catch (e) { toast(`Couldn't change start at sign-in: ${e}`, { kind: "err" }); }
  note("done", "Done. PC sound now runs through OpenPotato, and apps hear your mix as OpenPotato Mic.");
}

$("#su-back").addEventListener("click", () => goStep(suStep - 1));
$("#setup").addEventListener("click", (e) => { if (e.target.closest("#su-vm")) { $("#setup").close("done"); openMigrate(); } });
$("#su-next").addEventListener("click", () => (suStep === SETUP_STEPS.length - 1 ? $("#setup").close("done") : goStep(suStep + 1)));

$("#setup").addEventListener("change", async (e) => {
  const t = e.target;
  if (t.name === "su-theme") {
    const v = t.value === "system" ? null : t.value;
    store.set("op.theme", v);
    applyTheme(v);
  } else if (t.id === "su-mic") {
    preset.inputs[0] = t.value || null;
    save();
    if (suTesting) { await stopTest(); startTest(); }
  } else if (t.id === "su-out" || t.id === "su-out2") {
    preset.outputs[t.id === "su-out" ? 0 : 1] = t.value || null;
    save();
  } else if (t.id === "su-b1") suEnd.sendB1 = t.checked;
  else if (t.id === "su-auto") {
    suPc.auto = t.checked;
    if (suPc.state === "done") invoke("set_autostart", { on: t.checked }).catch((err) => toast(`Couldn't change start at sign-in: ${err}`, { kind: "err" }));
  } else if (t.id === "su-remote") { await setRemote(t.checked); renderSetup(false); $("#su-remote").focus(); }
  else if (t.id === "su-hk") { hk.enabled = t.checked; applyHotkeys(); }
  else if (t.id === "su-vol") {
    const clash = t.checked && hk.binds.some((b) => b.accel in VOL_KEYS);
    if (clash) { t.checked = false; toast("One of your shortcuts uses a volume key. Change it in Settings first.", { kind: "err" }); return; }
    hk.volKeys = t.checked;
    hk.volTarget = "bus-0";
    if (t.checked) hk.enabled = $("#su-hk").checked = true;
    applyHotkeys();
  } else if (t.name === "su-mode") suEnd.mode = t.value;
  else if (t.id === "su-start") suEnd.start = t.checked;
});

$("#setup").addEventListener("click", async (e) => {
  const t = e.target.closest("button");
  if (!t) return;
  if (t.id === "su-test") suTesting ? (await stopTest(), renderSetup(false), $("#su-test")?.focus()) : startTest();
  else if (t.id === "su-pc") suMakeDefault();
  else if (t.id === "su-add2") { suSecond = true; renderSetup(false); $("#su-out2").focus(); }
  else if (t.id === "su-cables") {
    try {
      const [p, n] = await invoke("auto_assign_cables", { preset });
      preset = withDefaults(p);
      save();
      toast(n ? `Connected ${n} virtual cable end${n > 1 ? "s" : ""}.` : "All virtual cables are already connected.");
    } catch (err) { toast(`Virtual cables: ${err}`, { kind: "err" }); }
    renderSetup(false);
    $("#su-cables").focus();
  }
});

// Esc, Skip and Finish all land here; Finish also applies the last step's choices.
$("#setup").addEventListener("close", async () => {
  cancelAnimationFrame(suFrame);
  await stopTest();
  store.set("op.welcomed", true);
  if (suEnd.sendB1 && preset.outputs[HW]) preset.graph.strips[0].routes[HW] = true;
  linkNew(...suUsed);
  const done = $("#setup").returnValue === "done";
  if (done && suEnd.mode !== mode) setMode(suEnd.mode);
  else renderAll();
  await pushGraph();
  if (running && suBefore !== JSON.stringify([preset.inputs, preset.outputs])) restartIfRunning();
  else if (done && suEnd.start) start();
  if (done) toast("Setup done.");
});

document.addEventListener("click", (e) => { if (e.target.closest("[data-setup]")) openSetup(); });
