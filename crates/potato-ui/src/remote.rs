//! Phone remote: a small HTTP server on the LAN. Serves the remote page and a JSON API guarded
//! by a random token. Media and per-app actions run here; mixer actions are queued for the
//! desktop UI, which owns the session (see `Events`).
//!
//! The QR code opens https://openpotato.vyskatech.com/rc#k=…&l=…&t=…, which an HTTPS page can't
//! use to reach this LAN server, so the same API also runs over a relay (relay/): this PC keeps a
//! WebSocket open to it and phones send requests sealed with AES-256-GCM under the pairing key
//! `k`. The key lives only in the link's #fragment, so the relay can neither read nor forge them.
use aes_gcm::{
    aead::{Aead, KeyInit, Payload},
    Aes256Gcm, Nonce,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, VecDeque},
    io::Read,
    net::{IpAddr, TcpStream, ToSocketAddrs},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tiny_http::{Header, Method, Request, Response, Server};

const PAGE: &str = include_str!("../remote/index.html");
const MAX_BODY: u64 = 64 * 1024;
/// Where the QR code points; the site serves the same page as `PAGE`.
const SITE: &str = "https://openpotato.vyskatech.com/rc";
pub const RELAY_HOST: &str = "openpotato-relay.vyskatech.com";
/// Relay requests older or newer than this are dropped (replays, badly set clocks).
const MAX_SKEW_MS: u64 = 5 * 60 * 1000;

type Clients = Arc<Mutex<HashMap<String, Instant>>>;

/// Events for the desktop UI to apply (hotkeys and remote mixer actions); it polls them.
#[derive(Default)]
pub struct Events(Mutex<VecDeque<Value>>);

impl Events {
    pub fn push(&self, v: Value) {
        let mut q = self.0.lock().unwrap();
        if q.len() < 256 {
            q.push_back(v);
        }
    }
    pub fn drain(&self) -> Vec<Value> {
        self.0.lock().unwrap().drain(..).collect()
    }
}

pub struct Remote {
    /// LAN link (PC-to-PC control and "Copy link").
    pub url: String,
    /// The link in the QR code: the site's page, paired through the relay.
    pub pair_url: String,
    /// Pairing secret (128 hex), saved by the UI so the QR code stays the same.
    pub key: String,
    pub qr_svg: String,
    running: Arc<AtomicBool>,
    clients: Clients,
    threads: Vec<JoinHandle<()>>,
}

impl Remote {
    pub fn clients(&self) -> usize {
        let mut c = self.clients.lock().unwrap();
        c.retain(|_, t| t.elapsed() < Duration::from_secs(10));
        c.len()
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Relaxed);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

/// This PC's LAN address. Connecting a UDP socket sends nothing; it only picks the interface.
pub fn local_ip() -> Option<String> {
    std::net::UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| s.connect("192.0.2.1:9").and(s.local_addr()))
        .ok()
        .map(|a| a.ip().to_string())
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn random_hex(n: usize) -> Result<String, String> {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).map_err(|e| e.to_string())?;
    Ok(hex(&b))
}

fn kept(saved: Option<&str>, len: usize) -> Option<String> {
    saved
        .filter(|t| t.len() == len && t.bytes().all(|c| c.is_ascii_hexdigit()))
        .map(str::to_lowercase)
}

/// What the 64-byte pairing secret gives: the key phones get (k), the relay room both sides
/// join, and the PC's own relay password, which phones never see.
struct Pairing {
    k: [u8; 32],
    room: String,
    pc_secret: String,
}

fn pairing(secret_hex: &str) -> Pairing {
    let s: Vec<u8> = (0..secret_hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&secret_hex[i..i + 2], 16).unwrap_or(0))
        .collect();
    let mut k = [0u8; 32];
    k.copy_from_slice(&s[..32]);
    let room = hex(&Sha256::new().chain_update(b"op-room").chain_update(k).finalize())[..32].to_string();
    let pc_secret = hex(&Sha256::new().chain_update(b"op-pc").chain_update(&s).finalize());
    Pairing { k, room, pc_secret }
}

/// base64url(nonce ‖ AES-256-GCM(msg)); `aad` says which way it goes ("req" or "res").
fn seal(k: &[u8; 32], aad: &[u8], msg: &[u8]) -> String {
    let mut n = [0u8; 12];
    getrandom::fill(&mut n).expect("system random");
    let ct = Aes256Gcm::new(k.into())
        .encrypt(Nonce::from_slice(&n), Payload { msg, aad })
        .expect("AES-GCM encrypt");
    B64.encode([&n[..], &ct].concat())
}

