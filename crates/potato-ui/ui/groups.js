// Route volumes, groups and EQ presets as plain functions on a graph, shared by the
// dialogs, keyboard shortcuts and the phone remote. No DOM here: tools/test-groups.mjs runs it.
"use strict";

const DB_MIN = -60, DB_MAX = 12; // as potato-core; the bottom is silence
const clampDb = (d) => Math.max(DB_MIN, Math.min(DB_MAX, d));
const dbOf = (g) => (g <= 0 ? DB_MIN : clampDb(20 * Math.log10(g)));
const gainOf = (d) => (d <= DB_MIN ? 0 : 10 ** (Math.min(DB_MAX, d) / 20));

// A member: { kind: "route", strip, bus } | { kind: "strip", i } | { kind: "bus", i }.
const okIdx = (n) => Number.isInteger(n) && n >= 0 && n < 8;
function validMember(m) {
  if (!m || typeof m !== "object") return false;
  return m.kind === "route" ? okIdx(m.strip) && okIdx(m.bus) : (m.kind === "strip" || m.kind === "bus") && okIdx(m.i);
}
const sameMember = (a, b) => a.kind === b.kind && (a.kind === "route" ? a.strip === b.strip && a.bus === b.bus : a.i === b.i);
const memberKey = (m) => (m.kind === "route" ? `r${m.strip}-${m.bus}` : `${m.kind[0]}${m.i}`);

function memberDb(g, m) {
  if (m.kind === "route") return clampDb(g.strips[m.strip].route_db?.[m.bus] ?? 0);
  return dbOf((m.kind === "strip" ? g.strips : g.buses)[m.i].gain);
}
function setMemberDb(g, m, db) {
  db = clampDb(db);
  if (m.kind === "route") {
    const s = g.strips[m.strip];
    s.route_db ??= Array(8).fill(0);
    s.route_db[m.bus] = db;
  } else (m.kind === "strip" ? g.strips : g.buses)[m.i].gain = gainOf(db);
}

// Relative change: every member moves by delta and stops at its own limit (the user's choice:
// members clamp one by one, so offsets squeeze only at the ends of the range).
function groupNudge(g, grp, delta) {
  if (!Number.isFinite(delta)) return;
  for (const m of grp.members) if (validMember(m)) setMemberDb(g, m, memberDb(g, m) + delta);
  grp.level_db = clampDb((grp.level_db ?? 0) + delta);
}
// Absolute: move the group's slider to db; members keep their offsets from it.
function groupSet(g, grp, db) {
  if (Number.isFinite(db)) groupNudge(g, grp, clampDb(db) - (grp.level_db ?? 0));
}

// Route members mute by switching the route off; faders by their mute button.
const memberMuted = (g, m) => (m.kind === "route" ? !g.strips[m.strip].routes[m.bus] : (m.kind === "strip" ? g.strips : g.buses)[m.i].mute);
const groupMuted = (g, grp) => grp.members.length > 0 && grp.members.filter(validMember).every((m) => memberMuted(g, m));
function groupMute(g, grp) {
  const mute = !groupMuted(g, grp);
  for (const m of grp.members.filter(validMember)) {
    if (m.kind === "route") g.strips[m.strip].routes[m.bus] = !mute;
    else (m.kind === "strip" ? g.strips : g.buses)[m.i].mute = mute;
  }
  return mute;
}

// Mirrors potato-core's Graph::boosted / limiting, to show "Limiter on" and "may clip".
function boosted(g, b) {
  const bus = g.buses[b], U = 1.0001;
  if (bus.mute) return false;
  const anySolo = g.strips.some((s) => s.solo);
  return bus.gain > U || !!bus.loudness?.enabled || g.strips.some((s) => s.routes[b] && !s.mute && (!anySolo || s.solo)
    && (s.gain > U || (s.route_db?.[b] ?? 0) > 0 || !!s.loudness?.enabled));
}
const limiting = (g, b) => { const bus = g.buses[b]; return bus.limiter.enabled || !!bus.loudness?.enabled || (bus.auto_limit !== false && boosted(g, b)); };

// EQ presets. Inputs: tone (bass/mid/treble, ±12) + Color (x dark..bright, y thin..warm).
// Outputs: tone + the 4-band EQ (gains only; the bands keep their frequencies).
const EQ_PRESETS = {
  strip: {
    flat: ["Flat", { tone: [0, 0, 0], color: [0, 0] }],
    voice: ["Voice clarity", { tone: [-3, 2, 4], color: [0.3, -0.2] }],
    warm: ["Warm voice", { tone: [3, 0, -2], color: [-0.2, 0.4] }],
    podcast: ["Podcast", { tone: [2, 3, 3], color: [0.1, 0.2] }],
    rumble: ["Reduce rumble", { tone: [-8, 0, 0], color: [0, -0.3] }],
    bass: ["Bass boost", { tone: [6, 0, 0], color: [0, 0] }],
    treble: ["Treble boost", { tone: [0, 0, 6], color: [0, 0] }],
  },
  bus: {
    flat: ["Flat", { tone: [0, 0, 0], eq: null }],
    bass: ["Bass boost", { tone: [0, 0, 0], eq: [6, 1, 0, 0] }],
    basscut: ["Bass cut", { tone: [0, 0, 0], eq: [-8, -2, 0, 0] }],
    speech: ["Speech", { tone: [0, 0, 0], eq: [-6, -1, 4, 2] }],
    treble: ["Treble boost", { tone: [0, 0, 0], eq: [0, 0, 2, 6] }],
    vshape: ["V-shape", { tone: [0, 0, 0], eq: [5, -3, -1, 5] }],
    night: ["Night (soft lows and highs)", { tone: [0, 0, 0], eq: [-6, 0, 1, -4] }],
    laptop: ["Laptop speakers", { tone: [0, 0, 0], eq: [-4, 3, 3, 2] }],
  },
};

function applyEqPreset(g, kind, i, key) {
  const p = EQ_PRESETS[kind]?.[key]?.[1];
  if (!p || !okIdx(i)) return false;
  const c = (kind === "strip" ? g.strips : g.buses)[i];
  [c.tone.bass, c.tone.mid, c.tone.treble] = p.tone;
  if (kind === "strip") c.color = { x: p.color[0], y: p.color[1] };
  else {
    c.eq.enabled = !!p.eq;
    c.eq.bands.forEach((b, k) => (b.gain_db = p.eq?.[k] ?? 0));
  }
  return true;
}
// Which preset the channel currently matches ("" = Custom).
function eqPresetOf(g, kind, i) {
  const c = (kind === "strip" ? g.strips : g.buses)[i];
  const near = (a, b) => Math.abs(a - b) < 0.05;
  for (const [key, [, p]] of Object.entries(EQ_PRESETS[kind])) {
    const t = [c.tone.bass, c.tone.mid, c.tone.treble].every((v, k) => near(v, p.tone[k]));
    const rest = kind === "strip" ? near(c.color.x, p.color[0]) && near(c.color.y, p.color[1])
      : p.eq ? c.eq.enabled && c.eq.bands.every((b, k) => near(b.gain_db, p.eq[k])) : !c.eq.enabled || c.eq.bands.every((b) => near(b.gain_db, 0));
    if (t && rest) return key;
  }
  return "";
}

if (typeof module !== "undefined") module.exports = { DB_MIN, DB_MAX, dbOf, gainOf, validMember, sameMember, memberKey, memberDb, setMemberDb, groupNudge, groupSet, groupMuted, groupMute, boosted, limiting, EQ_PRESETS, applyEqPreset, eqPresetOf };
