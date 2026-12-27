// SPDX-License-Identifier: GPL-2.0-or-later
//! Interfaces, addresses, routes, neighbours and traffic shaping over rtnetlink.
use crate::nl::*;
use std::io::{ErrorKind, Result};
use std::net::{IpAddr, Ipv4Addr};

#[derive(Clone, Default)]
pub struct Link {
    pub idx: u32,
    pub name: String,
    pub mac: [u8; 6],
    pub up: bool,
    pub carrier: bool,
    pub master: u32,
    pub mtu: u32,
    pub rx: u64,
    pub tx: u64,
}
pub struct Neigh {
    pub idx: u32,
    pub ip: IpAddr,
    pub mac: [u8; 6],
    pub state: u16,
}
/// Address with prefix length and valid/preferred lifetimes in seconds (u32::MAX = forever).
#[derive(Clone, PartialEq, Debug)]
pub struct Addr {
    pub ip: IpAddr,
    pub len: u8,
    pub valid: u32,
    pub pref: u32,
}
impl Addr {
    pub fn new(ip: IpAddr, len: u8) -> Addr {
        Addr {
            ip,
            len,
            valid: u32::MAX,
            pref: u32::MAX,
        }
    }
}

pub struct Net(Sock);
fn ibytes(ip: &IpAddr) -> Vec<u8> {
    match ip {
        IpAddr::V4(a) => a.octets().to_vec(),
        IpAddr::V6(a) => a.octets().to_vec(),
    }
}
fn fam(ip: &IpAddr) -> u8 {
    if ip.is_ipv4() { 2 } else { 10 }
}
fn toip(b: &[u8]) -> Option<IpAddr> {
    if let Ok(a) = <[u8; 4]>::try_from(b) {
        Some(a.into())
    } else {
        <[u8; 16]>::try_from(b).ok().map(IpAddr::from)
    }
}
fn exists_ok<T: Default>(r: Result<T>) -> Result<T> {
    match r {
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(T::default()),
        r => r,
    }
}
fn ifi(idx: u32, up: Option<bool>) -> Vec<u8> {
    let mut b = vec![0u8; 16];
    b[4..8].copy_from_slice(&idx.to_ne_bytes());
    if let Some(u) = up {
        b[8] = u as u8;
        b[12] = 1
    }
    b
}
fn tcm(idx: u32, handle: u32, parent: u32, info: u32) -> Vec<u8> {
    let mut b = vec![0u8; 4];
    for x in [idx, handle, parent, info] {
        b.extend_from_slice(&x.to_ne_bytes())
    }
    b
}

/// Whose packets a policy rule is about: those that arrive on an interface, or those of a local user.
#[derive(Clone, Copy)]
pub enum Who<'a> {
    From(&'a str),
    User(u32),
}
/// `Near`: the main table without its default route, if given only for one network. `Nowhere`: unreachable.
#[derive(Clone, Copy, PartialEq)]
pub enum Way {
    Near(Option<(Ipv4Addr, u8)>),
    Table(u32),
    Nowhere,
}

