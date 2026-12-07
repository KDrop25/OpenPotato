// OpenPotato remote relay: pipes end-to-end encrypted messages between a PC and its phones.
// It never sees the pairing key, so it can neither read nor forge commands (see docs/network.md).
//   wss://<host>/pc/<room>     the PC, with "Authorization: Bearer <pc secret>" (claimed on first use)
//   wss://<host>/phone/<room>  a phone; frames are ciphertext strings
// PC frames are {"c": <phone id>, "m": <ciphertext>}; phones get {"pc": true|false} notices.
import { DurableObject } from "cloudflare:workers";

const ROOM = /^\/(pc|phone)\/([0-9a-f]{32})$/;
const MAX = 64 * 1024;
const PHONES = 8;
const RATE = 40; // frames per second per room, both directions
const IDLE_MS = 30 * 864e5; // forget a room's PC claim after 30 days without its PC

export default {
  async fetch(req, env) {
    const path = new URL(req.url).pathname, m = path.match(ROOM);
    if (!m) return new Response(path === "/" ? "OpenPotato relay\n" : "not found\n", { status: path === "/" ? 200 : 404 });
    if (req.headers.get("Upgrade") !== "websocket") return new Response("expected a WebSocket\n", { status: 426 });
    const origin = req.headers.get("Origin");
    if (m[1] === "phone" && origin && !env.ORIGINS.split(",").includes(origin)) return new Response("origin not allowed\n", { status: 403 });
    return env.ROOM.get(env.ROOM.idFromName(m[2])).fetch(req);
  },
};

async function sha256(s) {
  const d = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(s));
  return [...new Uint8Array(d)].map((b) => b.toString(16).padStart(2, "0")).join("");
}

export class Room extends DurableObject {
  win = 0;
  count = 0;

  async fetch(req) {
    const role = new URL(req.url).pathname.split("/")[1];
    if (role === "pc") {
      const secret = (req.headers.get("Authorization") ?? "").replace(/^Bearer /, "");
      if (secret.length < 32) return new Response("missing PC secret\n", { status: 401 });
      const hash = await sha256(secret), owner = await this.ctx.storage.get("owner");
      if (owner && owner !== hash) return new Response("this room belongs to another PC\n", { status: 403 });
      if (!owner) await this.ctx.storage.put("owner", hash);
      for (const old of this.ctx.getWebSockets("pc")) old.close(4000, "replaced by a newer PC connection");
      await this.ctx.storage.deleteAlarm();
    } else if (this.ctx.getWebSockets("phone").length >= PHONES) {
      return new Response("too many phones\n", { status: 429 });
    }
    const [client, server] = Object.values(new WebSocketPair());
    const id = crypto.randomUUID();
    this.ctx.acceptWebSocket(server, role === "pc" ? ["pc"] : ["phone", id]);
    server.serializeAttachment({ role, id });
    if (role === "pc") this.notify(true);
    else server.send(JSON.stringify({ pc: this.ctx.getWebSockets("pc").length > 0 }));
    return new Response(null, { status: 101, webSocket: client });
  }

  notify(pc) {
    for (const p of this.ctx.getWebSockets("phone")) p.send(JSON.stringify({ pc }));
  }

  // ponytail: in-memory window, resets when the object hibernates; per-connection limits if abused.
  limited() {
    const s = Math.floor(Date.now() / 1000);
    if (s !== this.win) [this.win, this.count] = [s, 0];
    return ++this.count > RATE;
  }

  async webSocketMessage(ws, msg) {
    if (typeof msg !== "string" || msg.length > MAX) return ws.close(1009, "message too big or not text");
    if (this.limited()) return;
    const { role, id } = ws.deserializeAttachment();
    if (role === "phone") {
      for (const pc of this.ctx.getWebSockets("pc")) pc.send(JSON.stringify({ c: id, m: msg }));
      return;
    }
    let f;
    try { f = JSON.parse(msg); } catch { return; }
    if (typeof f.c !== "string" || typeof f.m !== "string") return;
    for (const p of this.ctx.getWebSockets(f.c)) p.send(f.m);
  }

  async webSocketClose(ws) {
    const { role } = ws.deserializeAttachment();
    if (role === "pc" && this.ctx.getWebSockets("pc").every((s) => s === ws)) {
      this.notify(false);
      await this.ctx.storage.setAlarm(Date.now() + IDLE_MS);
    }
  }

  async webSocketError(ws) {
    await this.webSocketClose(ws);
  }

  async alarm() {
    if (this.ctx.getWebSockets("pc").length === 0) await this.ctx.storage.deleteAll();
  }
}
