// SPDX-License-Identifier: GPL-2.0-or-later
//! Minimal native OpenWrt `usteer` UDP peer client/announcer (port 16720).
//! Speaks `libubox` binary `blob_attr` TLV matching openwrt/usteer remote.h / remote.c.
//! Zero ubus/libubox/unsafe code required.
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

pub const PORT: u16 = 16720;

// Top-level APMSG_* attribute IDs (openwrt/usteer/remote.h)
const APMSG_ID: u8 = 0;
const APMSG_SEQ: u8 = 1;
const APMSG_NODES: u8 = 2;

// APMSG_NODE_* attribute IDs
const NODE_NAME: u8 = 0;
const NODE_FREQ: u8 = 1;
const NODE_N_ASSOC: u8 = 2;
const NODE_STATIONS: u8 = 3;
const NODE_NOISE: u8 = 4;
const NODE_LOAD: u8 = 5;
const NODE_SSID: u8 = 6;
const NODE_MAX_ASSOC: u8 = 7;
const NODE_BSSID: u8 = 10;
const NODE_CHANNEL: u8 = 11;
const NODE_OP_CLASS: u8 = 12;

// APMSG_STA_* attribute IDs
const STA_ADDR: u8 = 0;
const STA_SIGNAL: u8 = 1;
const STA_TIMEOUT: u8 = 2;
const STA_SEEN: u8 = 3;
const STA_CONNECTED: u8 = 4;
const STA_LAST_CONNECTED: u8 = 5;

const BLOB_ID_MASK: u32 = 0x7f00_0000;
const BLOB_LEN_MASK: u32 = 0x00ff_ffff;
const MAX_PEERS: usize = 16;

pub struct LocalSta {
    pub mac: [u8; 6],
    pub signal: i32,
}

pub struct LocalNode {
    pub name: String,
    pub ssid: String,
    pub bssid: [u8; 6],
    pub freq: u32,
    pub channel: u32,
    pub op_class: u32,
    pub max_assoc: u32,
    pub stas: Vec<LocalSta>,
}

#[derive(Clone)]
pub struct PeerNode {
    pub name: String,
    pub ssid: String,
    pub bssid: [u8; 6],
    pub freq: i32,
    pub channel: i32,
    pub n_assoc: i32,
    pub load: i32,
    pub seen: Instant,
}

pub struct Usteer {
    id: u32,
    seq: u32,
    sock: Option<UdpSocket>,
    last_send: Instant,
    pub peers: Vec<PeerNode>,
}

impl Usteer {
    pub fn new(mac: [u8; 6]) -> Self {
        let id = if mac == [0; 6] {
            0
        } else {
            u32::from_be_bytes([mac[2], mac[3], mac[4], mac[5]]) ^ 0x5553_5452
        };
        Self {
            id,
            seq: 0,
            sock: None,
            last_send: Instant::now() - Duration::from_secs(30),
            peers: Vec::new(),
        }
    }

    pub fn stop(&mut self) {
        self.sock = None;
        self.peers.clear();
    }

    fn ensure_sock(&mut self) -> Option<&UdpSocket> {
        if self.sock.is_none() {
            let s = UdpSocket::bind(("0.0.0.0", PORT)).ok()?;
            let _ = s.set_broadcast(true);
            let _ = s.set_nonblocking(true);
            self.sock = Some(s);
        }
        self.sock.as_ref()
    }

