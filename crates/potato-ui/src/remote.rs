//! Phone remote: a small HTTP server on the LAN. Serves the remote page and a JSON API guarded
//! by a random token that travels in the QR code. Media and per-app actions run here; mixer
//! actions are queued for the desktop UI, which owns the session (see `Events`).
use serde_json::{json, Value};
use std::{
    collections::{HashMap, VecDeque},
    io::Read,
    net::IpAddr,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use tiny_http::{Header, Method, Request, Response, Server};

const PAGE: &str = include_str!("../remote/index.html");
const MAX_BODY: u64 = 64 * 1024;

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
    pub url: String,
    pub qr_svg: String,
    running: Arc<AtomicBool>,
    clients: Arc<Mutex<HashMap<IpAddr, Instant>>>,
    thread: Option<JoinHandle<()>>,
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
        if let Some(t) = self.thread.take() {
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

fn token() -> Result<String, String> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|e| e.to_string())?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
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
/// `keep`: the token from last time, so saved links (phones, other PCs) keep working.
pub fn start(
    bind: IpAddr,
    port: u16,
    published: Arc<Mutex<Value>>,
    events: Arc<Events>,
    keep: Option<&str>,
) -> Result<Remote, String> {
    let ip = match bind.is_unspecified() {
        true => {
            local_ip().ok_or("no network connection: the phone remote needs Wi-Fi or Ethernet")?
        }
        false => bind.to_string(),
    };
    let server = Server::http((bind, port))
        .map_err(|e| format!("cannot listen on port {port} (another app may use it): {e}"))?;
    let tok = match keep {
        Some(t) if t.len() == 32 && t.bytes().all(|c| c.is_ascii_hexdigit()) => t.to_string(),
        _ => token()?,
    };
    let url = format!("http://{ip}:{port}/?t={tok}");
    let running = Arc::new(AtomicBool::new(true));
    let clients = Arc::new(Mutex::new(HashMap::new()));
    let thread = {
        let (running, clients) = (running.clone(), clients.clone());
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
    };
    Ok(Remote {
        qr_svg: qr(&url)?,
        url,
        running,
        clients,
        thread: Some(thread),
    })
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
    clients: &Mutex<HashMap<IpAddr, Instant>>,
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
        clients.lock().unwrap().insert(a.ip(), Instant::now());
    }
    match (req.method(), path.as_str()) {
        (Method::Get, "/api/state") => {
            let body = json!({
                "mixer": published.lock().unwrap().clone(),
                "media": platform::media(),
                "apps": platform::apps(),
            });
            reply(req, 200, body.to_string(), "application/json")
        }
        (Method::Post, "/api/action") => {
            let mut body = String::new();
            if req
                .as_reader()
                .take(MAX_BODY)
                .read_to_string(&mut body)
                .is_err()
            {
                return error(req, 400, "unreadable body");
            }
            let Ok(action) = serde_json::from_str::<Value>(&body) else {
                return error(req, 400, "body must be JSON");
            };
            match platform::act(&action) {
                Some(Err(msg)) => error(req, 422, &msg),
                Some(Ok(())) => reply(req, 204, String::new(), "text/plain"),
                None => {
                    events.push(json!({ "kind": "remote", "action": action }));
                    reply(req, 204, String::new(), "text/plain")
                }
            }
        }
        _ => error(req, 404, "not found"),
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
    pub fn act(a: &Value) -> Option<Result<(), String>> {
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
    pub fn act(a: &Value) -> Option<Result<(), String>> {
        matches!(a["type"].as_str()?, "media" | "app_volume" | "app_mute")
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
        )
        .unwrap();
        let tok = r.url.split("t=").nth(1).unwrap().to_string();
        assert_eq!(tok, "ab".repeat(16), "a saved token is kept");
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
}
