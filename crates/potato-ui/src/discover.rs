//! Find other OpenPotato PCs on the LAN: a broadcast question on UDP 6990, answered by every
//! discoverable OpenPotato with its name and VBAN port. Also lists this PC's network adapters.
use serde::{Deserialize, Serialize};
use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

pub const PORT: u16 = 6990;
const ASK: &[u8] = b"OPENPOTATO?1";

#[derive(Serialize, Clone, Debug)]
pub struct Adapter {
    pub name: String,
    pub ip: String,
    #[serde(skip)]
    broadcast: Option<Ipv4Addr>,
}

/// IPv4 adapters that are up, loopback excluded.
pub fn adapters() -> Vec<Adapter> {
    if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter(|i| !i.is_loopback())
        .filter_map(|i| match i.addr {
            if_addrs::IfAddr::V4(v4) => Some(Adapter {
                name: i.name,
                ip: v4.ip.to_string(),
                broadcast: v4.broadcast,
            }),
            _ => None,
        })
        .collect()
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Peer {
    pub app: String,
    pub name: String,
    #[serde(default)]
    pub ip: String,
    pub vban_port: u16,
    pub version: String,
}

pub fn host_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "OpenPotato PC".into())
}

fn me() -> Peer {
    Peer {
        app: "OpenPotato".into(),
        name: host_name(),
        ip: String::new(),
        vban_port: potato_vban::PORT,
        version: env!("CARGO_PKG_VERSION").into(),
    }
}

/// Answer discovery questions while `on` is set (the user's "discoverable" switch).
pub fn respond(bind: IpAddr, port: u16, on: Arc<AtomicBool>) -> std::io::Result<()> {
    let sock = UdpSocket::bind((bind, port))?;
    let answer = serde_json::to_vec(&me()).unwrap();
    thread::Builder::new()
        .name("potato-discover".into())
        .spawn(move || {
            let mut buf = [0u8; 64];
            loop {
                if let Ok((n, from)) = sock.recv_from(&mut buf) {
                    if on.load(Ordering::Relaxed) && &buf[..n] == ASK {
                        let _ = sock.send_to(&answer, from);
                    }
                }
            }
        })?;
    Ok(())
}

/// Ask every adapter's broadcast address (only `bind`'s, if set) and collect answers.
pub fn scan(bind: IpAddr, dur: Duration) -> std::io::Result<Vec<Peer>> {
    let mine: Vec<Adapter> = adapters();
    let targets: Vec<SocketAddr> = mine
        .iter()
        .filter(|a| bind.is_unspecified() || a.ip == bind.to_string())
        .filter_map(|a| a.broadcast)
        .chain([Ipv4Addr::BROADCAST])
        .map(|b| SocketAddr::from((b, PORT)))
        .collect();
    let own: Vec<String> = mine.into_iter().map(|a| a.ip).collect();
    Ok(ask(bind, &targets, dur)?
        .into_iter()
        .filter(|p| !own.contains(&p.ip))
        .collect())
}

fn ask(bind: IpAddr, targets: &[SocketAddr], dur: Duration) -> std::io::Result<Vec<Peer>> {
    let sock = UdpSocket::bind((bind, 0))?;
    sock.set_broadcast(true)?;
    sock.set_read_timeout(Some(Duration::from_millis(100)))?;
    for t in targets {
        let _ = sock.send_to(ASK, t); // an adapter without a route just fails; try the rest
    }
    let mut peers: Vec<Peer> = Vec::new();
    let mut buf = [0u8; 1024];
    let t0 = Instant::now();
    while t0.elapsed() < dur {
        let Ok((n, from)) = sock.recv_from(&mut buf) else {
            continue;
        };
        let Ok(mut p) = serde_json::from_slice::<Peer>(&buf[..n]) else {
            continue;
        };
        if p.app != "OpenPotato" {
            continue;
        }
        p.ip = from.ip().to_string();
        p.name.truncate(64);
        if !peers.iter().any(|q| q.ip == p.ip) {
            peers.push(p);
        }
    }
    Ok(peers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_only_when_discoverable() {
        let on = Arc::new(AtomicBool::new(true));
        let port = 16990;
        respond(IpAddr::from([127, 0, 0, 1]), port, on.clone()).unwrap(); // loopback: no firewall prompt
        let target = [SocketAddr::from(([127, 0, 0, 1], port))];
        let found = ask(
            IpAddr::from([127, 0, 0, 1]),
            &target,
            Duration::from_millis(300),
        )
        .unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(
            (found[0].ip.as_str(), found[0].vban_port),
            ("127.0.0.1", potato_vban::PORT)
        );
        on.store(false, Ordering::Relaxed);
        assert!(ask(
            IpAddr::from([127, 0, 0, 1]),
            &target,
            Duration::from_millis(300)
        )
        .unwrap()
        .is_empty());
        assert!(!adapters().is_empty(), "this PC has a network adapter");
    }
}