fn unseal(k: &[u8; 32], aad: &[u8], s: &str) -> Option<Vec<u8>> {
    let b = B64.decode(s).ok()?;
    if b.len() < 12 + 16 {
        return None;
    }
    Aes256Gcm::new(k.into())
        .decrypt(Nonce::from_slice(&b[..12]), Payload { msg: &b[12..], aad })
        .ok()
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Length-independent comparison, so response timing does not leak the token.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

fn qr(url: &str) -> Result<String, String> {
    use qrcode::render::svg;
    let code = qrcode::QrCode::new(url.as_bytes()).map_err(|e| e.to_string())?;
    let (w, h) = code
        .render::<char>()
        .quiet_zone(true)
        .module_dimensions(1, 1)
        .build()
        .lines()
        .fold((0, 0), |(_, h), l| (l.chars().count(), h + 1));
    let svg = code
        .render::<svg::Color>()
        .module_dimensions(1, 1)
        .dark_color(svg::Color("#000000"))
        .light_color(svg::Color("#ffffff"))
        .build();
    // A viewBox lets the UI scale the code with CSS.
    Ok(svg.replacen("<svg ", &format!("<svg viewBox=\"0 0 {w} {h}\" "), 1))
}

/// `bind`: adapter address to serve on (0.0.0.0 = all; the QR code then shows the default one).
/// `keep` / `keep_key`: the token and pairing secret from last time, so saved links keep working.
/// `relay`: relay host to join (None: LAN only, as in tests).
pub fn start(
    bind: IpAddr,
    port: u16,
    published: Arc<Mutex<Value>>,
    events: Arc<Events>,
    keep: Option<&str>,
    keep_key: Option<&str>,
    relay: Option<&str>,
) -> Result<Remote, String> {
    let ip = match bind.is_unspecified() {
        true => {
            local_ip().ok_or("no network connection: the phone remote needs Wi-Fi or Ethernet")?
        }
        false => bind.to_string(),
    };
    let server = Server::http((bind, port))
        .map_err(|e| format!("cannot listen on port {port} (another app may use it): {e}"))?;
    let tok = match kept(keep, 32) {
        Some(t) => t,
        None => random_hex(16)?,
    };
    let key = match kept(keep_key, 128) {
        Some(k) => k,
        None => random_hex(64)?,
    };
    let p = pairing(&key);
    let url = format!("http://{ip}:{port}/?t={tok}");
    let pair_url = format!("{SITE}#k={}&l={ip}:{port}&t={tok}", B64.encode(p.k));
    let running = Arc::new(AtomicBool::new(true));
    let clients: Clients = Arc::default();
    let mut threads = vec![{
        let (running, clients, published, events) =
            (running.clone(), clients.clone(), published.clone(), events.clone());
        thread::Builder::new()
            .name("potato-remote".into())
            .spawn(move || {
                while running.load(Ordering::Relaxed) {
                    if let Ok(Some(req)) = server.recv_timeout(Duration::from_millis(200)) {
                        handle(req, &tok, &published, &events, &clients);
                    }
                }
            })
            .map_err(|e| e.to_string())?
    }];
    if let Some(host) = relay {
        let (running, clients, host) = (running.clone(), clients.clone(), host.to_string());
        threads.push(
            thread::Builder::new()
                .name("potato-relay".into())
                .spawn(move || relay_loop(&host, &p, &running, &published, &events, &clients))
                .map_err(|e| e.to_string())?,
        );
    }
    Ok(Remote {
        qr_svg: qr(&pair_url)?,
        url,
        pair_url,
        key,
        running,
        clients,
        threads,
    })
}

/// Stays joined to the relay while the remote runs; reconnects with backoff (1 s … 60 s).
fn relay_loop(
    host: &str,
    p: &Pairing,
    running: &AtomicBool,
    published: &Mutex<Value>,
    events: &Events,
    clients: &Mutex<HashMap<String, Instant>>,
) {
    let mut seen = HashMap::new();
    let mut wait = 1;
    while running.load(Ordering::Relaxed) {
        let start = Instant::now();
        if let Err(e) = relay_session(host, p, running, &mut seen, published, events, clients) {
            eprintln!("phone remote relay: {e}");
        }
        wait = if start.elapsed() > Duration::from_secs(60) { 1 } else { (wait * 2).min(60) };
        for _ in 0..wait * 5 {
            if !running.load(Ordering::Relaxed) {
                return;
            }
            thread::sleep(Duration::from_millis(200));
        }
    }
}

fn relay_session(
    host: &str,
    p: &Pairing,
    running: &AtomicBool,
    seen: &mut HashMap<String, u64>,
    published: &Mutex<Value>,
    events: &Events,
    clients: &Mutex<HashMap<String, Instant>>,
) -> Result<(), String> {
    use tungstenite::{stream::MaybeTlsStream, ClientRequestBuilder, Message};
    let addr = (host, 443)
        .to_socket_addrs()
        .map_err(|e| e.to_string())?
        .next()
        .ok_or("relay host not found")?;
    let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(10)).map_err(|e| e.to_string())?;
    tcp.set_read_timeout(Some(Duration::from_secs(10))).map_err(|e| e.to_string())?;
    let uri = format!("wss://{host}/pc/{}", p.room).parse().map_err(|e| format!("{e}"))?;
    let req = ClientRequestBuilder::new(uri).with_header("Authorization", format!("Bearer {}", p.pc_secret));
    let (mut ws, _) = tungstenite::client_tls_with_config(req, tcp, None, None).map_err(|e| e.to_string())?;
    // Short reads from here on, so `running` is checked often.
    let sock = match ws.get_ref() {
        MaybeTlsStream::Rustls(s) => &s.sock,
        MaybeTlsStream::Plain(s) => s,
        _ => return Err("unexpected TLS stream".into()),
    };
    sock.set_read_timeout(Some(Duration::from_millis(200))).map_err(|e| e.to_string())?;
    let mut ping = Instant::now();
    while running.load(Ordering::Relaxed) {
        if ping.elapsed() > Duration::from_secs(30) {
            ws.send(Message::Ping(Default::default())).map_err(|e| e.to_string())?;
            ping = Instant::now();
        }
        match ws.read() {
            Ok(Message::Text(t)) => {
                let run = |m: &str, path: &str, b: Option<&Value>| dispatch(m, path, b, published, events);
                if let Some((phone, out)) = relay_frame(&p.k, seen, now_ms(), &t, run) {
                    clients.lock().unwrap().insert(format!("relay:{phone}"), Instant::now());
                    ws.send(Message::text(out)).map_err(|e| e.to_string())?;
                }
            }
            Ok(Message::Close(_)) => return Ok(()),
            Ok(_) => {}
            Err(tungstenite::Error::Io(e))
                if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    let _ = ws.close(None);
    Ok(())
}

/// One relay frame {"c": phone, "m": sealed request} → (phone, reply frame). None drops it:
/// not sealed with our key, too old or new, or a replay of a request already answered.
fn relay_frame(
    k: &[u8; 32],
    seen: &mut HashMap<String, u64>,
    now: u64,
    frame: &str,
    run: impl FnOnce(&str, &str, Option<&Value>) -> (u16, Value),
) -> Option<(String, String)> {
    let f: Value = serde_json::from_str(frame).ok()?;
    let phone = f["c"].as_str()?.to_string();
    let req: Value = serde_json::from_slice(&unseal(k, b"req", f["m"].as_str()?)?).ok()?;
    let (id, ts) = (req["id"].as_str()?.to_string(), req["ts"].as_u64()?);
    if now.abs_diff(ts) > MAX_SKEW_MS || seen.contains_key(&id) {
        return None;
    }
    seen.retain(|_, t| now.abs_diff(*t) <= 2 * MAX_SKEW_MS);
    seen.insert(id.clone(), ts);
    let body = req.get("body").filter(|b| !b.is_null());
    let (code, out) = run(req["method"].as_str()?, req["path"].as_str()?, body);
    let reply = json!({ "id": id, "code": code, "body": out }).to_string();
    Some((phone.clone(), json!({ "c": phone, "m": seal(k, b"res", reply.as_bytes()) }).to_string()))
}

fn header(name: &str, value: &str) -> Header {
    Header::from_bytes(name.as_bytes(), value.as_bytes()).unwrap()
}

fn reply(req: Request, code: u16, body: String, ctype: &str) {
    let r = Response::from_string(body)
        .with_status_code(code)
        .with_header(header("Content-Type", ctype))
        .with_header(header("Cache-Control", "no-store"))
        .with_header(header("X-Content-Type-Options", "nosniff"));
    let _ = req.respond(r);
}

fn error(req: Request, code: u16, msg: &str) {
    reply(
        req,
        code,
        json!({ "error": msg }).to_string(),
        "application/json",
    );
}

fn handle(
    mut req: Request,
    tok: &str,
    published: &Mutex<Value>,
    events: &Events,
    clients: &Mutex<HashMap<String, Instant>>,
) {
    let path = req.url().split('?').next().unwrap_or("").to_string();
    match (req.method(), path.as_str()) {
        (Method::Get, "/") => return reply(req, 200, PAGE.into(), "text/html; charset=utf-8"),
        (_, p) if !p.starts_with("/api/") => return error(req, 404, "not found"),
        _ => {}
    }
    let given = req
        .headers()
        .iter()
        .find(|h| h.field.equiv("X-Token"))
        .map(|h| h.value.as_str().to_string())
        .unwrap_or_default();
    if !same(&given, tok) {
        return error(req, 401, "wrong or missing token: scan the QR code again");
    }
    if let Some(a) = req.remote_addr() {
        clients.lock().unwrap().insert(a.ip().to_string(), Instant::now());
    }
    let method = if *req.method() == Method::Post { "POST" } else { "GET" };
    let body = match method {
        "POST" => {
            let mut s = String::new();
            if req.as_reader().take(MAX_BODY).read_to_string(&mut s).is_err() {
                return error(req, 400, "unreadable body");
            }
            match serde_json::from_str::<Value>(&s) {
                Ok(v) => Some(v),
                Err(_) => return error(req, 400, "body must be JSON"),
            }
        }
        _ => None,
    };
    match dispatch(method, &path, body.as_ref(), published, events) {
        (204, _) => reply(req, 204, String::new(), "text/plain"),
        (code, v) => reply(req, code, v.to_string(), "application/json"),
    }
}

/// The API, shared by the LAN server and the relay: (status, JSON body).
fn dispatch(
    method: &str,
    path: &str,
    body: Option<&Value>,
    published: &Mutex<Value>,
    events: &Events,
) -> (u16, Value) {
    match (method, path) {
        ("GET", "/api/state") => (
            200,
            json!({
                "mixer": published.lock().unwrap().clone(),
                "media": platform::media(),
                "apps": platform::apps(),
                "room": platform::room(),
                "scan": platform::scan(),
            }),
        ),
        ("POST", "/api/action") => {
            let Some(action) = body else {
                return (400, json!({ "error": "body must be JSON" }));
            };
            match platform::act(action) {
                Some(Err(msg)) => (422, json!({ "error": msg })),
                Some(Ok(())) => (204, Value::Null),
                None => {
                    events.push(json!({ "kind": "remote", "action": action }));
                    (204, Value::Null)
                }
            }
        }
        _ => (404, json!({ "error": "not found" })),
    }
}

/// Actions the server runs itself (media, per-app); None = forward to the desktop UI.
#[cfg(windows)]
mod platform {
    use crate::{media as m, winaudio};
    use serde_json::{json, Value};

    pub fn media() -> Value {
        json!(m::list().unwrap_or_default())
    }
    pub fn apps() -> Value {
        json!(winaudio::apps().unwrap_or_default())
    }
    pub fn room() -> Value {
        crate::room::state()
    }
    pub fn scan() -> Value {
        crate::pair::state()
    }
    pub fn act(a: &Value) -> Option<Result<(), String>> {
        if let Some(r) = crate::room::act(a) {
            return Some(r);
        }
        if let Some(r) = crate::pair::act(a) {
            return Some(r);
        }
        let pid = || {
            a["pid"]
                .as_u64()
                .and_then(|p| u32::try_from(p).ok())
                .ok_or("missing pid".to_string())
        };
        Some(match a["type"].as_str()? {
            "media" => m::command(a["id"].as_str(), a["cmd"].as_str().unwrap_or("")),
            "app_volume" => pid().and_then(|p| {
                let v = a["volume"].as_f64().ok_or("missing volume")?;
                winaudio::set_volume(p, v as f32)
            }),
            "app_mute" => {
                pid().and_then(|p| winaudio::set_mute(p, a["muted"].as_bool().unwrap_or(false)))
            }
            _ => return None,
        })
    }
}

#[cfg(not(windows))]
mod platform {
    use serde_json::{json, Value};
    pub fn media() -> Value {
        json!([])
    }
    pub fn apps() -> Value {
        json!([])
    }
    pub fn room() -> Value {
        Value::Null
    }
    pub fn scan() -> Value {
        Value::Null
    }
    pub fn act(a: &Value) -> Option<Result<(), String>> {
        matches!(a["type"].as_str()?, "media" | "app_volume" | "app_mute" | "bt_pair")
            .then(|| Err("not supported on this system".to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(port: u16, method: &str, path: &str, tok: Option<&str>, body: &str) -> (u16, String) {
        use std::io::Write;
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        let auth = tok.map(|t| format!("X-Token: {t}\r\n")).unwrap_or_default();
        write!(
            s,
            "{method} {path} HTTP/1.1\r\nHost: x\r\n{auth}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        let code = out[9..12].parse().unwrap();
        (code, out.split("\r\n\r\n").nth(1).unwrap_or("").to_string())
    }

    #[test]
    fn token_guards_api_and_actions_reach_the_ui() {
        let published = Arc::new(Mutex::new(json!({ "running": true })));
        let events = Arc::new(Events::default());
        let port = 18686;
        // Loopback only: listening on every adapter would raise a Windows firewall prompt.
        let r = start(
            IpAddr::from([127, 0, 0, 1]),
            port,
            published,
            events.clone(),
            Some(&"ab".repeat(16)),
            Some(&"cd".repeat(64)),
            None,
        )
        .unwrap();
        let tok = r.url.split("t=").nth(1).unwrap().to_string();
        assert_eq!(tok, "ab".repeat(16), "a saved token is kept");
        assert_eq!(r.key, "cd".repeat(64), "a saved pairing secret is kept");
        let k = B64.encode(pairing(&r.key).k);
        assert_eq!(
            r.pair_url,
            format!("https://openpotato.vyskatech.com/rc#k={k}&l=127.0.0.1:{port}&t={tok}")
        );
        assert!(r.qr_svg.contains("<svg viewBox=\"0 0 "));

        assert_eq!(call(port, "GET", "/", None, "").0, 200);
        assert_eq!(call(port, "GET", "/api/state", None, "").0, 401);
        assert_eq!(
            call(port, "GET", "/api/state", Some("0".repeat(32).as_str()), "").0,
            401
        );
        let (code, body) = call(port, "GET", "/api/state", Some(&tok), "");
        assert_eq!(code, 200);
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap()["mixer"]["running"],
            true
        );

        let a = r#"{"type":"strip_mute","i":0,"on":true}"#;
        assert_eq!(call(port, "POST", "/api/action", Some(&tok), a).0, 204);
        assert_eq!(call(port, "POST", "/api/action", Some(&tok), "nope").0, 400);
        let ev = events.drain();
        assert_eq!(
            ev,
            [json!({ "kind": "remote", "action": serde_json::from_str::<Value>(a).unwrap() })]
        );
        assert_eq!(r.clients(), 1);
    }

    #[test]
    fn relay_frames_need_the_key_and_are_answered_once() {
        let p = pairing(&"0f".repeat(64));
        assert_eq!(p.room.len(), 32);
        assert_ne!(p.pc_secret, hex(&p.k), "phones can't derive the PC's relay password");
        let now = 1_800_000_000_000u64;
        let frame = |k: &[u8; 32], id: &str, ts: u64| {
            let req = json!({ "id": id, "ts": ts, "method": "POST", "path": "/api/action", "body": { "type": "audio", "on": true } });
            json!({ "c": "phone-1", "m": seal(k, b"req", req.to_string().as_bytes()) }).to_string()
        };
        let run = |m: &str, path: &str, b: Option<&Value>| {
            assert_eq!((m, path, b.unwrap()["type"].as_str()), ("POST", "/api/action", Some("audio")));
            (204, Value::Null)
        };
        let mut seen = HashMap::new();

        let (phone, out) = relay_frame(&p.k, &mut seen, now, &frame(&p.k, "a", now), run).unwrap();
        assert_eq!(phone, "phone-1");
        let out: Value = serde_json::from_str(&out).unwrap();
        let reply: Value = serde_json::from_slice(&unseal(&p.k, b"res", out["m"].as_str().unwrap()).unwrap()).unwrap();
        assert_eq!((reply["id"].as_str(), reply["code"].as_u64()), (Some("a"), Some(204)));
        assert!(unseal(&p.k, b"req", out["m"].as_str().unwrap()).is_none(), "a reply can't pass as a request");

        let never = |_: &str, _: &str, _: Option<&Value>| -> (u16, Value) { panic!("must not run") };
        assert!(relay_frame(&p.k, &mut seen, now, &frame(&p.k, "a", now), never).is_none(), "replay");
        assert!(relay_frame(&p.k, &mut seen, now, &frame(&p.k, "b", now - MAX_SKEW_MS - 1), never).is_none(), "too old");
        assert!(relay_frame(&p.k, &mut seen, now, &frame(&[7; 32], "c", now), never).is_none(), "wrong key");
        assert!(relay_frame(&p.k, &mut seen, now, r#"{"c":"x","m":"AAAA"}"#, never).is_none(), "garbage");
    }
}