    pub fn step(
        &mut self,
        bcast: Ipv4Addr,
        nodes: &[LocalNode],
        send_every: Duration,
        peer_ttl: Duration,
        ssid_filter: &str,
    ) {
        if self.id == 0
            && let Some(n) = nodes.first()
        {
            let m = n.bssid;
            self.id = u32::from_be_bytes([m[2], m[3], m[4], m[5]]) ^ 0x5553_5452;
        }
        if self.ensure_sock().is_none() {
            return;
        }
        // 1. Drain incoming packets from peer OpenWrt usteerd nodes
        let mut buf = [0u8; 4096];
        let my_id = self.id;
        if let Some(s) = self.sock.as_ref() {
            for _ in 0..16 {
                match s.recv_from(&mut buf) {
                    Ok((n, _)) => Self::handle_into(&mut self.peers, my_id, ssid_filter, &buf[..n]),
                    Err(_) => break,
                }
            }
        }
        // 2. Expire stale peers
        self.peers.retain(|p| p.seen.elapsed() < peer_ttl);
        // 3. Periodically broadcast our local AP nodes + stations
        if !nodes.is_empty() && self.last_send.elapsed() >= send_every {
            self.last_send = Instant::now();
            self.seq = self.seq.wrapping_add(1);
            let pkt = encode_apmsg(self.id, self.seq, nodes);
            if let Some(s) = self.sock.as_ref() {
                let _ = s.send_to(&pkt, SocketAddr::from((bcast, PORT)));
                if bcast != Ipv4Addr::BROADCAST {
                    let _ = s.send_to(&pkt, SocketAddr::from((Ipv4Addr::BROADCAST, PORT)));
                }
            }
        }
    }

    fn handle_into(peers: &mut Vec<PeerNode>, my_id: u32, ssid_filter: &str, data: &[u8]) {
        let Some((root_id, root_body)) = parse_attr(data).map(|(i, b, _)| (i, b)) else {
            return;
        };
        if root_id != 0 {
            return;
        }
        let mut host_id = 0u32;
        let mut nodes_buf: &[u8] = &[];
        for (id, body) in iter_attrs(root_body) {
            match id {
                APMSG_ID if body.len() >= 4 => host_id = be_u32(body),
                APMSG_NODES => nodes_buf = body,
                _ => {}
            }
        }
        if host_id == 0 || host_id == my_id {
            return;
        }
        for (_, node_body) in iter_attrs(nodes_buf) {
            let mut p = PeerNode {
                name: String::new(),
                ssid: String::new(),
                bssid: [0; 6],
                freq: 0,
                channel: 0,
                n_assoc: 0,
                load: 0,
                seen: Instant::now(),
            };
            for (nid, nb) in iter_attrs(node_body) {
                match nid {
                    NODE_NAME => p.name = cstr(nb),
                    NODE_SSID => p.ssid = cstr(nb),
                    NODE_BSSID if nb.len() >= 6 => p.bssid.copy_from_slice(&nb[..6]),
                    NODE_FREQ if nb.len() >= 4 => p.freq = be_i32(nb),
                    NODE_CHANNEL if nb.len() >= 4 => p.channel = be_i32(nb),
                    NODE_N_ASSOC if nb.len() >= 4 => p.n_assoc = be_i32(nb),
                    NODE_LOAD if nb.len() >= 4 => p.load = be_i32(nb),
                    _ => {}
                }
            }
            if p.bssid == [0; 6] || (!ssid_filter.is_empty() && p.ssid != ssid_filter) {
                continue;
            }
            if let Some(ex) = peers.iter_mut().find(|x| x.bssid == p.bssid) {
                *ex = p;
            } else if peers.len() < MAX_PEERS {
                peers.push(p);
            }
        }
    }
}

pub fn op_class(ch: u32) -> u32 {
    match ch {
        1..=13 => 81,
        14 => 82,
        36..=48 => 115,
        52..=64 => 118,
        100..=144 => 121,
        149..=161 => 124,
        165 => 125,
        _ => 81,
    }
}

pub fn freq_mhz(ch: u32) -> u32 {
    if ch > 14 {
        5000 + ch * 5
    } else if ch == 14 {
        2484
    } else {
        2407 + ch * 5
    }
}

// --- libubox blob_attr encoder/decoder -------------------------------------------------------

fn pad4(len: usize) -> usize {
    (len + 3) & !3
}

