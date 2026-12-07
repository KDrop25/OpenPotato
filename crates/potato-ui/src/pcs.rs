//! Control other PCs: proxy calls to another OpenPotato's phone-remote API (see `remote.rs`),
//! so the webview never talks to the network itself. The target comes from the link that PC
//! shows under Phone remote (`http://ip:port/?t=token`); everything it returns is untrusted.
use serde_json::Value;
use std::{
    io::{Read, Write},
    net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs},
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(3);
const MAX_RESPONSE: usize = 1024 * 1024;

#[derive(Debug, PartialEq)]
pub struct Target {
    pub host: String,
    pub port: u16,
    pub token: String,
}

/// Home/office LAN, link-local, Tailscale (CGNAT 100.64/10) or this PC. Nothing on the internet.
fn allowed_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let [a, b, ..] = v.octets();
            v.is_private() || v.is_loopback() || v.is_link_local() || (a == 100 && b & 0xc0 == 64)
        }
        IpAddr::V6(v) => v.is_loopback() || v.segments()[0] & 0xfe00 == 0xfc00, // unique local
    }
}

/// Parse and check a remote link. Names must be .local (LAN) or .ts.net (Tailscale);
/// their addresses are checked again when connecting.
pub fn parse(url: &str) -> Result<Target, String> {
    let bad = |why: &str| Err(format!("not an OpenPotato remote link: {why}"));
    let Some(rest) = url.trim().strip_prefix("http://") else {
        return bad("it must start with http://");
    };
    let (auth, query) = rest.split_at(rest.find(['/', '?']).unwrap_or(rest.len()));
    let Some(token) = query
        .trim_start_matches(['/', '?'])
        .split('&')
        .find_map(|kv| kv.strip_prefix("t="))
    else {
        return bad("the ?t= code is missing");
    };
    if token.is_empty() || token.len() > 128 || !token.bytes().all(|c| c.is_ascii_alphanumeric()) {
        return bad("the ?t= code is damaged");
    }
    // ponytail: IPv4 and names only; IPv6 literals are rejected (Tailscale and LANs use IPv4).
    let (host, port) = match auth.split_once(':') {
        Some((h, p)) => match p.parse::<u16>() {
            Ok(p) => (h, p),
            Err(_) => return bad("the port is not a number"),
        },
        None => (auth, 8686),
    };
    let host = host.to_ascii_lowercase();
    let ok = match host.parse::<IpAddr>() {
        Ok(ip) => allowed_ip(ip),
        Err(_) => {
            (host.ends_with(".local") || host.ends_with(".ts.net"))
                && host
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'.' || c == b'-')
        }
    };
    if !ok || port == 0 {
        return bad("only PCs on your own network or Tailscale can be controlled");
    }
    Ok(Target {
        host,
        port,
        token: token.into(),
    })
}

fn connect(t: &Target) -> Result<TcpStream, String> {
    let addrs: Vec<SocketAddr> = (t.host.as_str(), t.port)
        .to_socket_addrs()
        .map_err(|_| format!("{} not found on the network", t.host))?
        .filter(|a| allowed_ip(a.ip()))
        .collect();
    let mut last = format!("{} is not on your network", t.host);
    for a in addrs {
        match TcpStream::connect_timeout(&a, TIMEOUT) {
            Ok(s) => return Ok(s),
            Err(e) => last = format!("offline or blocked by its firewall ({e})"),
        }
    }
    Err(last)
}

