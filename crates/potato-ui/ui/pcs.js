// Other PCs: control OpenPotato on another PC through the link its Phone remote shows.
// Calls go through the backend (pc_call). Everything another PC sends is untrusted: escape it.
"use strict";

let pcs = store.get("op.pcs", []).filter((p) => p && typeof p.url === "string"); // [{ name, url }]
let pcStat = {}; // url -> true (online) | error text
let pcLast = 0; // when statuses were last checked
let pcCtl = null; // { name, url, mixer, err } of the PC being controlled
let pcRen = null; // url being renamed
let pcFound = null; // discovered OpenPotato PCs, null before a search
let pcPick = null; // discovered PC being paired: { name, ip }
let pcDrag = false; // a slider is held: don't redraw under the pointer

const pcsSave = () => store.set("op.pcs", pcs);
const pcCall = (url, action) => invoke("pc_call", { url, action: action ?? null });
const pcsVisible = () => $("#hotkeys").open && setTab === "pcs";
const pcHost = (url) => url.replace(/^http:\/\//, "").split(/[/?:]/)[0];
const pcDb = (db) => (db <= -60 ? "−∞ dB" : `${db > 0 ? "+" : db < 0 ? "−" : ""}${Math.abs(db).toFixed(1)} dB`);

function pcListHTML() {
  if (!pcs.length) return `<div class="empty"><strong>No other PCs yet</strong><span>Add one with its Phone remote link above.</span></div>`;
  return `<ul class="cfg-list">${pcs.map((p, k) => {
    const st = pcStat[p.url];
    const badge = st === true ? `<span class="badge ok">Online</span>` : st ? `<span class="badge" title="${esc(st)}">Offline</span>` : `<span class="badge">Checking…</span>`;
    const title = pcRen === p.url
      ? `<form class="cfg-ren" data-pcrenform="${k}"><label class="vh" for="pc-ren">New name</label><input class="input sm" id="pc-ren" maxlength="60" value="${esc(p.name)}" required><button class="btn sm primary">Rename</button><button type="button" class="btn sm ghost" data-pcact="cancel">Cancel</button></form>`
      : `<strong>${esc(p.name)}</strong>${badge}`;
    return `<li class="cfg"><div class="cfg-main"><div class="cfg-title">${title}</div>
      <small class="muted mono">${esc(pcHost(p.url))}${st && st !== true ? ` · ${esc(st)}` : ""}</small></div>
      <div class="cfg-acts"><button class="btn sm primary" data-pcact="control" data-k="${k}">Control</button>
        <button class="icon-btn sm" data-pcact="rename" data-k="${k}" aria-label="Rename ${esc(p.name)}" title="Rename">${icon("edit")}</button>
        <button class="icon-btn sm" data-pcact="forget" data-k="${k}" aria-label="Forget ${esc(p.name)}" title="Forget">${icon("trash")}</button></div></li>`;
  }).join("")}</ul>`;
}

function pcFoundHTML() {
  if (!pcFound) return "";
  if (!pcFound.length) return `<p class="muted">No other OpenPotato PCs found. They must be on the same network with “Let other PCs find this one” on.</p>`;
  return pcFound.map((p, k) => `<div class="peer"><div class="row wrap"><span class="grow"><strong>${esc(p.name)}</strong><br><span class="mono muted">${esc(p.ip)}</span></span>
    <button class="btn sm" data-pcact="pick" data-k="${k}">Pair…</button></div>
    ${pcPick?.ip === p.ip ? `<form class="row wrap" id="pc-pair"><label class="vh" for="pc-code">Link or code from ${esc(p.name)}</label><input class="input mono" id="pc-code" placeholder="Paste the link from ${esc(p.name)}" required autocomplete="off"><button class="btn sm primary">Add</button></form>
      <p class="hint">On ${esc(p.name)}, open Phone remote, turn it on and press Copy link. Paste it here.</p>` : ""}</div>`).join("");
}

// One channel row. The values come from the other PC: clamp and escape them.
function pcChHTML(kind, c) {
  const i = Number.isInteger(c?.i) && c.i >= 0 && c.i < 8 ? c.i : null;
  if (i === null) return "";
  const db = Math.max(-60, Math.min(12, Number.isFinite(c.db) ? c.db : -60));
  const name = `${String(c.label ?? "").slice(0, 40)}${c.name && c.name !== c.label ? ` · ${String(c.name).slice(0, 60)}` : ""}`;
  const id = `pc-${kind}-${i}`, mute = c.mute === true;
  return `<div class="pc-ch"><label for="${id}">${esc(name)}</label>
    <input type="range" id="${id}" min="-60" max="12" step="0.5" value="${db}" data-pckind="${kind}" data-i="${i}" aria-valuetext="${esc(pcDb(db))}">
    <output for="${id}" class="mono">${esc(pcDb(db))}</output>
    <button class="btn sm${mute ? " danger" : ""}" id="${id}-m" data-pcmute="${kind}" data-i="${i}" aria-pressed="${mute}" aria-label="Mute ${esc(name)}">${mute ? "Muted" : "Mute"}</button></div>`;
}

function pcChsHTML() {
  const m = pcCtl.mixer;
  if (pcCtl.err) return `<p class="err" role="alert">${esc(pcCtl.err)}</p>`;
  if (m === undefined) return `<p class="muted">Connecting…</p>`;
  if (!m || typeof m !== "object") return `<p class="muted">That PC hasn't shared its mixer yet. Open OpenPotato there.</p>`;
  const list = (k) => (Array.isArray(m[k]) ? m[k].slice(0, 8) : []);
  return `<div class="set-card"><label class="switch"><span>Audio on</span><input type="checkbox" role="switch" id="pc-audio"${m.running === true ? " checked" : ""}></label></div>
    <h4>Inputs</h4>${list("strips").map((c) => pcChHTML("strip", c)).join("") || `<p class="muted">No inputs in use.</p>`}
    <h4>Outputs</h4>${list("buses").map((c) => pcChHTML("bus", c)).join("") || `<p class="muted">No outputs in use.</p>`}`;
}

function pcsBody() {
  if (pcCtl) return `<div class="row wrap"><button class="btn sm ghost" data-pcact="back">${icon("back")}<span>All PCs</span></button>
      <strong class="grow">${esc(pcCtl.name)}</strong></div><div id="pc-live" class="stack">${pcChsHTML()}</div>`;
  return `<p class="hint">Control OpenPotato on your other PCs and laptops on this network or over Tailscale. On the other PC, turn on Phone remote and copy its link.</p>
    <div class="set-card"><form class="row wrap" id="pc-add"><label class="vh" for="pc-url">Phone remote link of the other PC</label>
      <input class="input mono grow" id="pc-url" placeholder="http://192.168.1.20:8686/?t=…" required autocomplete="off"><button class="btn primary">${icon("plus")}<span>Add PC</span></button></form>
      <div class="row wrap"><button class="btn sm" data-pcact="find">${icon("radar")}<span>Find OpenPotato PCs</span></button></div>
      <div class="stack" id="pc-found">${pcFoundHTML()}</div></div>
    <div id="pc-list">${pcListHTML()}</div>`;
}

function pcsHTML() { return `<div id="pcs-box" class="stack">${pcsBody()}</div>`; }

// Redraw one part, keeping focus. Polls only redraw the parts without text fields.
function pcRedraw(sel, html) {
  const box = $(sel);
  if (!box || pcDrag) return;
  const id = document.activeElement?.id;
  box.innerHTML = html;
  if (id && box.contains(document.getElementById(id))) document.getElementById(id).focus();
}
const pcRender = () => pcRedraw("#pcs-box", pcsBody());

async function pcCheck() {
  pcLast = Date.now();
  await Promise.all(pcs.map((p) => pcCall(p.url).then(() => true, (e) => String(e)).then((s) => { pcStat[p.url] = s; })));
  if (pcsVisible() && !pcCtl) pcRedraw("#pc-list", pcListHTML());
}

async function pcRefresh() {
  const c = pcCtl;
  try { const st = await pcCall(c.url); c.mixer = st?.mixer ?? null; c.err = ""; } catch (e) { c.err = `Can't reach ${c.name}: ${e}`; }
  if (pcCtl === c && pcsVisible()) pcRedraw("#pc-live", pcChsHTML());
}

async function pcsLoop() {
  if (pcsVisible()) {
    if (pcCtl) await pcRefresh();
    else if (Date.now() - pcLast > 3000) await pcCheck();
  }
  setTimeout(pcsLoop, 1000);
}

// One action in flight; while busy, only the newest waits (a slider sends many).
// ponytail: a mute pressed mid-drag can be replaced by the next slider step; queue per kind if that bites.
let pcBusy = false, pcNext = null;
async function pcAct(a) {
  if (!pcCtl) return;
  if (pcBusy) { pcNext = a; return; }
  pcBusy = true;
  try { await pcCall(pcCtl.url, a); } catch (e) { toast(`${pcCtl.name}: ${e}`, { kind: "err" }); }
  pcBusy = false;
  if (pcNext) { const n = pcNext; pcNext = null; pcAct(n); }
}

async function pcAdd(url, name, btn) {
  url = url.trim();
  btn.disabled = true;
  try {
    await pcCall(url);
    const old = pcs.findIndex((p) => pcHost(p.url) === pcHost(url));
    const entry = { name: (old >= 0 ? pcs[old].name : name || pcHost(url)).slice(0, 60), url };
    if (old >= 0) pcs[old] = entry; else pcs.push(entry);
    pcsSave();
    pcStat[url] = true;
    pcPick = null;
    toast(`${entry.name} added. Press Control to use its mixer.`);
    pcRender();
    $("#pc-url")?.focus();
  } catch (e) {
    toast(`Couldn't add that PC: ${e}`, { kind: "err" });
    btn.disabled = false;
  }
}

hkBody.addEventListener("submit", (e) => {
  const f = e.target;
  if (f.id === "pc-add") pcAdd($("#pc-url").value, "", f.querySelector("button"));
  else if (f.id === "pc-pair") {
    const v = $("#pc-code").value.trim();
    pcAdd(/^http:\/\//i.test(v) ? v : `http://${pcPick.ip}:8686/?t=${encodeURIComponent(v)}`, pcPick.name, f.querySelector("button"));
  } else if (f.dataset.pcrenform) {
    const p = pcs[+f.dataset.pcrenform], to = $("#pc-ren").value.trim();
    if (p && to) { p.name = to.slice(0, 60); pcsSave(); }
    pcRen = null;
    pcRender();
  }
});

hkBody.addEventListener("click", async (e) => {
  const t = e.target.closest("[data-pcact], [data-pcmute]");
  if (!t) return;
  if (t.dataset.pcmute) return pcAct({ type: `${t.dataset.pcmute}_mute`, i: +t.dataset.i, on: t.getAttribute("aria-pressed") !== "true" }).then(pcRefresh);
  const act = t.dataset.pcact, p = pcs[+t.dataset.k];
  if (act === "control" && p) { pcCtl = { ...p }; pcRender(); $("[data-pcact=back]")?.focus(); pcRefresh(); }
  else if (act === "back") { pcCtl = null; pcLast = 0; pcRender(); $("[data-pcact=control]")?.focus(); }
  else if (act === "rename" && p) { pcRen = p.url; pcRender(); $("#pc-ren")?.select(); }
  else if (act === "cancel") { pcRen = null; pcRender(); }
  else if (act === "forget" && p) {
    pcs = pcs.filter((x) => x !== p);
    pcsSave();
    pcRender();
    toast(`Forgot ${p.name}`, { action: "Undo", onAction: () => { pcs.push(p); pcsSave(); pcRender(); } });
  } else if (act === "find") {
    t.disabled = true;
    try { pcFound = await invoke("peers", { bind: preset?.bind_ip ?? "" }); } catch { pcFound = []; }
    t.disabled = false;
    pcRedraw("#pc-found", pcFoundHTML());
  } else if (act === "pick") {
    pcPick = pcFound?.[+t.dataset.k] ?? null;
    pcRedraw("#pc-found", pcFoundHTML());
    $("#pc-code")?.focus();
  }
});

hkBody.addEventListener("input", (e) => {
  const t = e.target;
  if (!t.dataset.pckind) return;
  const db = +t.value;
  t.nextElementSibling.textContent = pcDb(db);
  t.setAttribute("aria-valuetext", pcDb(db));
  pcAct({ type: `${t.dataset.pckind}_gain`, i: +t.dataset.i, db });
});
hkBody.addEventListener("change", (e) => {
  if (e.target.id === "pc-audio") pcAct({ type: "audio", on: e.target.checked });
});
hkBody.addEventListener("pointerdown", (e) => { if (e.target.dataset?.pckind) pcDrag = true; });
document.addEventListener("pointerup", () => { pcDrag = false; });

pcsLoop();