fn push_attr(out: &mut Vec<u8>, id: u8, payload: &[u8]) {
    let raw = 4 + payload.len();
    let hdr = ((id as u32) << 24) | (raw as u32 & BLOB_LEN_MASK);
    out.extend_from_slice(&hdr.to_be_bytes());
    out.extend_from_slice(payload);
    let pad = pad4(raw) - raw;
    out.resize(out.len() + pad, 0);
}

fn push_u32(out: &mut Vec<u8>, id: u8, v: u32) {
    push_attr(out, id, &v.to_be_bytes());
}

fn push_i32(out: &mut Vec<u8>, id: u8, v: i32) {
    push_attr(out, id, &v.to_be_bytes());
}

fn push_str(out: &mut Vec<u8>, id: u8, s: &str) {
    let mut b = Vec::with_capacity(s.len() + 1);
    b.extend_from_slice(s.as_bytes());
    b.push(0);
    push_attr(out, id, &b);
}

fn encode_apmsg(id: u32, seq: u32, nodes: &[LocalNode]) -> Vec<u8> {
    let mut root_body = Vec::with_capacity(256);
    push_u32(&mut root_body, APMSG_ID, id);
    push_u32(&mut root_body, APMSG_SEQ, seq);

    let mut nodes_body = Vec::with_capacity(256);
    for n in nodes {
        let mut nb = Vec::with_capacity(128);
        push_str(&mut nb, NODE_NAME, &n.name);
        push_str(&mut nb, NODE_SSID, &n.ssid);
        push_u32(&mut nb, NODE_FREQ, n.freq);
        push_i32(&mut nb, NODE_NOISE, -95);
        push_u32(&mut nb, NODE_LOAD, 0);
        push_u32(&mut nb, NODE_N_ASSOC, n.stas.len() as u32);
        push_u32(&mut nb, NODE_MAX_ASSOC, n.max_assoc);
        push_u32(&mut nb, NODE_OP_CLASS, n.op_class);
        push_u32(&mut nb, NODE_CHANNEL, n.channel);
        push_attr(&mut nb, NODE_BSSID, &n.bssid);

        let mut stas_body = Vec::new();
        for s in &n.stas {
            let mut sb = Vec::with_capacity(64);
            push_attr(&mut sb, STA_ADDR, &s.mac);
            push_attr(&mut sb, STA_CONNECTED, &[1]);
            push_i32(&mut sb, STA_SIGNAL, s.signal);
            push_u32(&mut sb, STA_SEEN, 0);
            push_u32(&mut sb, STA_LAST_CONNECTED, 0);
            push_u32(&mut sb, STA_TIMEOUT, 60_000);
            push_attr(&mut stas_body, 0, &sb);
        }
        push_attr(&mut nb, NODE_STATIONS, &stas_body);
        push_attr(&mut nodes_body, 0, &nb);
    }
    push_attr(&mut root_body, APMSG_NODES, &nodes_body);

    let mut pkt = Vec::with_capacity(4 + root_body.len());
    push_attr(&mut pkt, 0, &root_body);
    pkt
}

fn be_u32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

fn be_i32(b: &[u8]) -> i32 {
    i32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

fn parse_attr(buf: &[u8]) -> Option<(u8, &[u8], usize)> {
    if buf.len() < 4 {
        return None;
    }
    let hdr = be_u32(buf);
    if hdr & 0x8000_0000 != 0 {
        return None; // extended blobmsg not expected in remote APMSG
    }
    let id = ((hdr & BLOB_ID_MASK) >> 24) as u8;
    let raw = (hdr & BLOB_LEN_MASK) as usize;
    if raw < 4 || raw > buf.len() {
        return None;
    }
    let next = pad4(raw).min(buf.len());
    Some((id, &buf[4..raw], next))
}

fn iter_attrs(mut buf: &[u8]) -> impl Iterator<Item = (u8, &[u8])> {
    std::iter::from_fn(move || {
        let (id, body, next) = parse_attr(buf)?;
        buf = &buf[next..];
        Some((id, body))
    })
}

fn cstr(b: &[u8]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).into_owned()
}