/// GET /api/state, or POST /api/action with `action`. Returns the JSON reply (Null if empty).
pub fn call(url: &str, action: Option<&Value>) -> Result<Value, String> {
    let t = parse(url)?;
    let mut s = connect(&t)?;
    s.set_read_timeout(Some(TIMEOUT))
        .map_err(|e| e.to_string())?;
    s.set_write_timeout(Some(TIMEOUT))
        .map_err(|e| e.to_string())?;
    let (method, path, body) = match action {
        Some(a) => ("POST", "/api/action", a.to_string()),
        None => ("GET", "/api/state", String::new()),
    };
    write!(
        s,
        "{method} {path} HTTP/1.1\r\nHost: {}:{}\r\nX-Token: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        t.host,
        t.port,
        t.token,
        body.len()
    )
    .map_err(|e| e.to_string())?;

    let (start, mut out, mut buf) = (Instant::now(), Vec::new(), [0u8; 16 * 1024]);
    loop {
        let n = s.read(&mut buf).map_err(|_| "that PC stopped answering")?;
        if n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n]);
        if out.len() > MAX_RESPONSE {
            return Err("that PC sent too much data".into());
        }
        if start.elapsed() > TIMEOUT {
            return Err("that PC answers too slowly".into());
        }
    }
    let text = String::from_utf8_lossy(&out);
    let (head, body) = text
        .split_once("\r\n\r\n")
        .ok_or("not an OpenPotato reply")?;
    let code: u16 = head
        .get(9..12)
        .and_then(|c| c.parse().ok())
        .filter(|_| head.starts_with("HTTP/1."))
        .ok_or("not an OpenPotato reply")?;
    if head
        .lines()
        .any(|l| l.to_ascii_lowercase().starts_with("transfer-encoding:"))
    {
        return Err("not an OpenPotato reply".into());
    }
    let json = || serde_json::from_str::<Value>(body).map_err(|_| "not an OpenPotato reply");
    match code {
        200 => Ok(json()?),
        204 => Ok(Value::Null),
        401 => Err("wrong code: copy the link again from that PC's Phone remote".into()),
        _ => Err(json()
            .ok()
            .and_then(|v| v["error"].as_str().map(|e| e.chars().take(200).collect()))
            .unwrap_or_else(|| format!("that PC answered {code}"))),
    }
}

/// The UI's only way to reach another PC. Blocking network I/O, so off the main thread.
#[tauri::command(async)]
pub fn pc_call(url: String, action: Option<Value>) -> Result<Value, String> {
    call(&url, action.as_ref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote;
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    #[test]
    fn only_lan_and_tailscale_targets() {
        let t = parse("http://192.168.1.20:8686/?t=abc123").unwrap();
        assert_eq!(
            t,
            Target {
                host: "192.168.1.20".into(),
                port: 8686,
                token: "abc123".into()
            }
        );
        assert_eq!(parse("http://10.0.0.5/?t=x").unwrap().port, 8686);
        for ok in [
            "http://172.16.0.1:9000/?t=a",
            "http://100.101.102.103:8686/?t=a",
            "http://my-pc.local:8686/?t=a",
            "http://my-pc.tail1234.ts.net:8686/?t=a",
            "http://127.0.0.1:1234/?t=a",
            "http://192.168.1.2:8686?t=a",
        ] {
            assert!(parse(ok).is_ok(), "{ok}");
        }
        for bad in [
            "https://192.168.1.2:8686/?t=a",
            "http://8.8.8.8:8686/?t=a",
            "http://100.128.0.1:8686/?t=a",
            "http://172.32.0.1/?t=a",
            "http://example.com/?t=a",
            "http://evil.com#.local/?t=a",
            "http://192.168.1.2:8686/",
            "http://192.168.1.2:8686/?t=a%0d%0aX:1",
            "http://192.168.1.2:0/?t=a",
            "http://[fd00::1]:8686/?t=a",
            "http://192.168.1.2:x/?t=a",
            "http://user@192.168.1.2/?t=a",
            "file:///etc/passwd",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn proxies_state_and_actions() {
        let events = Arc::new(remote::Events::default());
        let published = Arc::new(Mutex::new(json!({ "running": true, "strips": [] })));
        let port = 18687; // loopback test server, like remote.rs's test
        let r = remote::start([127, 0, 0, 1].into(), port, published, events.clone(), None, None, None)
            .unwrap();
        let url = r.url.clone();

        assert_eq!(call(&url, None).unwrap()["mixer"]["running"], true);
        let a = json!({ "type": "bus_mute", "i": 1, "on": true });
        assert_eq!(call(&url, Some(&a)).unwrap(), Value::Null);
        assert_eq!(events.drain(), [json!({ "kind": "remote", "action": a })]);

        let wrong = format!("http://127.0.0.1:{port}/?t={}", "0".repeat(32));
        assert!(call(&wrong, None).unwrap_err().contains("wrong code"));
        drop(r);
        assert!(call(&url, None).is_err(), "offline PC");
    }

    #[test]
    fn rejects_oversized_replies() {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let port = server.server_addr().to_ip().unwrap().port();
        std::thread::spawn(move || {
            if let Ok(req) = server.recv() {
                let big = format!("\"{}\"", "x".repeat(MAX_RESPONSE + 10));
                let _ = req.respond(tiny_http::Response::from_string(big));
            }
        });
        let err = call(&format!("http://127.0.0.1:{port}/?t=a"), None).unwrap_err();
        assert!(err.contains("too much"), "{err}");
    }
}
