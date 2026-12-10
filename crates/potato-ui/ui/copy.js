// "Copy settings": every preference of one input or output onto others, as plain functions on a
// preset-shaped object. No DOM here: tools/test-copy.mjs runs it.
// Never copied: identity (name, colour tag, device, stream name/address/port), solo (momentary).
"use strict";

const copyClone = (x) => JSON.parse(JSON.stringify(x));
const copyJ = (x) => JSON.stringify(x);
const copyCh = (p, kind, i) => (kind === "strip" ? p.graph.strips : p.graph.buses)[i];

// What can be copied. `on`: kinds that have it; `get`/`set` work on the whole preset so a part
// can reach beyond the strip or bus itself (routes, groups, network settings).
const COPY_PARTS = [
  { id: "level", label: "Volume and mute", on: ["strip", "bus"],
    get: (p, k, i) => { const c = copyCh(p, k, i); return [c.gain, c.mute]; },
    set: (p, k, i, v) => { const c = copyCh(p, k, i); [c.gain, c.mute] = v; } },
  { id: "tone", label: "Bass, mid and treble", on: ["strip", "bus"],
    get: (p, k, i) => copyCh(p, k, i).tone, set: (p, k, i, v) => { copyCh(p, k, i).tone = copyClone(v); } },
  { id: "loudness", label: "Loudness boost", on: ["strip", "bus"],
    get: (p, k, i) => copyCh(p, k, i).loudness, set: (p, k, i, v) => { copyCh(p, k, i).loudness = copyClone(v); } },
  { id: "dynamics", label: "Gate and compressor", on: ["strip"],
    get: (p, k, i) => { const c = copyCh(p, k, i); return [c.gate, c.comp]; },
    set: (p, k, i, v) => { const c = copyCh(p, k, i); [c.gate, c.comp] = copyClone(v); } },
  { id: "sound", label: "Colour, modulation and position", on: ["strip"],
    get: (p, k, i) => { const c = copyCh(p, k, i); return [c.color, c.modulation, c.position]; },
    set: (p, k, i, v) => { const c = copyCh(p, k, i); [c.color, c.modulation, c.position] = copyClone(v); } },
  { id: "eq", label: "Equalizer", on: ["bus"],
    get: (p, k, i) => copyCh(p, k, i).eq, set: (p, k, i, v) => { copyCh(p, k, i).eq = copyClone(v); } },
  { id: "noise", label: "Noise gate and hiss filter", on: ["bus"],
    get: (p, k, i) => { const c = copyCh(p, k, i); return [c.gate, c.hiss]; },
    set: (p, k, i, v) => { const c = copyCh(p, k, i); [c.gate, c.hiss] = copyClone(v); } },
  { id: "limiter", label: "Limiter", on: ["bus"],
    get: (p, k, i) => { const c = copyCh(p, k, i); return [c.limiter, c.auto_limit]; },
    set: (p, k, i, v) => { const c = copyCh(p, k, i); [c.limiter, c.auto_limit] = copyClone(v); } },
  // Which outputs an input feeds, and how loudly on each (Spotify +6 dB on the speakers only).
  { id: "routes", label: "Outputs it feeds, and the volume on each", on: ["strip"],
    get: (p, k, i) => { const s = p.graph.strips[i]; return [s.routes, s.route_db]; },
    set: (p, k, i, v, o) => {
      const s = p.graph.strips[i];
      v[0].forEach((on, b) => { s.routes[b] = on && (!o.canRoute || o.canRoute(i, b)); s.route_db[b] = v[1][b]; });
    } },
  // The same from the other side: which inputs feed an output, and how loudly.
  { id: "feeds", label: "Inputs that feed it, and the volume of each", on: ["bus"],
    get: (p, k, i) => p.graph.strips.map((s) => [s.routes[i], s.route_db[i]]),
    set: (p, k, i, v, o) => p.graph.strips.forEach((s, n) => { s.routes[i] = v[n][0] && (!o.canRoute || o.canRoute(n, i)); s.route_db[i] = v[n][1]; }) },
  // Jitter buffer of a network input (only where both are network inputs).
  { id: "jitter", label: "Jitter buffer", on: ["strip"],
    get: (p, k, i) => copyNetIn(p, i)?.jitter_ms, set: (p, k, i, v) => { const n = copyNetIn(p, i); if (n) n.jitter_ms = v; },
    applies: (p, k, from, to) => !!copyNetIn(p, from) && !!copyNetIn(p, to) },
  // Channels and quality of what is sent over the network (only where both send).
  { id: "send", label: "Network send quality and channels", on: ["strip", "bus"],
    get: (p, k, i) => { const v = copySends(p, k, i)[0]; return v && [v.channels, v.format]; },
    set: (p, k, i, v) => copySends(p, k, i).forEach((s) => { [s.channels, s.format] = v; }),
    applies: (p, k, from, to) => copySends(p, k, from).length > 0 && copySends(p, k, to).length > 0 },
  { id: "groups", label: "Shortcut groups it belongs to", on: ["strip", "bus"],
    get: (p, k, i) => copyMemberships(p, k, i), set: (p, k, i, v) => copySetMemberships(p, k, i, v) },
];

