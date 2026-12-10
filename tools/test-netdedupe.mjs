// Checks crates/potato-ui/ui/netdedupe.js. Run: node tools/test-netdedupe.mjs
import { createRequire } from "node:module";
import assert from "node:assert/strict";
const N = createRequire(import.meta.url)("../crates/potato-ui/ui/netdedupe.js");
const v = (strip, name, from = "10.0.0.2", extra = {}) => ({ strip, port: 6980, name, from, enabled: true, auto: false, ...extra });

// One Add of a stream that is already taken finds the existing input, so no second strip is made.
const list = [v(0, "Spotify")];
assert.equal(N.netInFor(list, { port: 6980, name: "Spotify", from: "10.0.0.2" }).strip, 0);
assert.equal(N.netInFor(list, { port: 6980, name: "Desktop audio", from: "10.0.0.2" }), undefined);
assert.equal(N.netInFor(list, { port: 6981, name: "Spotify", from: "10.0.0.2" }), undefined, "another port is another stream");
assert.equal(N.netInFor([v(0, "Spotify", "10.0.0.2", { enabled: false })], { port: 6980, name: "Spotify", from: "10.0.0.2" }), undefined);
// A catch-all does not block adding one named stream; the engine gives that stream to the named input.
assert.equal(N.netInFor([v(0, "")], { port: 6980, name: "Spotify", from: "10.0.0.2" }), undefined);

// Existing duplicates merge on load: the first stays, the extra strips are reported to clear.
const p = { vban_in: [v(2, "Spotify"), v(3, "Spotify"), v(4, "Desktop audio"), v(5, "Spotify", "10.0.0.9"), { strip: 8, port: 6980, auto: true }, v(6, "Spotify")] };
assert.deepEqual(N.dedupeNetIn(p), [3, 6]);
assert.deepEqual(p.vban_in.map((x) => x.strip), [2, 4, 5, 8]);
assert.deepEqual(N.dedupeNetIn(p), [], "idempotent");
console.log("netdedupe ok");
