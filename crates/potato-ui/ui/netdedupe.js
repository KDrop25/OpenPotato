// Network inputs that listen for the same thing. Pure, no DOM; tested by tools/test-netdedupe.mjs.
"use strict";
// Same (port, stream name, sender) = the same stream: only the first keeps playing it.
const netKey = (v) => `${v.port}|${v.name ?? ""}|${v.from ?? ""}`;
const sameStream = (a, b) => netKey(a) === netKey(b);
// Does an existing, enabled input already take what `want` ({port, name, from}) would take?
// An "any stream" input (empty name) only counts for an "any stream" request: a single named stream
// next to it is allowed (the engine gives each packet to the most specific one).
function netInFor(vbanIn, want) {
  return vbanIn.find((v) => v.enabled !== false && !v.auto && sameStream(v, want));
}
// Drop duplicate entries (keep the first, with the user's settings) and return the strips they used.
function dedupeNetIn(p) {
  const seen = new Set(), freed = [];
  p.vban_in = p.vban_in.filter((v) => {
    if (v.auto) return true;
    const k = netKey(v);
    if (seen.has(k)) { freed.push(v.strip); return false; }
    seen.add(k);
    return true;
  });
  return freed;
}
if (typeof module !== "undefined") module.exports = { netKey, sameStream, netInFor, dedupeNetIn };
