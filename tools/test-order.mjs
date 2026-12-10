// Checks crates/potato-ui/ui/order.js. Run: node tools/test-order.mjs
import { createRequire } from "node:module";
import assert from "node:assert/strict";
const O = createRequire(import.meta.url)("../crates/potato-ui/ui/order.js");
const used = (n) => [0, 1, 2, 5].includes(n);

assert.deepEqual(O.orderList(undefined, "strip"), [0, 1, 2, 3, 4, 5, 6, 7], "no order = by number");
assert.deepEqual(O.orderList({ strips: [3, 3, 9, -1, 1.5, 2] }, "strip"), [3, 2, 0, 1, 4, 5, 6, 7], "bad entries dropped, missing appended");
assert.equal(O.orderIsCustom({}, "strip"), false);

// Moving down lands after the target, moving up lands before it.
let o = O.orderMove({}, "strip", 0, 2);
assert.deepEqual(O.orderList(o, "strip"), [1, 2, 0, 3, 4, 5, 6, 7]);
o = O.orderMove(o, "strip", 5, 1);
assert.deepEqual(O.orderList(o, "strip"), [5, 1, 2, 0, 3, 4, 6, 7].filter((_, k) => true).slice(0, 8));
assert.deepEqual(O.orderList(o, "bus"), [0, 1, 2, 3, 4, 5, 6, 7], "outputs are separate from inputs");
assert.equal(O.orderMove(o, "strip", 4, 4), o, "onto itself is a no-op");
// Only slots in use are shown, in the display order.
assert.deepEqual(O.orderShown(o, "strip", used), [5, 1, 2, 0]);
// New inputs go last, whatever slot they took.
assert.deepEqual(O.orderList(O.orderToEnd(o, "strip", 1), "strip").at(-1), 1);
assert.deepEqual(O.orderList(O.orderToEnd(o, "bus", 0), "strip"), O.orderList(o, "strip"), "other kind untouched");
// Persistence: the order survives a JSON round trip (preset save/load) unchanged, and still has all 8 slots.
const back = JSON.parse(JSON.stringify(o));
assert.deepEqual(O.orderList(back, "strip"), O.orderList(o, "strip"));
assert.equal(new Set(O.orderList(back, "strip")).size, 8);
console.log("order ok");
