// Relay smoke test. Run `npx wrangler dev --port 8787` in relay/, then `node test.mjs [ws://localhost:8787]`.
import assert from "node:assert/strict";
import { randomBytes } from "node:crypto";

const base = process.argv[2] ?? "ws://localhost:8787";
const room = randomBytes(16).toString("hex");
const secret = randomBytes(32).toString("hex");

// Node's built-in WebSocket is undici's, which takes a `headers` option.
const WS = globalThis.WebSocket;
const open = (path, headers) =>
  new Promise((ok, bad) => {
    const ws = new WS(`${base}${path}`, headers ? { headers } : undefined);
    const inbox = [];
    ws.onmessage = (e) => inbox.push(String(e.data));
    ws.onopen = () => ok({ ws, inbox });
    ws.onerror = () => bad(new Error(`${path} refused`));
  });
const until = async (f, what) => {
  for (let i = 0; i < 50; i++) { if (f()) return; await new Promise((r) => setTimeout(r, 50)); }
  assert.fail(`timed out: ${what}`);
};

const pc = await open(`/pc/${room}`, { Authorization: `Bearer ${secret}` });
const phone = await open(`/phone/${room}`);
await until(() => phone.inbox.includes('{"pc":true}'), "phone told the PC is online");

phone.ws.send("cipher-1");
await until(() => pc.inbox.length === 1, "PC got the phone frame");
const { c, m } = JSON.parse(pc.inbox[0]);
assert.equal(m, "cipher-1");
pc.ws.send(JSON.stringify({ c, m: "reply-1" }));
await until(() => phone.inbox.includes("reply-1"), "phone got the reply");

await assert.rejects(open(`/pc/${room}`, { Authorization: `Bearer ${"x".repeat(64)}` }), "a PC with another secret is refused");
await assert.rejects(open(`/pc/${room}`), "a PC without a secret is refused");
await assert.rejects(open(`/phone/${room}`, { Origin: "https://evil.example" }), "other sites are refused");

phone.ws.send("x".repeat(64 * 1024 + 1));
await until(() => phone.ws.readyState === WS.CLOSED, "oversized frame closes the phone");

pc.ws.close();
const phone2 = await open(`/phone/${room}`);
await until(() => phone2.inbox.includes('{"pc":false}'), "phone told the PC is offline");
phone2.ws.close();
console.log("relay ok");
