// Checks crates/potato-ui/ui/copy.js. Run: node tools/test-copy.mjs
import { createRequire } from "node:module";
import assert from "node:assert/strict";

const C = createRequire(import.meta.url)("../crates/potato-ui/ui/copy.js");
const strip = () => ({ gain: 1, mute: false, solo: false, routes: Array(8).fill(false), route_db: Array(8).fill(0),
  tone: { bass: 0, mid: 0, treble: 0 }, color: { x: 0, y: 0 }, modulation: { x: 0, y: -1 }, position: { x: 0, y: 0 },
  gate: { enabled: false, threshold_db: -50 }, comp: { enabled: false, amount: 0 }, loudness: { enabled: false, db: 6 } });
const bus = () => ({ gain: 1, mute: false, auto_limit: true, limiter: { enabled: false, ceiling_db: -1 }, loudness: { enabled: false, db: 6 },
  tone: { bass: 0, mid: 0, treble: 0 }, eq: { enabled: false, bands: [0, 0, 0, 0].map(() => ({ gain_db: 0 })) },
  gate: { enabled: false, threshold_db: -60 }, hiss: { enabled: false, cutoff_hz: 8000, cut_db: 12 } });
const preset = () => ({ graph: { strips: Array.from({ length: 8 }, strip), buses: Array.from({ length: 8 }, bus) },
  vban_in: [], vban_out: [], groups: [] });
const ALL = (p, fk, f, tk, t) => C.copyParts(p, fk, f, tk, t).map((x) => x.id);

// Input -> several inputs: everything but identity; the source is untouched.
let p = preset();
const s0 = p.graph.strips[0];
Object.assign(s0, { gain: 0.5, mute: true, solo: true });
s0.tone = { bass: 3, mid: -2, treble: 1 };
s0.loudness = { enabled: true, db: 9 };
s0.gate.enabled = true; s0.comp = { enabled: true, amount: 0.4 };
s0.color = { x: 0.2, y: 0.1 };
s0.routes[0] = s0.routes[2] = true; s0.route_db[0] = 6; s0.route_db[2] = -3;
const before0 = JSON.stringify(s0);
const r = C.applyCopy(p, "strip", 0, [["strip", 1], ["strip", 2], ["strip", 0]], ALL(p, "strip", 0, "strip", 1));
assert.equal(JSON.stringify(s0), before0, "source unchanged");
assert.deepEqual(r.map((x) => x.i), [1, 2], "copying onto itself is skipped");
for (const i of [1, 2]) {
  const t = p.graph.strips[i];
  assert.equal(t.gain, 0.5); assert.equal(t.mute, true); assert.equal(t.solo, false, "solo is not copied");
  assert.deepEqual(t.tone, s0.tone); assert.deepEqual(t.loudness, s0.loudness);
  assert.ok(t.gate.enabled && t.comp.amount === 0.4 && t.color.x === 0.2);
  assert.deepEqual(t.routes, s0.routes); assert.deepEqual(t.route_db, s0.route_db);
}
p.graph.strips[1].tone.bass = 9;
assert.equal(s0.tone.bass, 3, "copies are independent");

// Only the chosen parts.
p = preset(); p.graph.strips[0].gain = 0.25; p.graph.strips[0].tone.bass = 5;
C.applyCopy(p, "strip", 0, [["strip", 1]], ["tone"]);
assert.equal(p.graph.strips[1].gain, 1); assert.equal(p.graph.strips[1].tone.bass, 5);

// Output -> output: EQ, limiter, loudness, and which inputs feed it.
p = preset();
const b0 = p.graph.buses[0];
b0.eq = { enabled: true, bands: [1, 2, 3, 4].map((g) => ({ gain_db: g })) };
b0.limiter = { enabled: true, ceiling_db: -3 }; b0.auto_limit = false; b0.gain = 0.7;
p.graph.strips[1].routes[0] = true; p.graph.strips[1].route_db[0] = -6;
C.applyCopy(p, "bus", 0, [["bus", 3]], ALL(p, "bus", 0, "bus", 3));
const b3 = p.graph.buses[3];
assert.deepEqual(b3.eq, b0.eq); assert.deepEqual(b3.limiter, b0.limiter); assert.equal(b3.auto_limit, false); assert.equal(b3.gain, 0.7);
assert.ok(p.graph.strips[1].routes[3] && p.graph.strips[1].route_db[3] === -6, "feeds follow");
assert.equal(p.graph.strips[0].routes[3], false);

// Echo rule from the UI: a vetoed route stays off.
p = preset(); p.graph.strips[0].routes[0] = p.graph.strips[0].routes[1] = true;
C.applyCopy(p, "strip", 0, [["strip", 2]], ["routes"], { canRoute: (s, b) => b !== 1 });
assert.deepEqual(p.graph.strips[2].routes.slice(0, 3), [true, false, false]);

