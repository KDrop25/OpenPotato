// Checks crates/potato-ui/ui/groups.js. Run: node tools/test-groups.mjs
import { createRequire } from "node:module";
import assert from "node:assert/strict";

const G = createRequire(import.meta.url)("../crates/potato-ui/ui/groups.js");
const graph = () => ({
  strips: Array.from({ length: 8 }, () => ({ gain: 1, mute: false, solo: false, routes: Array(8).fill(false), route_db: Array(8).fill(0),
    tone: { bass: 0, mid: 0, treble: 0 }, color: { x: 0, y: 0 }, loudness: { enabled: false, db: 6 } })),
  buses: Array.from({ length: 8 }, () => ({ gain: 1, mute: false, auto_limit: true, limiter: { enabled: false, ceiling_db: -1 },
    loudness: { enabled: false, db: 6 }, tone: { bass: 0, mid: 0, treble: 0 },
    eq: { enabled: false, bands: [0, 0, 0, 0].map(() => ({ gain_db: 0 })) } })),
});
const near = (a, b) => assert.ok(Math.abs(a - b) < 1e-6, `${a} != ${b}`);
const route = (strip, bus) => ({ kind: "route", strip, bus });

// Relative nudge: each member clamps on its own.
let g = graph();
g.strips[0].route_db[0] = 10;
const grp = { id: "a", name: "A", members: [route(0, 0), route(1, 0), { kind: "bus", i: 1 }], level_db: 0 };
G.groupNudge(g, grp, 4);
near(g.strips[0].route_db[0], 12); // clamped at +12
near(g.strips[1].route_db[0], 4);
near(G.dbOf(g.buses[1].gain), 4);
G.groupNudge(g, grp, -200);
near(g.strips[0].route_db[0], -60);
near(g.buses[1].gain, 0); // bottom is silence

// Absolute set keeps offsets.
g = graph();
g.strips[1].route_db[0] = -6;
const b = { id: "b", name: "B", members: [route(0, 0), route(1, 0)], level_db: 0 };
G.groupSet(g, b, 3);
near(g.strips[0].route_db[0], 3);
near(g.strips[1].route_db[0], -3);
near(b.level_db, 3);

// An input in two groups: changes add up.
g = graph();
const x = { id: "x", name: "X", members: [route(2, 1)] }, y = { id: "y", name: "Y", members: [route(2, 1)] };
G.groupNudge(g, x, 2);
G.groupNudge(g, y, 2);
near(g.strips[2].route_db[1], 4);

// Mute: all muted -> unmute all, else mute all. Routes mute by switching off.
g = graph();
g.strips[0].routes[0] = true;
const m = { id: "m", name: "M", members: [route(0, 0), { kind: "strip", i: 3 }] };
assert.equal(G.groupMute(g, m), true);
assert.equal(g.strips[0].routes[0], false);
assert.equal(g.strips[3].mute, true);
assert.equal(G.groupMute(g, m), false);
assert.equal(g.strips[0].routes[0], true);

// Bad members (from a phone or a hand-edited config) are ignored.
for (const bad of [null, {}, { kind: "route", strip: 8, bus: 0 }, { kind: "strip", i: -1 }, { kind: "bus", i: 1.5 }, { kind: "x", i: 0 }])
  assert.equal(G.validMember(bad), false);
g = graph();
G.groupNudge(g, { members: [{ kind: "strip", i: 99 }], level_db: 0 }, 3); // no throw
G.groupNudge(g, { members: [route(0, 0)], level_db: 0 }, NaN);
near(g.strips[0].route_db[0], 0);

// Auto limiter: on only when boosted, never when turned off (mirrors potato-core).
g = graph();
g.strips[0].routes[0] = true;
assert.equal(G.limiting(g, 0), false);
g.strips[0].route_db[0] = 6;
assert.equal(G.boosted(g, 0), true);
assert.equal(G.limiting(g, 0), true);
g.buses[0].auto_limit = false;
assert.equal(G.limiting(g, 0), false);
g.strips[0].routes[0] = false;
assert.equal(G.boosted(g, 0), false);

// EQ presets apply and are recognised; editing makes them "Custom".
g = graph();
assert.equal(G.eqPresetOf(g, "strip", 0), "flat");
assert.ok(G.applyEqPreset(g, "bus", 2, "speech"));
assert.equal(g.buses[2].eq.enabled, true);
assert.equal(G.eqPresetOf(g, "bus", 2), "speech");
g.buses[2].eq.bands[0].gain_db = 1;
assert.equal(G.eqPresetOf(g, "bus", 2), "");
assert.equal(G.applyEqPreset(g, "bus", 9, "speech"), false);
assert.equal(G.applyEqPreset(g, "strip", 0, "nope"), false);
for (const kind of ["strip", "bus"]) for (const k of Object.keys(G.EQ_PRESETS[kind])) {
  g = graph();
  G.applyEqPreset(g, kind, 0, k);
  assert.equal(G.eqPresetOf(g, kind, 0), k === "flat" ? "flat" : k, `${kind} ${k}`);
}
console.log("groups ok");
