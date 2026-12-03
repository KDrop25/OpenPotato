//! VBAN audio packets, implemented from the public VBAN specification (revision 13, checked
//! 2026-12): 28-byte header ("VBAN", SR index + sub-protocol, samples-1, channels-1, format, 16-byte name,
//! u32 frame counter) followed by little-endian interleaved samples.
//! Clean-room: no VB-Audio code or binaries were consulted.
use std::{
    io,
    net::{SocketAddr, UdpSocket},
};

pub const PORT: u16 = 6980;
pub const HEADER_LEN: usize = 28;
pub const MAX_FRAMES: usize = 256;
/// Spec: "VBAN DATA MAX SIZE = 1436 BYTES" per packet (fits a 1500-byte MTU).
pub const MAX_DATA: usize = 1436;
const MAGIC: &[u8; 4] = b"VBAN";
const SUB_MASK: u8 = 0xE0; // bits 5-7 of format_SR
const SUB_AUDIO: u8 = 0x00;
const FMT_FLOAT32: u8 = 4;
const SR_TABLE: [u32; 21] = [
    6000, 12000, 24000, 48000, 96000, 192000, 384000, 8000, 16000, 32000, 64000, 128000, 256000,
    512000, 11025, 22050, 44100, 88200, 176400, 352800, 705600,
];

#[derive(Debug, Clone, PartialEq)]
pub struct Packet {
    pub sample_rate: u32,
    pub channels: usize,
    pub name: String,
    pub counter: u32,
    /// Interleaved, frame-major: [f0c0, f0c1, f1c0, ...].
    pub samples: Vec<f32>,
}

/// Most frames of `channels` float32 samples that fit in one packet.
pub fn max_frames(channels: usize) -> usize {
    (MAX_DATA / (channels.max(1) * 4)).min(MAX_FRAMES)
}

fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
}

pub fn encode(p: &Packet) -> io::Result<Vec<u8>> {
    let ch = p.channels;
    if ch == 0 || ch > 256 || p.samples.is_empty() || !p.samples.len().is_multiple_of(ch) {
        return Err(bad("bad sample layout"));
    }
    let frames = p.samples.len() / ch;
    if frames > max_frames(ch) {
        return Err(bad("packet exceeds the 1436-byte data limit"));
    }
    let sr_idx = SR_TABLE
        .iter()
        .position(|&r| r == p.sample_rate)
        .ok_or_else(|| bad("unsupported sample rate"))?;
    if p.name.len() > 16 {
        return Err(bad("stream name longer than 16 bytes"));
    }
    let mut out = Vec::with_capacity(HEADER_LEN + p.samples.len() * 4);
    out.extend_from_slice(MAGIC);
    out.push(sr_idx as u8 | (SUB_AUDIO << 5));
    out.push((frames - 1) as u8);
    out.push((ch - 1) as u8);
    out.push(FMT_FLOAT32); // bit 3 = 0, codec bits 4-7 = 0 (PCM)
    let mut name = [0u8; 16];
    name[..p.name.len()].copy_from_slice(p.name.as_bytes());
    out.extend_from_slice(&name);
    out.extend_from_slice(&p.counter.to_le_bytes());
    for s in &p.samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    Ok(out)
}

pub fn decode(buf: &[u8]) -> io::Result<Packet> {
    if buf.len() < HEADER_LEN || &buf[..4] != MAGIC {
        return Err(bad("not a VBAN packet"));
    }
    if buf[4] & SUB_MASK != SUB_AUDIO {
        return Err(bad("not an audio sub-protocol packet"));
    }
    let sample_rate = *SR_TABLE
        .get((buf[4] & 0x1f) as usize)
        .ok_or_else(|| bad("bad sample-rate index"))?;
    let frames = buf[5] as usize + 1;
    let channels = buf[6] as usize + 1;
    // Whole byte: data type float32, bit 3 zero, codec PCM (bits 4-7 zero).
    if buf[7] != FMT_FLOAT32 {
        return Err(bad("only PCM float32 is supported"));
    }
    let name_bytes = &buf[8..24];
    let name_len = name_bytes.iter().position(|&b| b == 0).unwrap_or(16);
    let name = String::from_utf8_lossy(&name_bytes[..name_len]).into_owned();
    let counter = u32::from_le_bytes(buf[24..28].try_into().unwrap());
    let payload = &buf[HEADER_LEN..];
    if payload.len() != frames * channels * 4 {
        return Err(bad("payload size does not match header"));
    }
    let samples = payload
        .chunks_exact(4)
        .map(|c| f32::from_le_bytes(c.try_into().unwrap()))
        .collect();
    Ok(Packet {
        sample_rate,
        channels,
        name,
        counter,
        samples,
    })
}

pub fn send(sock: &UdpSocket, to: SocketAddr, p: &Packet) -> io::Result<()> {
    sock.send_to(&encode(p)?, to)?;
    Ok(())
}

pub fn recv(sock: &UdpSocket) -> io::Result<(Packet, SocketAddr)> {
    let mut buf = vec![0u8; 65536];
    let (n, from) = sock.recv_from(&mut buf)?;
    Ok((decode(&buf[..n])?, from))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Packet {
        Packet {
            sample_rate: 48000,
            channels: 2,
            name: "Stream1".into(),
            counter: 7,
            samples: vec![0.25, -0.5, 0.75, -1.0],
        }
    }

    #[test]
    fn encode_decode_roundtrip() {
        let p = sample();
        let bytes = encode(&p).unwrap();
        assert_eq!(&bytes[..4], b"VBAN");
        assert_eq!(bytes[4], 3); // 48 kHz is index 3, sub-protocol 0
        assert_eq!(bytes[5], 1); // 2 frames - 1
        assert_eq!(bytes[6], 1); // 2 channels - 1
        assert_eq!(decode(&bytes).unwrap(), p);
    }

    #[test]
    fn rejects_bad_rate_and_truncated_payload() {
        let mut p = sample();
        p.sample_rate = 12345;
        assert!(encode(&p).is_err());
        let bytes = encode(&sample()).unwrap();
        assert!(decode(&bytes[..bytes.len() - 1]).is_err());
    }

    #[test]
    fn rejects_packet_over_data_limit() {
        assert_eq!(max_frames(1), 256);
        assert_eq!(max_frames(2), 179);
        let mut p = sample();
        p.samples = vec![0.0; 2 * 180];
        assert!(encode(&p).is_err());
        p.samples = vec![0.0; 2 * 179];
        assert!(encode(&p).unwrap().len() <= HEADER_LEN + MAX_DATA);
    }

    #[test]
    fn rejects_non_pcm_codec() {
        let mut bytes = encode(&sample()).unwrap();
        bytes[7] |= 0x10; // VBAN_CODEC_VBCA
        assert!(decode(&bytes).is_err());
    }

    #[test]
    fn loopback_udp() {
        let rx = UdpSocket::bind("127.0.0.1:0").unwrap();
        let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = rx.local_addr().unwrap();
        send(&tx, addr, &sample()).unwrap();
        let (got, _) = recv(&rx).unwrap();
        assert_eq!(got, sample());
    }
}
