// The OpenPotato cable driver: its status card (Settings › PC sound, first-run setup) and the
// guide that opens when making a cable fails for lack of it. Loaded after app.js.
"use strict";

let drv = null; // driver_status(): { installed, test_mode, secure_boot, bundled }
let drvRetry = null; // what the user was doing when the guide opened
const TESTSIGN_ON = "bcdedit /set testsigning on";
const isDriverErr = (e) => /cable driver/i.test(`${e}`);

function driverHTML() {
  if (!drv) return `<p class="muted">Checking the OpenPotato cable driver…</p>`;
  const { installed, test_mode: on, secure_boot: sb, bundled } = drv;
  const state = installed && on ? "Installed" : !on ? (installed ? "Installed, but Windows can't load it: test mode is off" : "Can't load: Windows test mode is off") : "Not installed";
  const install = `<div class="row wrap"><button class="btn primary" type="button" data-drv-install>Install driver</button></div>
    <p class="hint">Windows asks for admin, then may ask whether to install driver software from OpenPotato: choose Install.</p>`;
  return `<p><strong>Cable driver:</strong> <span data-drv-state>${state}</span></p>
    <p class="hint">Apps, Desktop audio and OpenPotato Mic each use a virtual cable from this driver. It is test-signed, so Windows only loads it in test mode.</p>
    ${on ? (installed ? "" : bundled ? install : `<p class="note err">The driver files are missing from this install. Reinstall OpenPotato.</p>`)
      : `<ol class="su-list" data-drv-steps>
        <li>Turn Secure Boot off in your PC's BIOS/UEFI setup${sb === false ? " (it is already off)" : ""}. If BitLocker is on, have its recovery key ready.</li>
        <li>Open a terminal as administrator and run <code>${TESTSIGN_ON}</code> <button class="btn ghost sm" type="button" data-drv-copy>${icon("copy")}<span>Copy</span></button></li>
        <li>Restart the PC. "Test Mode" appears in a corner of the desktop.</li>
        <li>Come back here and press Install driver.</li></ol>`}
    <p class="note err">Test mode stops games with kernel anti-cheat (for example Valorant, Call of Duty: Warzone) from running. To undo: run <code>bcdedit /set testsigning off</code> as administrator, restart, and turn Secure Boot back on.</p>`;
}

// Read the status and redraw every driver card on screen.
async function loadDriver() {
  drv = await invoke("driver_status").catch(() => null);
  for (const c of $$(".drv-card")) c.innerHTML = driverHTML();
  return drv;
}

// Open the guide after a cable could not be made; `retry` runs again once the driver is in.
async function driverGuide(retry = null) {
  drvRetry = retry;
  const d = $("#drv");
  drv = null;
  $("#drv-body").innerHTML = `<div class="set-card drv-card">${driverHTML()}</div>`;
  if (!d.open) openDialog(d);
  await loadDriver();
}

document.addEventListener("click", async (e) => {
  const t = e.target.closest("[data-drv-install], [data-drv-copy]");
  if (!t) return;
  if (t.dataset.drvCopy !== undefined) return copy(TESTSIGN_ON, "Command");
  t.disabled = true;
  t.textContent = "Installing…";
  let ok = false;
  try { await invoke("install_driver"); ok = true; }
  catch (err) { toast(`Driver not installed: ${err}`, { kind: "err" }); }
  await loadDriver();
  if (!ok) return;
  const guide = $("#drv").open, retry = guide && drvRetry;
  drvRetry = null;
  if (guide) $("#drv").close();
  if (retry) { toast("Cable driver installed. Trying again…"); retry(); }
  else toast(guide ? "Cable driver installed. Try again." : "Cable driver installed.");
});
