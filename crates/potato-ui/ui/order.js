// Display order of inputs and outputs. Pure, no DOM; tested by tools/test-order.mjs.
// An order is {strips: [slot...], buses: [slot...]}; missing slots are appended by number, so an
// empty or older order means "by number". Slot numbers, routing and the engine never change.
"use strict";
const ORDER_KEY = (kind) => (kind === "strip" ? "strips" : "buses");
function orderList(order, kind) {
  const o = (order?.[ORDER_KEY(kind)] ?? []).filter((n, k, a) => Number.isInteger(n) && n >= 0 && n < 8 && a.indexOf(n) === k);
  for (let n = 0; n < 8; n++) if (!o.includes(n)) o.push(n);
  return o;
}
const orderIsCustom = (order, kind) => orderList(order, kind).some((n, k) => n !== k);
// Slots in display order; `used` (optional) keeps only those in use.
const orderShown = (order, kind, used) => orderList(order, kind).filter((n) => !used || used(n));
// Take slot i out and put it where slot j is, the others shifting: moving down lands after j, up lands before.
function orderMove(order, kind, i, j) {
  const o = orderList(order, kind), from = o.indexOf(i), to = o.indexOf(j);
  if (i === j || from < 0 || to < 0) return order;
  o.splice(from, 1);
  o.splice(to, 0, i);
  return { strips: orderList(order, "strip"), buses: orderList(order, "bus"), [ORDER_KEY(kind)]: o };
}
// A slot that just came into use (a new input, an auto-claimed stream) goes last.
function orderToEnd(order, kind, i) {
  const o = orderList(order, kind).filter((n) => n !== i).concat(i);
  return { strips: orderList(order, "strip"), buses: orderList(order, "bus"), [ORDER_KEY(kind)]: o };
}
if (typeof module !== "undefined") module.exports = { orderList, orderIsCustom, orderShown, orderMove, orderToEnd };
