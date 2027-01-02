// SPDX-License-Identifier: GPL-2.0-or-later
//! Minimal native OpenWrt `usteer` UDP peer client/announcer (port 16720).
//! Speaks `libubox` binary `blob_attr` / `blobmsg` TLV matching openwrt/usteer remote.h / remote.c.
//! Zero ubus/libubox/unsafe code required.
use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

pub const PORT: u16 = 16720;
const STA_TIMEOUT_MS: u32 = 15_000;
const MAX_TRACKED_STAS: usize = 64;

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
const NODE_RRM_NR: u8 = 8;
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

const BLOB_ATTR_EXTENDED: u32 = 0x8000_0000;
const BLOB_ID_MASK: u32 = 0x7f00_0000;
const BLOB_LEN_MASK: u32 = 0x00ff_ffff;
const BLOBMSG_TYPE_ARRAY: u8 = 1;
const BLOBMSG_TYPE_STRING: u8 = 3;
const MAX_PEERS: usize = 16;

pub struct LocalSta {
    pub mac: [u8; 6],
    pub signal: i32,
    pub connected: bool,
    pub seen_ms: u32,
    pub last_connected_ms: u32,
    pub timeout_ms: u32,
}

pub struct LocalNode {
    pub name: String,
    pub ssid: String,
    pub bssid: [u8; 6],
    pub freq: u32,
    pub channel: u32,
    pub op_class: u32,
    pub max_assoc: u32,
    pub nr_hex: String,
    pub stas: Vec<LocalSta>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerNode {
    pub name: String,
    pub ssid: String,
    pub bssid: [u8; 6],
    pub freq: i32,
    pub channel: i32,
    pub n_assoc: i32,
    pub load: i32,
    pub nr_hex: String,
    pub seen: Instant,
}

struct StaTrack {
    signal: i32,
    connected: bool,
    last_seen: Instant,
    last_connected: Instant,
}

pub struct Usteer {
    id: u32,
    seq: u32,
    sock: Option<UdpSocket>,
    last_send: Instant,
    tx_buf: Vec<u8>,
    tracked: HashMap<(String, [u8; 6]), StaTrack>,
    nr_synced: HashMap<(String, [u8; 6]), String>,
    last_btm: HashMap<[u8; 6], Instant>,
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
            tx_buf: Vec::with_capacity(512),
            tracked: HashMap::new(),
            nr_synced: HashMap::new(),
            last_btm: HashMap::new(),
            peers: Vec::new(),
        }
    }

    pub fn send_due(&self, send_every: Duration) -> bool {
        self.last_send.elapsed() >= send_every
    }

    pub fn stop(&mut self) {
        self.sock = None;
        self.peers.clear();
        self.tracked.clear();
        self.nr_synced.clear();
        self.last_btm.clear();
    }

    /// Generate conservative 802.11v `BSS_TM_REQ` hostapd commands for connected clients whose
    /// signal is at or below `roam_trig_dbm` (disabled when `roam_trig_dbm >= 0`).
    /// Uses `disassoc_imminent=0` so clients roam smoothly with zero forced drops.
    pub fn btm_commands(
        &mut self,
        node: &LocalNode,
        all_local: &[LocalNode],
        roam_trig_dbm: i32,
        max_assoc: i32,
        max_nr: usize,
        now: Instant,
    ) -> Vec<(String, String)> {
        if roam_trig_dbm >= 0 || node.ssid.is_empty() {
            return Vec::new();
        }
        const COOLDOWN: Duration = Duration::from_secs(30);
        self.last_btm
            .retain(|_, t| now.saturating_duration_since(*t) < Duration::from_secs(300));
        // Collect same-SSID candidate neighbors (remote peers + other local band), ranked by load.
        let mut cands: Vec<(i32, i32, String)> = Vec::new();
        for other in all_local {
            if other.bssid != node.bssid
                && other.ssid == node.ssid
                && let Some(nb) = nr_to_btm_neighbor(&other.nr_hex)
            {
                let band_bias = if other.freq >= 5000 { 0 } else { 10 };
                cands.push((other.stas.iter().filter(|s| s.connected).count() as i32, band_bias, nb));
            }
        }
        for p in &self.peers {
            if p.bssid != node.bssid
                && p.ssid == node.ssid
                && (max_assoc <= 0 || p.n_assoc < max_assoc)
                && let Some(nb) = nr_to_btm_neighbor(&p.nr_hex)
            {
                let band_bias = if p.freq >= 5000 { 0 } else { 10 };
                cands.push((p.load.max(0) + p.n_assoc.max(0) * 5, band_bias, nb));
            }
        }
        if cands.is_empty() {
            return Vec::new();
        }
        cands.sort_by_key(|x| (x.0, x.1));
        cands.truncate(max_nr.clamp(1, 8));
        let nb_args: String = cands
            .iter()
            .map(|c| format!(" neighbor={}", c.2))
            .collect();
        let mut out = Vec::new();
        for sta in &node.stas {
            if !sta.connected || sta.signal > roam_trig_dbm {
                continue;
            }
            if self
                .last_btm
                .get(&sta.mac)
                .is_some_and(|t| now.saturating_duration_since(*t) < COOLDOWN)
            {
                continue;
            }
            self.last_btm.insert(sta.mac, now);
            let mac_s = mac_colon(&sta.mac);
            let cmd = format!("BSS_TM_REQ {mac_s} pref=1 abridged=1 disassoc_imminent=0 valid_int=20{nb_args}");
            let summary = format!(
                "usteer: BTM req {mac_s} ({} dBm) -> {} neighbor(s)",
                sta.signal,
                cands.len()
            );
            out.push((cmd, summary));
        }
        out
    }

    /// Update per-radio station tracking and return the full station list to announce,
    /// including recently-disconnected clients with `connected = false` so OpenWrt `usteer`
    /// clears ghost entries immediately instead of leaving them stuck as `connected: true`.
    pub fn track_stas(&mut self, node_name: &str, live: &[([u8; 6], i32)], now: Instant) -> Vec<LocalSta> {
        let mut live_macs = Vec::with_capacity(live.len());
        for &(mac, signal) in live {
            live_macs.push(mac);
            let key = (node_name.to_string(), mac);
            if let Some(st) = self.tracked.get_mut(&key) {
                st.signal = signal;
                st.connected = true;
                st.last_seen = now;
                st.last_connected = now;
            } else if self.tracked.len() < MAX_TRACKED_STAS {
                self.tracked.insert(
                    key,
                    StaTrack {
                        signal,
                        connected: true,
                        last_seen: now,
                        last_connected: now,
                    },
                );
            }
        }
        // Flip absent stations on this node to disconnected and drop expired ones.
        let mut expired = Vec::new();
        let mut out = Vec::new();
        for ((n, mac), st) in self.tracked.iter_mut() {
            if n != node_name {
                continue;
            }
            if !live_macs.contains(mac) {
                st.connected = false;
            }
            if st.connected {
                out.push(LocalSta {
                    mac: *mac,
                    signal: st.signal,
                    connected: true,
                    seen_ms: 0,
                    last_connected_ms: 0,
                    timeout_ms: STA_TIMEOUT_MS,
                });
            } else {
                let seen_ms = now.saturating_duration_since(st.last_seen).as_millis() as u32;
                if seen_ms >= STA_TIMEOUT_MS {
                    expired.push((n.clone(), *mac));
                } else {
                    let last_conn_ms = now
                        .saturating_duration_since(st.last_connected)
                        .as_millis() as u32;
                    out.push(LocalSta {
                        mac: *mac,
                        signal: st.signal,
                        connected: false,
                        seen_ms,
                        last_connected_ms: last_conn_ms,
                        timeout_ms: STA_TIMEOUT_MS.saturating_sub(seen_ms).max(1),
                    });
                }
            }
        }
        for k in expired {
            self.tracked.remove(&k);
        }
        out
    }

    /// Compute `SET_NEIGHBOR` / `REMOVE_NEIGHBOR` commands needed for `ifname`.
    /// Only returns deltas when a neighbor is added, changed, or removed.
    pub fn diff_neighbors(
        &mut self,
        ifname: &str,
        desired: &[( [u8; 6], String, String )], // (bssid, ssid, nr_hex)
    ) -> Vec<String> {
        let mut cmds = Vec::new();
        for (bssid, ssid, nr_hex) in desired {
            let key = (ifname.to_string(), *bssid);
            if self.nr_synced.get(&key) != Some(nr_hex) {
                let bssid_s = mac_colon(bssid);
                let ssid_hex = crate::svc::hexs(ssid);
                cmds.push(format!("SET_NEIGHBOR {bssid_s} ssid={ssid_hex} nr={nr_hex}"));
                self.nr_synced.insert(key, nr_hex.clone());
            }
        }
        let stale: Vec<(String, [u8; 6])> = self
            .nr_synced
            .keys()
            .filter(|(iface, bssid)| iface == ifname && !desired.iter().any(|d| d.0 == *bssid))
            .cloned()
            .collect();
        for k in stale {
            cmds.push(format!("REMOVE_NEIGHBOR {}", mac_colon(&k.1)));
            self.nr_synced.remove(&k);
        }
        cmds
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

    pub fn poll(&mut self, peer_ttl: Duration, ssid_filter: &str) {
        if self.ensure_sock().is_none() {
            return;
        }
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
        self.peers.retain(|p| p.seen.elapsed() < peer_ttl);
    }

    pub fn broadcast(&mut self, bcast: Ipv4Addr, nodes: &[LocalNode]) {
        if nodes.is_empty() {
            return;
        }
        if self.id == 0
            && let Some(n) = nodes.first()
        {
            let m = n.bssid;
            self.id = u32::from_be_bytes([m[2], m[3], m[4], m[5]]) ^ 0x5553_5452;
        }
        if self.ensure_sock().is_none() {
            return;
        }
        self.last_send = Instant::now();
        self.seq = self.seq.wrapping_add(1);
        encode_apmsg_into(&mut self.tx_buf, self.id, self.seq, nodes);
        if let Some(s) = self.sock.as_ref()
            && s.send_to(&self.tx_buf, SocketAddr::from((bcast, PORT)))
                .is_err()
            && bcast != Ipv4Addr::BROADCAST
        {
            let _ = s.send_to(&self.tx_buf, SocketAddr::from((Ipv4Addr::BROADCAST, PORT)));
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
                nr_hex: String::new(),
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
                    NODE_RRM_NR => p.nr_hex = parse_rrm_nr(nb),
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

pub fn mac_colon(m: &[u8; 6]) -> String {
    format!(
        "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
        m[0], m[1], m[2], m[3], m[4], m[5]
    )
}

/// Build an IEEE 802.11k Neighbor Report element (13 bytes, 26 lowercase hex chars)
/// matching hostapd's `SET_NEIGHBOR ... nr=<hex>` format and OpenWrt `usteer` `rrm_nr`.
pub fn build_nr_hex(bssid: [u8; 6], op_class: u32, channel: u32, five: bool) -> String {
    // BSSID Info (LE u32): reachability=3 (0x03), security=1 (0x04), QoS/RRM/HT/VHT bits
    let bssid_info: [u8; 4] = if five {
        [0xef, 0x38, 0x00, 0x00] // VHT + RRM + security + reachable
    } else {
        [0xef, 0x18, 0x00, 0x00] // HT + RRM + security + reachable
    };
    let phy_type: u8 = if five { 0x09 } else { 0x07 }; // 9=VHT, 7=HT
    let mut nr = Vec::with_capacity(13);
    nr.extend_from_slice(&bssid);
    nr.extend_from_slice(&bssid_info);
    nr.push(op_class as u8);
    nr.push(channel as u8);
    nr.push(phy_type);
    nr.iter().map(|b| format!("{b:02x}")).collect()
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

/// Convert a 13-byte (26-hex-char) 802.11k Neighbor Report element into hostapd's
/// `BSS_TM_REQ neighbor=<bssid>,<bssid_info>,<op_class>,<channel>,<phy_type>` format.
pub fn nr_to_btm_neighbor(nr_hex: &str) -> Option<String> {
    if nr_hex.len() < 26 {
        return None;
    }
    let mut b = [0u8; 13];
    for i in 0..13 {
        b[i] = u8::from_str_radix(&nr_hex[i * 2..i * 2 + 2], 16).ok()?;
    }
    let mac = mac_colon(&[b[0], b[1], b[2], b[3], b[4], b[5]]);
    let info = u32::from_le_bytes([b[6], b[7], b[8], b[9]]);
    Some(format!("{mac},0x{info:08x},{},{},{}", b[10], b[11], b[12]))
}

// --- libubox blob_attr / blobmsg encoder & decoder -------------------------------------------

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

fn push_blobmsg_attr(out: &mut Vec<u8>, msg_type: u8, payload: &[u8]) {
    // Unnamed blobmsg header: namelen (BE u16 = 0) + '\0' + pad byte = 4 zero bytes.
    let raw = 4 + 4 + payload.len();
    let hdr = BLOB_ATTR_EXTENDED | ((msg_type as u32) << 24) | (raw as u32 & BLOB_LEN_MASK);
    out.extend_from_slice(&hdr.to_be_bytes());
    out.extend_from_slice(&[0u8; 4]);
    out.extend_from_slice(payload);
    let pad = pad4(raw) - raw;
    out.resize(out.len() + pad, 0);
}

fn push_blobmsg_str(out: &mut Vec<u8>, s: &str) {
    let mut b = Vec::with_capacity(s.len() + 1);
    b.extend_from_slice(s.as_bytes());
    b.push(0);
    push_blobmsg_attr(out, BLOBMSG_TYPE_STRING, &b);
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

fn encode_apmsg_into(pkt: &mut Vec<u8>, id: u32, seq: u32, nodes: &[LocalNode]) {
    pkt.clear();
    let mut root_body = Vec::with_capacity(256);
    push_u32(&mut root_body, APMSG_ID, id);
    push_u32(&mut root_body, APMSG_SEQ, seq);

    let mut nodes_body = Vec::with_capacity(256);
    for n in nodes {
        let n_assoc = n.stas.iter().filter(|s| s.connected).count() as u32;
        let mut nb = Vec::with_capacity(192);
        push_str(&mut nb, NODE_NAME, &n.name);
        push_str(&mut nb, NODE_SSID, &n.ssid);
        push_u32(&mut nb, NODE_FREQ, n.freq);
        push_i32(&mut nb, NODE_NOISE, -95);
        push_u32(&mut nb, NODE_LOAD, 0);
        push_u32(&mut nb, NODE_N_ASSOC, n_assoc);
        push_u32(&mut nb, NODE_MAX_ASSOC, n.max_assoc);
        push_u32(&mut nb, NODE_OP_CLASS, n.op_class);
        push_u32(&mut nb, NODE_CHANNEL, n.channel);
        push_attr(&mut nb, NODE_BSSID, &n.bssid);
        if !n.nr_hex.is_empty() {
            let mut arr_items = Vec::with_capacity(96);
            push_blobmsg_str(&mut arr_items, &mac_colon(&n.bssid));
            push_blobmsg_str(&mut arr_items, &n.ssid);
            push_blobmsg_str(&mut arr_items, &n.nr_hex);
            let mut rrm_body = Vec::with_capacity(arr_items.len() + 8);
            push_blobmsg_attr(&mut rrm_body, BLOBMSG_TYPE_ARRAY, &arr_items);
            push_attr(&mut nb, NODE_RRM_NR, &rrm_body);
        }

        let mut stas_body = Vec::new();
        for s in &n.stas {
            let mut sb = Vec::with_capacity(64);
            push_attr(&mut sb, STA_ADDR, &s.mac);
            push_attr(&mut sb, STA_CONNECTED, &[u8::from(s.connected)]);
            push_i32(&mut sb, STA_SIGNAL, s.signal);
            push_u32(&mut sb, STA_SEEN, s.seen_ms);
            push_u32(&mut sb, STA_LAST_CONNECTED, s.last_connected_ms);
            push_u32(&mut sb, STA_TIMEOUT, s.timeout_ms);
            push_attr(&mut stas_body, 0, &sb);
        }
        push_attr(&mut nb, NODE_STATIONS, &stas_body);
        push_attr(&mut nodes_body, 0, &nb);
    }
    push_attr(&mut root_body, APMSG_NODES, &nodes_body);
    push_attr(pkt, 0, &root_body);
}

fn be_u32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

fn be_i32(b: &[u8]) -> i32 {
    i32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

fn parse_attr_any(buf: &[u8]) -> Option<(u8, bool, &[u8], usize)> {
    if buf.len() < 4 {
        return None;
    }
    let hdr = be_u32(buf);
    let ext = (hdr & BLOB_ATTR_EXTENDED) != 0;
    let id = ((hdr & BLOB_ID_MASK) >> 24) as u8;
    let raw = (hdr & BLOB_LEN_MASK) as usize;
    if raw < 4 || raw > buf.len() {
        return None;
    }
    let next = pad4(raw).min(buf.len());
    let data_start = if ext {
        if raw < 6 {
            return None;
        }
        let namelen = u16::from_be_bytes([buf[4], buf[5]]) as usize;
        let hdr_len = pad4(2 + namelen + 1);
        if 4 + hdr_len > raw {
            return None;
        }
        4 + hdr_len
    } else {
        4
    };
    Some((id, ext, &buf[data_start..raw], next))
}

fn parse_attr(buf: &[u8]) -> Option<(u8, &[u8], usize)> {
    let (id, ext, body, next) = parse_attr_any(buf)?;
    if ext {
        return None;
    }
    Some((id, body, next))
}

fn iter_attrs(mut buf: &[u8]) -> impl Iterator<Item = (u8, &[u8])> {
    std::iter::from_fn(move || {
        let (id, body, next) = parse_attr(buf)?;
        buf = &buf[next..];
        Some((id, body))
    })
}

/// Extract the 3rd element (hex Neighbor Report) from `APMSG_NODE_RRM_NR`.
fn parse_rrm_nr(buf: &[u8]) -> String {
    let Some((id, _, arr_body, _)) = parse_attr_any(buf) else {
        return String::new();
    };
    if id != BLOBMSG_TYPE_ARRAY {
        return String::new();
    }
    let mut cur = arr_body;
    let mut idx = 0usize;
    while let Some((eid, _, body, next)) = parse_attr_any(cur) {
        if eid == BLOBMSG_TYPE_STRING && idx == 2 {
            let s = cstr(body);
            if s.len() >= 26 && s.len() <= 128 && s.bytes().all(|c| c.is_ascii_hexdigit()) {
                return s.to_ascii_lowercase();
            }
            return String::new();
        }
        idx += 1;
        cur = &cur[next..];
    }
    String::new()
}

fn cstr(b: &[u8]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rrm_nr_and_disconnect_round_trip() {
        let bssid = [0x02, 0x11, 0x22, 0x33, 0x44, 0x55];
        let sta = [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0x01];
        let mut u = Usteer::new([0x02, 0, 0, 0, 0, 1]);
        let t0 = Instant::now();

        let s1 = u.track_stas("node.wlan0", &[(sta, -55)], t0);
        assert_eq!(s1.len(), 1);
        assert!(s1[0].connected && s1[0].seen_ms == 0 && s1[0].timeout_ms == STA_TIMEOUT_MS);

        // Station leaves 3s later -> broadcast connected=false with real seen/last_connected
        let t1 = t0 + Duration::from_secs(3);
        let s2 = u.track_stas("node.wlan0", &[], t1);
        assert_eq!(s2.len(), 1);
        assert!(!s2[0].connected && s2[0].seen_ms == 3000 && s2[0].last_connected_ms == 3000);
        assert_eq!(s2[0].timeout_ms, STA_TIMEOUT_MS - 3000);

        let nr = build_nr_hex(bssid, 81, 6, false);
        assert_eq!(nr.len(), 26);

        let node = LocalNode {
            name: "node.wlan0".into(),
            ssid: "TestNet".into(),
            bssid,
            freq: 2437,
            channel: 6,
            op_class: 81,
            max_assoc: 40,
            nr_hex: nr.clone(),
            stas: s2,
        };
        let mut pkt = Vec::new();
        encode_apmsg_into(&mut pkt, 0x1234_5678, 1, &[node]);

        let mut peers = Vec::new();
        Usteer::handle_into(&mut peers, 0x9999_9999, "TestNet", &pkt);
        assert_eq!(peers.len(), 1);
        assert_eq!(peers[0].bssid, bssid);
        assert_eq!(peers[0].n_assoc, 0); // disconnected sta is NOT counted in n_assoc
        assert_eq!(peers[0].nr_hex, nr);

        // After timeout passes, disconnected station is pruned
        let t2 = t0 + Duration::from_millis(STA_TIMEOUT_MS as u64 + 10);
        assert!(u.track_stas("node.wlan0", &[], t2).is_empty());
    }

    #[test]
    fn neighbor_diff_only_emits_changes() {
        let b1 = [0x02, 0, 0, 0, 0, 2];
        let mut u = Usteer::new([0x02, 0, 0, 0, 0, 1]);
        let nr = build_nr_hex(b1, 115, 36, true);
        let c1 = u.diff_neighbors("wlan0", &[(b1, "TestNet".into(), nr.clone())]);
        assert_eq!(c1.len(), 1);
        assert!(c1[0].starts_with("SET_NEIGHBOR 02:00:00:00:00:02 ssid="));
        assert!(u.diff_neighbors("wlan0", &[(b1, "TestNet".into(), nr)]).is_empty());
        let c3 = u.diff_neighbors("wlan0", &[]);
        assert_eq!(c3, vec!["REMOVE_NEIGHBOR 02:00:00:00:00:02"]);
    }

    #[test]
    fn btm_steering_threshold_and_cooldown() {
        let mut u = Usteer::new([0x02, 0, 0, 0, 0, 1]);
        let b_local = [0x02, 0, 0, 0, 0, 1];
        let b_peer = [0x02, 0, 0, 0, 0, 9];
        let nr_peer = build_nr_hex(b_peer, 115, 48, true);
        assert_eq!(
            nr_to_btm_neighbor(&nr_peer).as_deref(),
            Some("02:00:00:00:00:09,0x000038ef,115,48,9")
        );
        let t0 = Instant::now();
        u.peers.push(PeerNode {
            name: "ap2.phy1".into(),
            ssid: "TestNet".into(),
            bssid: b_peer,
            freq: 5240,
            channel: 48,
            n_assoc: 1,
            load: 5,
            nr_hex: nr_peer,
            seen: t0,
        });
        let node = LocalNode {
            name: "c64.wlan0".into(),
            ssid: "TestNet".into(),
            bssid: b_local,
            freq: 2437,
            channel: 6,
            op_class: 81,
            max_assoc: 40,
            nr_hex: build_nr_hex(b_local, 81, 6, false),
            stas: vec![
                LocalSta {
                    mac: [0xaa, 0, 0, 0, 0, 1],
                    signal: -78,
                    connected: true,
                    seen_ms: 0,
                    last_connected_ms: 0,
                    timeout_ms: STA_TIMEOUT_MS,
                },
                LocalSta {
                    mac: [0xaa, 0, 0, 0, 0, 2],
                    signal: -55,
                    connected: true,
                    seen_ms: 0,
                    last_connected_ms: 0,
                    timeout_ms: STA_TIMEOUT_MS,
                },
            ],
        };
        // Disabled when threshold >= 0
        assert!(u.btm_commands(&node, &[], 0, 0, 8, t0).is_empty());
        // Fires only for weak STA (-78 <= -72)
        let cmds = u.btm_commands(&node, &[], -72, 0, 8, t0);
        assert_eq!(cmds.len(), 1);
        assert!(cmds[0].0.starts_with("BSS_TM_REQ aa:00:00:00:00:01 pref=1 abridged=1 disassoc_imminent=0 valid_int=20 neighbor=02:00:00:00:00:09,0x000038ef,115,48,9"));
        // Respects 30 s per-STA cooldown
        assert!(u.btm_commands(&node, &[], -72, 0, 8, t0 + Duration::from_secs(10)).is_empty());
        assert_eq!(u.btm_commands(&node, &[], -72, 0, 8, t0 + Duration::from_secs(31)).len(), 1);
    }
}