impl Net {
    pub fn new() -> Result<Net> {
        Ok(Net(Sock::new(0)?))
    }
    pub fn links(&mut self) -> Vec<Link> {
        let r = self
            .0
            .one(Msg::new(18, DUMP).raw(&ifi(0, None)))
            .unwrap_or_default();
        r.iter()
            .filter(|(t, _)| *t == 16)
            .map(|(_, b)| {
                let mut l = Link {
                    idx: g32(b, 4),
                    up: g32(b, 8) & 1 != 0,
                    ..Default::default()
                };
                for (t, v) in Attrs(b.get(16..).unwrap_or(&[])) {
                    match t {
                        1 => {
                            if let Ok(m) = v.try_into() {
                                l.mac = m
                            }
                        }
                        3 => l.name = cstr(v),
                        4 => l.mtu = g32(v, 0),
                        10 => l.master = g32(v, 0),
                        33 => l.carrier = v.first() == Some(&1),
                        23 => {
                            l.rx = g64(v, 16);
                            l.tx = g64(v, 24)
                        }
                        _ => {}
                    }
                }
                l
            })
            .collect()
    }
    pub fn link(&mut self, name: &str) -> Option<Link> {
        self.links().into_iter().find(|l| l.name == name)
    }
    fn idx(&mut self, name: &str) -> Result<u32> {
        self.link(name)
            .map(|l| l.idx)
            .ok_or(ErrorKind::NotFound.into())
    }
    /// Create a virtual interface if it is not there yet. `data` fills IFLA_INFO_DATA.
    pub fn create(
        &mut self,
        name: &str,
        kind: &str,
        parent: u32,
        data: impl Fn(&mut Msg),
    ) -> Result<u32> {
        if let Ok(i) = self.idx(name) {
            return Ok(i);
        }
        let mut m = Msg::new(16, ACK | CREATE | EXCL).raw(&ifi(0, None));
        m.str(3, name);
        if parent != 0 {
            m.u32(5, parent);
        }
        m.nest(18, |m| {
            m.str(1, kind).nest(2, |m| data(m));
        });
        exists_ok(self.0.one(m))?;
        self.idx(name)
    }
    pub fn delete(&mut self, name: &str) {
        if let Ok(i) = self.idx(name) {
            let _ = self.0.one(Msg::new(17, ACK).raw(&ifi(i, None)));
        }
    }
    pub fn up(&mut self, idx: u32, on: bool) -> Result<()> {
        self.0
            .one(Msg::new(16, ACK).raw(&ifi(idx, Some(on))))
            .map(|_| ())
    }
    pub fn master(&mut self, idx: u32, br: u32) -> Result<()> {
        let mut m = Msg::new(16, ACK).raw(&ifi(idx, None));
        m.u32(10, br);
        self.0.one(m).map(|_| ())
    }
    pub fn mac(&mut self, idx: u32, a: &[u8; 6]) -> Result<()> {
        let mut m = Msg::new(16, ACK).raw(&ifi(idx, None));
        m.attr(1, a);
        self.0.one(m).map(|_| ())
    }
    pub fn mtu(&mut self, idx: u32, n: u32) -> Result<()> {
        let mut m = Msg::new(16, ACK).raw(&ifi(idx, None));
        m.u32(4, n);
        self.0.one(m).map(|_| ())
    }

