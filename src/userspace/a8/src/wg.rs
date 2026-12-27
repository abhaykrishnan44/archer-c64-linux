// SPDX-License-Identifier: GPL-2.0-or-later
//! WireGuard set-up and status over generic netlink.
use crate::nl::*;
use std::io::{ErrorKind, Result};
use std::net::{IpAddr, SocketAddr};

pub struct Peer {
    pub key: [u8; 32],
    pub psk: Option<[u8; 32]>,
    pub endpoint: Option<SocketAddr>,
    pub keepalive: u16,
    pub nets: Vec<(IpAddr, u8)>,
}
#[derive(Default)]
pub struct Stat {
    pub key: [u8; 32],
    pub endpoint: String,
    pub seen: u64,
    pub rx: u64,
    pub tx: u64,
}

pub struct Wg {
    s: Sock,
    id: u16,
}
impl Wg {
    pub fn new() -> Result<Wg> {
        let mut s = Sock::new(16)?;
        let mut m = Msg::new(16, ACK).raw(&[3, 1, 0, 0]);
        m.str(2, "wireguard");
        let id = s
            .one(m)?
            .iter()
            .flat_map(|(_, b)| {
                Attrs(b.get(4..).unwrap_or(&[]))
                    .find(|a| a.0 == 1)
                    .map(|a| g16(a.1, 0))
            })
            .next()
            .ok_or(ErrorKind::NotFound)?;
        Ok(Wg { s, id })
    }
    /// Replace the whole configuration of an interface.
    pub fn set(&mut self, dev: &str, key: &[u8; 32], port: u16, peers: &[Peer]) -> Result<()> {
        // one message per peer keeps each well under the 64 KiB attribute limit
        let mut head = Msg::new(self.id, ACK).raw(&[1, 1, 0, 0]);
        head.str(2, dev)
            .attr(3, key)
            .u32(5, 1)
            .attr(6, &port.to_ne_bytes());
        self.s.one(head)?;
        for p in peers {
            self.peer(dev, p)?
        }
        Ok(())
    }
    pub fn peer(&mut self, dev: &str, p: &Peer) -> Result<()> {
        let mut m = Msg::new(self.id, ACK).raw(&[1, 1, 0, 0]);
        m.str(2, dev).nest(8, |m| {
            m.nest(0, |m| {
                m.attr(1, &p.key).u32(3, 2);
                if let Some(k) = &p.psk {
                    m.attr(2, k);
                }
                if let Some(e) = p.endpoint {
                    m.attr(4, &sockaddr(e));
                }
                if p.keepalive > 0 {
                    m.attr(5, &p.keepalive.to_ne_bytes());
                }
                m.nest(9, |m| {
                    for (ip, len) in &p.nets {
                        m.nest(0, |m| {
                            match ip {
                                IpAddr::V4(a) => {
                                    m.attr(1, &2u16.to_ne_bytes()).attr(2, &a.octets())
                                }
                                IpAddr::V6(a) => {
                                    m.attr(1, &10u16.to_ne_bytes()).attr(2, &a.octets())
                                }
                            }
                            .attr(3, &[*len]);
                        });
                    }
                });
            });
        });
        self.s.one(m).map(|_| ())
    }
    pub fn stats(&mut self, dev: &str) -> Vec<Stat> {
        let mut m = Msg::new(self.id, DUMP).raw(&[0, 1, 0, 0]);
        m.str(2, dev);
        let mut out = Vec::new();
        for (_, b) in self.s.one(m).unwrap_or_default() {
            for (_, peers) in Attrs(b.get(4..).unwrap_or(&[])).filter(|a| a.0 == 8) {
                for (_, p) in Attrs(peers) {
                    let mut s = Stat::default();
                    for (t, v) in Attrs(p) {
                        match t {
                            1 => {
                                if let Ok(k) = v.try_into() {
                                    s.key = k
                                }
                            }
                            4 => s.endpoint = ep(v),
                            6 => s.seen = g64(v, 0),
                            7 => s.rx = g64(v, 0),
                            8 => s.tx = g64(v, 0),
                            _ => {}
                        }
                    }
                    out.push(s)
                }
            }
        }
        out
    }
}
fn sockaddr(e: SocketAddr) -> Vec<u8> {
    let mut b = Vec::with_capacity(28);
    match e {
        SocketAddr::V4(a) => {
            b.extend_from_slice(&2u16.to_ne_bytes());
            b.extend_from_slice(&a.port().to_be_bytes());
            b.extend_from_slice(&a.ip().octets());
            b.resize(16, 0)
        }
        SocketAddr::V6(a) => {
            b.extend_from_slice(&10u16.to_ne_bytes());
            b.extend_from_slice(&a.port().to_be_bytes());
            b.extend_from_slice(&[0; 4]);
            b.extend_from_slice(&a.ip().octets());
            b.extend_from_slice(&a.scope_id().to_ne_bytes())
        }
    }
    b
}
fn ep(v: &[u8]) -> String {
    let port = v.get(2..4).map_or(0, |p| u16::from_be_bytes([p[0], p[1]]));
    match g16(v, 0) {
        2 if v.len() >= 8 => format!("{}.{}.{}.{}:{port}", v[4], v[5], v[6], v[7]),
        10 => v
            .get(8..24)
            .and_then(|b| <[u8; 16]>::try_from(b).ok())
            .map_or(String::new(), |b| format!("[{}]:{port}", IpAddr::from(b))),
        _ => String::new(),
    }
}