// Cross type: only what both have (volume/mute, tone, loudness); nothing else moves.
p = preset(); p.graph.strips[0].gain = 0.3; p.graph.strips[0].tone.treble = 4; p.graph.strips[0].gate.enabled = true;
assert.deepEqual(ALL(p, "strip", 0, "bus", 0), ["level", "tone", "loudness", "groups"]);
assert.ok(!ALL(p, "strip", 0, "bus", 0).includes("eq") && !ALL(p, "strip", 0, "bus", 0).includes("routes"));
C.applyCopy(p, "strip", 0, [["bus", 2]], ALL(p, "strip", 0, "bus", 2));
assert.equal(p.graph.buses[2].gain, 0.3); assert.equal(p.graph.buses[2].tone.treble, 4);
assert.equal(p.graph.buses[2].gate.enabled, false, "an input's gate does not leak onto an output's noise gate");

// Network: jitter only between two network inputs; send options only where both send.
p = preset();
p.vban_in.push({ strip: 5, port: 6980, name: "Spotify", from: "10.0.0.2", jitter_ms: 120, enabled: true, auto: false },
  { strip: 6, port: 6980, name: "Desktop", from: "10.0.0.2", jitter_ms: 60, enabled: true, auto: false });
p.vban_out.push({ strip: 1, bus: 0, to: "10.0.0.3:6980", name: "a", format: "int24", channels: 1 }, { strip: 2, bus: 0, to: "10.0.0.3:6980", name: "b", format: "int16", channels: 2 });
assert.ok(ALL(p, "strip", 5, "strip", 6).includes("jitter") && !ALL(p, "strip", 5, "strip", 0).includes("jitter"));
C.applyCopy(p, "strip", 5, [["strip", 6]], ["jitter"]);
assert.equal(p.vban_in[1].jitter_ms, 120); assert.equal(p.vban_in[1].name, "Desktop", "identity kept");
C.applyCopy(p, "strip", 1, [["strip", 2]], ["send"]);
assert.deepEqual([p.vban_out[1].format, p.vban_out[1].channels, p.vban_out[1].name, p.vban_out[1].to], ["int24", 1, "b", "10.0.0.3:6980"]);

// Shortcut groups: the target joins the source's groups (same partners) and leaves its own.
p = preset();
p.groups = [{ id: "g1", name: "Music", members: [{ kind: "route", strip: 0, bus: 0 }, { kind: "strip", i: 0 }, { kind: "route", strip: 1, bus: 0 }] },
  { id: "g2", name: "Other", members: [{ kind: "strip", i: 2 }] }];
C.applyCopy(p, "strip", 0, [["strip", 2]], ["groups"]);
assert.deepEqual(p.groups[0].members.filter((m) => m.kind !== "route" || m.strip !== 1), [{ kind: "route", strip: 0, bus: 0 }, { kind: "strip", i: 0 }, { kind: "route", strip: 2, bus: 0 }, { kind: "strip", i: 2 }]);
assert.deepEqual(p.groups[1].members, [], "left its old group");

// Preview doesn't touch the preset; Undo restores everything a copy can touch.
p = preset(); p.graph.strips[0].gain = 0.4;
const snap = C.copySnapshot(p);
const pv = C.previewCopy(p, "strip", 0, [["strip", 1]], ["level"]);
assert.deepEqual(pv, [{ kind: "strip", i: 1, parts: ["level"] }]); assert.equal(p.graph.strips[1].gain, 1);
C.applyCopy(p, "strip", 0, [["strip", 1], ["strip", 2]], ["level"]);
assert.equal(p.graph.strips[2].gain, 0.4);
C.copyRestore(p, snap);
assert.equal(p.graph.strips[1].gain, 1); assert.equal(p.graph.strips[2].gain, 1); assert.equal(p.graph.strips[0].gain, 0.4);
// Nothing to change: reported as no parts.
assert.deepEqual(C.previewCopy(preset(), "strip", 0, [["strip", 1]], ["level", "tone"]), [{ kind: "strip", i: 1, parts: [] }]);
// Output -> output: the noise gate and hiss filter travel together; an input has neither.
p = preset();
p.graph.buses[1].gate = { enabled: true, threshold_db: -72 };
p.graph.buses[1].hiss = { enabled: true, cutoff_hz: 5000, cut_db: 20 };
assert.ok(ALL(p, "bus", 1, "bus", 2).includes("noise") && !ALL(p, "bus", 1, "strip", 0).includes("noise"));
C.applyCopy(p, "bus", 1, [["bus", 2], ["bus", 3]], ["noise"]);
for (const i of [2, 3]) { assert.deepEqual(p.graph.buses[i].gate, { enabled: true, threshold_db: -72 }); assert.equal(p.graph.buses[i].hiss.cut_db, 20); }
p.graph.buses[2].hiss.cut_db = 1;
assert.equal(p.graph.buses[1].hiss.cut_db, 20, "copies are independent");
console.log("copy ok");