    /// Global addresses on an interface (link-local ones are left out).
    pub fn addrs(&mut self, idx: u32) -> Vec<Addr> {
        let r = self
            .0
            .one(Msg::new(22, DUMP).raw(&[0; 8]))
            .unwrap_or_default();
        r.iter()
            .filter(|(t, b)| *t == 20 && g32(b, 4) == idx)
            .filter_map(|(_, b)| {
                let (mut ip, mut c) = (None, (u32::MAX, u32::MAX));
                for (t, v) in Attrs(b.get(8..)?) {
                    match t {
                        1 if ip.is_none() => ip = toip(v),
                        2 => ip = toip(v),
                        6 => c = (g32(v, 0), g32(v, 4)),
                        _ => {}
                    }
                }
                let ip = ip?;
                if let IpAddr::V6(a) = ip
                    && a.segments()[0] & 0xffc0 == 0xfe80
                {
                    return None;
                }
                Some(Addr {
                    ip,
                    len: b[1],
                    pref: c.0,
                    valid: c.1,
                })
            })
            .collect()
    }
    fn addr_msg(ty: u16, fl: u16, idx: u32, a: &Addr) -> Msg {
        let mut h = vec![fam(&a.ip), a.len, 0, 0];
        h.extend_from_slice(&idx.to_ne_bytes());
        let b = ibytes(&a.ip);
        let mut m = Msg::new(ty, ACK | fl).raw(&h);
        m.attr(2, &b).attr(1, &b);
        if let IpAddr::V4(v) = a.ip
            && a.len < 31
        {
            m.attr(
                4,
                &(u32::from(v) | u32::MAX.checked_shr(a.len as u32).unwrap_or(0)).to_be_bytes(),
            );
        }
        if ty == 20 {
            let mut c = Vec::new();
            for x in [a.pref, a.valid, 0, 0] {
                c.extend_from_slice(&x.to_ne_bytes())
            }
            m.attr(6, &c);
        }
        m
    }
    /// Make the addresses of one family on an interface exactly `want`.
    pub fn set_addrs(&mut self, idx: u32, v6: bool, want: &[Addr]) -> Result<()> {
        for a in self.addrs(idx) {
            if a.ip.is_ipv6() == v6 && !want.iter().any(|w| w.ip == a.ip && w.len == a.len) {
                let _ = self.0.one(Self::addr_msg(21, 0, idx, &a));
            }
        }
        for a in want {
            self.0.one(Self::addr_msg(20, CREATE | REPLACE, idx, a))?;
        }
        Ok(())
    }
    /// Install or replace a route. `gw` None = directly connected.
    pub fn route(
        &mut self,
        dst: Option<(IpAddr, u8)>,
        v6: bool,
        gw: Option<IpAddr>,
        idx: u32,
        metric: u32,
        table: u32,
    ) -> Result<()> {
        let scope = if gw.is_some() || v6 { 0 } else { 253 };
        let mut h = vec![
            if v6 { 10 } else { 2 },
            dst.map_or(0, |d| d.1),
            0,
            0,
            0,
            4,
            scope,
            1,
            0,
            0,
            0,
            0,
        ];
        h[8] = if gw.is_some() { 4 } else { 0 }; // RTNH_F_ONLINK: some ISPs hand out gateways outside the subnet
        let mut m = Msg::new(24, ACK | CREATE | REPLACE).raw(&h);
        if let Some((d, _)) = dst {
            m.attr(1, &ibytes(&d));
        }
        if let Some(g) = gw {
            m.attr(5, &ibytes(&g));
        }
        m.u32(4, idx).u32(6, metric).u32(15, table);
        self.0.one(m).map(|_| ())
    }
    /// Remove every route this program installed (protocol static) that matches the filter.
    pub fn flush_routes(&mut self, v6: bool, keep: impl Fn(u32, u32) -> bool) {
        let mut h = [0u8; 12];
        h[0] = if v6 { 10 } else { 2 };
        for (t, b) in self.0.one(Msg::new(26, DUMP).raw(&h)).unwrap_or_default() {
            if t != 24 || b.len() < 12 || b[5] != 4 {
                continue;
            }
            let (mut table, mut oif) = (b[4] as u32, 0);
            for (t, v) in Attrs(&b[12..]) {
                match t {
                    15 => table = g32(v, 0),
                    4 => oif = g32(v, 0),
                    _ => {}
                }
            }
            if keep(table, oif) {
                continue;
            }
            let _ = self.0.one(Msg::new(25, ACK).raw(&b));
        }
    }
    /// Policy rule: where packets of `who` look for their way.
    pub fn rule(&mut self, v6: bool, prio: u32, who: Who, to: Way) -> Result<()> {
        let near = if let Way::Near(n) = to { n } else { None };
        let mut m = Msg::new(32, ACK | CREATE | EXCL).raw(&[
            if v6 { 10 } else { 2 },
            near.map_or(0, |n| n.1),
            0,
            0,
            0,
            0,
            0,
            if to == Way::Nowhere { 7 } else { 1 },
            0,
            0,
            0,
            0,
        ]);
        if let Some((a, _)) = near {
            m.attr(1, &a.octets());
        }
        m.u32(6, prio);
        match who {
            Who::From(iif) => {
                m.str(3, iif);
            }
            Who::User(u) => {
                m.attr(20, &[u.to_ne_bytes(), u.to_ne_bytes()].concat());
            }
        }
        match to {
            Way::Near(_) => {
                m.u32(15, 254).u32(14, 0);
            }
            Way::Table(t) => {
                m.u32(15, t);
            }
            Way::Nowhere => {}
        }
        exists_ok(self.0.one(m)).map(|_| ())
    }
    /// Remove every policy rule with this priority.
    pub fn no_rules(&mut self, v6: bool, prio: u32) {
        while {
            let mut m =
                Msg::new(33, ACK).raw(&[if v6 { 10 } else { 2 }, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            m.u32(6, prio);
            self.0.one(m).is_ok()
        } {}
    }
    pub fn neigh(&mut self) -> Vec<Neigh> {
        let r = self
            .0
            .one(Msg::new(30, DUMP).raw(&[0; 12]))
            .unwrap_or_default();
        r.iter()
            .filter(|(t, _)| *t == 28)
            .filter_map(|(_, b)| {
                let (mut ip, mut mac) = (None, None);
                for (t, v) in Attrs(b.get(12..)?) {
                    match t {
                        1 => ip = toip(v),
                        2 => mac = v.try_into().ok(),
                        _ => {}
                    }
                }
                Some(Neigh {
                    idx: g32(b, 4),
                    ip: ip?,
                    mac: mac?,
                    state: g16(b, 8),
                })
            })
            .collect()
    }
    fn cake(&mut self, idx: u32, kbit: u32, ingress: bool) -> Result<()> {
        let mut m = Msg::new(36, ACK | CREATE | REPLACE).raw(&tcm(idx, 0x10000, u32::MAX, 0));
        m.str(1, "cake").nest(2, |m| {
            m.attr(2, &(kbit as u64 * 125).to_ne_bytes())
                .u32(3, 0)
                .u32(11, 1)
                .u32(6, 38)
                .u32(14, 84)
                .u32(10, 1 << 20);
            if ingress {
                m.u32(15, 1);
            }
        });
        self.0.one(m).map(|_| ())
    }
    /// Shape both directions of the internet link (0 = leave that direction alone).
    pub fn sqm(&mut self, wan: &str, down: u32, up: u32) -> Result<()> {
        let w = self.idx(wan)?;
        let _ = self.0.one(Msg::new(37, ACK).raw(&tcm(w, 0, u32::MAX, 0)));
        let _ = self
            .0
            .one(Msg::new(37, ACK).raw(&tcm(w, 0xffff0000, 0xfffffff1, 0)));
        if up > 0 {
            self.cake(w, up, false)?
        }
        if down == 0 {
            self.delete("ifb-sqm");
            return Ok(());
        }
        let i = self.create("ifb-sqm", "ifb", 0, |_| {})?;
        self.up(i, true)?;
        self.cake(i, down, true)?;
        let mut q = Msg::new(36, ACK | CREATE | EXCL).raw(&tcm(w, 0xffff0000, 0xfffffff1, 0));
        q.str(1, "ingress");
        self.0.one(q)?;
        let mut f = Msg::new(44, ACK | CREATE | EXCL).raw(&tcm(w, 0, 0xffff0000, 1 << 16 | 0x0300));
        f.str(1, "matchall").nest(2, |m| {
            m.nest(2, |m| {
                m.nest(1, |m| {
                    m.str(1, "mirred").nest(2, |m| {
                        let mut p = Vec::new();
                        for x in [0, 0, 4, 0, 0, 1, i] {
                            p.extend_from_slice(&x.to_ne_bytes())
                        }
                        m.attr(2, &p);
                    });
                });
            });
        });
        self.0.one(f).map(|_| ())
    }
}
/// Write a sysctl, ignoring ones this kernel does not have.
pub fn sysctl(k: &str, v: &str) {
    let _ = std::fs::write(format!("/proc/sys/{k}"), v);
}