const copyNetIn = (p, i) => p.vban_in.find((v) => !v.auto && v.strip === i);
const copySends = (p, k, i) => p.vban_out.filter((v) => (k === "strip" ? v.strip === i : v.bus === i && v.strip == null));

// A group member that belongs to this input/output, as [group id, member without the index].
const copyMine = (m, k, i) => (k === "strip" ? (m.kind === "strip" && m.i === i) || (m.kind === "route" && m.strip === i)
  : (m.kind === "bus" && m.i === i) || (m.kind === "route" && m.bus === i));
const copyMemberFor = (m, k, i) => (m.kind === "route" ? (k === "strip" ? { ...m, strip: i } : { ...m, bus: i }) : { kind: k, i });
function copyMemberships(p, k, i) {
  return (p.groups ?? []).map((g) => [g.id, g.members.filter((m) => copyMine(m, k, i)).map((m) => (m.kind === "route" ? (k === "strip" ? m.bus : m.strip) : -1))]);
}
// The target ends up in exactly the groups the source is in (with the same partners).
function copySetMemberships(p, k, i, v) {
  for (const g of p.groups ?? []) {
    g.members = g.members.filter((m) => !copyMine(m, k, i));
    const want = v.find(([id]) => id === g.id)?.[1] ?? [];
    for (const partner of want) {
      const m = partner < 0 ? { kind: k, i } : k === "strip" ? { kind: "route", strip: i, bus: partner } : { kind: "route", strip: partner, bus: i };
      if (!g.members.some((x) => copyJ(x) === copyJ(m))) g.members.push(m);
    }
  }
}

// Parts available when copying `from` (kind fk) onto an item of kind tk: the ones both kinds have.
function copyParts(p, fk, from, tk, to) {
  return COPY_PARTS.filter((x) => x.on.includes(fk) && x.on.includes(tk) && (!x.applies || x.applies(p, fk, from, to)));
}

// Copy the chosen parts of `from` onto every target. Mutates p; returns [{kind, i, parts: [ids that changed]}].
// opts.canRoute(strip, bus): veto a route (Easy's echo rule); targets: [[kind, i]].
function applyCopy(p, fk, from, targets, partIds, opts = {}) {
  const out = [];
  for (const [tk, to] of targets) {
    if (tk === fk && to === from) continue;
    const done = [];
    for (const part of copyParts(p, fk, from, tk, to)) {
      if (!partIds.includes(part.id)) continue;
      const v = copyClone(part.get(p, fk, from));
      if (v === undefined) continue;
      const before = copyJ(part.get(p, tk, to));
      part.set(p, tk, to, v, opts);
      if (copyJ(part.get(p, tk, to)) !== before) done.push(part.id);
    }
    out.push({ kind: tk, i: to, parts: done });
  }
  return out;
}

// What applyCopy would change, without touching p.
const previewCopy = (p, fk, from, targets, partIds, opts) => applyCopy(copyClone(p), fk, from, targets, partIds, opts);

// Undo: the parts of the preset a copy can touch.
const copySnapshot = (p) => copyClone({ graph: p.graph, vban_in: p.vban_in, vban_out: p.vban_out, groups: p.groups ?? [] });
function copyRestore(p, snap) {
  const s = copyClone(snap);
  p.graph = s.graph; p.vban_in = s.vban_in; p.vban_out = s.vban_out; p.groups = s.groups;
}

if (typeof module !== "undefined") module.exports = { COPY_PARTS, copyParts, applyCopy, previewCopy, copySnapshot, copyRestore };
