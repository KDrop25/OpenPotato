// Updates: check 10 s after start and every 6 h (Settings › General switch), then offer a
// banner. "Later" stays quiet until the next launch; "Check now" always shows what it found.
"use strict";
const UPD_EVERY = 6 * 3600e3;
const upd = { version: "", text: "", checking: false, snoozed: false, banner: null, installing: false };

invoke("app_version").then((v) => { upd.version = v; renderUpd(); }).catch(() => {});
setTimeout(function tick() {
  if (store.get("op.autoupd", true)) checkUpdate(false);
  setTimeout(tick, UPD_EVERY);
}, 10e3);

function renderUpd() { if (setTab === "general") renderHotkeys(); }

function updHTML() {
  return `<div class="set-card"><label class="switch"><span>Check for updates automatically</span><input type="checkbox" role="switch" id="set-upd"${store.get("op.autoupd", true) ? " checked" : ""}></label>
    <div class="row wrap"><span class="grow"><strong>OpenPotato ${esc(upd.version)}</strong><br><span class="hint" id="upd-text">${esc(upd.text || "Looks for a newer version on GitHub.")}</span></span>
      <button class="btn" id="upd-check"${upd.checking ? " disabled" : ""}>${icon("restart")}<span>Check now</span></button></div></div>`;
}

async function checkUpdate(manual) {
  if (upd.checking) return;
  upd.checking = true; upd.text = "Checking…"; renderUpd();
  const r = await invoke("check_update").catch((e) => ({ available: false, error: String(e) }));
  upd.checking = false;
  if (r.current) upd.version = r.current;
  upd.text = r.available ? `OpenPotato ${r.version} is available.`
    : r.error ? `Couldn't check for updates: ${r.error}` : "You have the latest version.";
  renderUpd();
  if (manual) toast(upd.text, { kind: r.error ? "err" : "" });
  if (r.available && (manual || !upd.snoozed)) showUpdBanner(r.version);
}

function showUpdBanner(version) {
  if (upd.installing) return;
  upd.banner?.remove();
  const t = (upd.banner = document.createElement("div"));
  t.className = "toast";
  t.setAttribute("role", "status");
  t.innerHTML = `<span>OpenPotato ${esc(version)} is available.</span>
    <button class="btn sm primary" data-upd="now">Update now</button><button class="btn sm" data-upd="later">Later</button>`;
  t.addEventListener("click", (e) => {
    const a = e.target.closest("[data-upd]")?.dataset.upd;
    if (a === "now") installUpdate();
    else if (a === "later") { upd.snoozed = true; t.remove(); upd.banner = null; }
  });
  const box = homeToasts();
  box.append(t);
  box.hidePopover(); // re-show to stay above any open dialog
  box.showPopover();
}

async function installUpdate() {
  const t = upd.banner, msg = $("span", t);
  upd.installing = true;
  $$("button", t).forEach((b) => b.remove());
  msg.textContent = "Downloading update…";
  const poll = setInterval(async () => {
    const [done, total] = await invoke("update_progress").catch(() => [0, 0]);
    if (done) msg.textContent = total ? `Downloading update… ${Math.round((done * 100) / total)}%` : `Downloading update… ${(done / 1e6).toFixed(1)} MB`;
  }, 250);
  try {
    await invoke("install_update"); // restarts the app on success
    msg.textContent = "Installing… OpenPotato will restart.";
  } catch (e) {
    t.remove(); upd.banner = null;
    toast(`Update failed: ${e}`, { kind: "err" });
  } finally {
    clearInterval(poll);
    upd.installing = false;
  }
}

hkBody.addEventListener("change", (e) => { if (e.target.id === "set-upd") store.set("op.autoupd", e.target.checked); });
hkBody.addEventListener("click", (e) => { if (e.target.closest("#upd-check")) checkUpdate(true); });
