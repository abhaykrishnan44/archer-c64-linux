// SPDX-License-Identifier: GPL-2.0-or-later
//! The firewall: builds one atomic nf_tables transaction. Default deny for everything inbound.
use crate::nl::*;
use std::io::Result;
use std::net::{Ipv4Addr, Ipv6Addr};

pub const TCP: u8 = 6;
pub const UDP: u8 = 17;

/// Port forward (v4: with destination NAT) or IPv6 pinhole.
pub struct Fwd {
    pub protos: Vec<u8>,
    pub ports: (u16, u16),
    pub to: Ipv4Addr,
    pub to_port: u16,
}
pub struct Hole {
    pub protos: Vec<u8>,
    pub ports: (u16, u16),
    pub to: Ipv6Addr,
}
pub struct FRule {
    pub protos: Vec<u8>,
    pub ports: (u16, u16),
    pub accept: bool,
}
pub struct Fw {
    pub lan: &'static str,
    pub guest: Option<&'static str>,
    pub wan: String,
    pub wan_ip: Option<Ipv4Addr>,
    pub open: bool, // set-up finished: sharing allowed
    pub ap: bool,   // Dumb AP bridge mode (skip DNS redirect!)
    pub aux: Vec<(String, bool)>, // optional routed aux ports (e.g. lan2 -> 192.168.50.1/24, masq)
    pub aux_dnat: Vec<(Ipv4Addr, Ipv4Addr)>, // optional (br-lan alias IP, aux target IP) DNATs
    pub ssh: bool,
    pub usteer: bool,
    pub ping: bool,
    pub dmz: Option<Ipv4Addr>,
    pub hairpin: bool,
    pub force_dns: bool,
    pub wg: Option<(&'static str, u16)>, // server interface and port
    pub mgmt: Option<(&'static str, Ipv4Addr)>, // management tunnel and the only address that may use it
    pub vpn: Option<(&'static str, bool)>, // client interface, true = everything that is passed on must use it
    pub fwd: Vec<Fwd>,
    pub holes: Vec<Hole>,
    pub frules: Vec<FRule>,
    pub blocked: Vec<[u8; 6]>,
    pub offload: Vec<String>,
}

#[derive(Default)]
struct Rule(Vec<(&'static str, Msg)>);
enum V {
    Accept,
    Drop,
    Jump(&'static str),
}
fn body(f: impl FnOnce(&mut Msg)) -> Msg {
    let mut m = Msg(Vec::new());
    f(&mut m);
    m
}
fn val(m: &mut Msg, t: u16, b: &[u8]) {
    m.nest(t, |m| {
        m.attr(1, b);
    });
}
fn name16(s: &str) -> [u8; 16] {
    let mut b = [0; 16];
    for (d, c) in b.iter_mut().zip(s.bytes().take(15)) {
        *d = c
    }
    b
}

impl Rule {
    fn x(mut self, n: &'static str, f: impl FnOnce(&mut Msg)) -> Rule {
        self.0.push((n, body(f)));
        self
    }
    fn cmp(self, op: u32, b: &[u8]) -> Rule {
        self.x("cmp", |m| {
            m.be32(1, 1).be32(2, op);
            val(m, 3, b)
        })
    }
    fn meta(self, key: u32) -> Rule {
        self.x("meta", |m| {
            m.be32(1, 1).be32(2, key);
        })
    }
    fn load(self, base: u32, off: u32, len: u32) -> Rule {
        self.x("payload", |m| {
            m.be32(1, 1).be32(2, base).be32(3, off).be32(4, len);
        })
    }
    fn mask(self, mask: &[u8]) -> Rule {
        self.x("bitwise", |m| {
            m.be32(1, 1).be32(2, 1).be32(3, mask.len() as u32);
            val(m, 4, mask);
            val(m, 5, &vec![0; mask.len()])
        })
    }
    fn iif(self, n: &str) -> Rule {
        self.meta(6).cmp(0, &name16(n))
    }
    fn oif(self, n: &str) -> Rule {
        self.meta(7).cmp(0, &name16(n))
    }
    fn l4(self, p: u8) -> Rule {
        self.meta(16).cmp(0, &[p])
    }
    fn v4(self) -> Rule {
        self.meta(15).cmp(0, &[2])
    }
    fn v6(self) -> Rule {
        self.meta(15).cmp(0, &[10])
    }
    fn dport(self, (a, b): (u16, u16)) -> Rule {
        let r = self.load(2, 2, 2);
        if a == b {
            r.cmp(0, &a.to_be_bytes())
        } else {
            r.cmp(5, &a.to_be_bytes()).cmp(3, &b.to_be_bytes())
        }
    }
    fn icmp(self, p: u8, (a, b): (u8, u8)) -> Rule {
        let r = self.l4(p).load(2, 0, 1);
        if a == b {
            r.cmp(0, &[a])
        } else {
            r.cmp(5, &[a]).cmp(3, &[b])
        }
    }
    fn ct(self, bits: u32) -> Rule {
        self.x("ct", |m| {
            m.be32(1, 1).be32(2, 0);
        })
        .mask(&bits.to_ne_bytes())
        .cmp(1, &[0; 4])
    }
    fn dnatted(self) -> Rule {
        self.x("ct", |m| {
            m.be32(1, 1).be32(2, 2);
        })
        .mask(&0x20u32.to_ne_bytes())
        .cmp(1, &[0; 4])
    }
    fn imm(self, reg: u32, b: &[u8]) -> Rule {
        self.x("immediate", |m| {
            m.be32(1, reg);
            val(m, 2, b)
        })
    }
    fn go(self, v: V) -> Rule {
        self.x("immediate", |m| {
            m.be32(1, 0).nest(2, |m| {
                m.nest(2, |m| match v {
                    V::Accept => {
                        m.be32(1, 1);
                    }
                    V::Drop => {
                        m.be32(1, 0);
                    }
                    V::Jump(c) => {
                        m.be32(1, -3i32 as u32).str(2, c);
                    }
                });
            });
        })
    }
    fn ok(self) -> Rule {
        self.go(V::Accept)
    }
    fn drop(self) -> Rule {
        self.go(V::Drop)
    }
    fn reject(self) -> Rule {
        self.x("reject", |m| {
            m.be32(1, 2).attr(2, &[3]);
        })
    }
    fn limit(self, per_sec: u64) -> Rule {
        self.x("limit", |m| {
            m.attr(1, &per_sec.to_be_bytes())
                .attr(2, &1u64.to_be_bytes())
                .be32(3, 10)
                .be32(4, 0);
        })
    }
    fn masq(self) -> Rule {
        self.x("masq", |_| {})
    }
}
fn r() -> Rule {
    Rule::default()
}

struct Batch {
    m: Vec<Msg>,
}
const T: &str = "a8";
impl Batch {
    fn msg(&mut self, ty: u16, fl: u16, f: impl FnOnce(&mut Msg)) {
        let mut m = Msg::new(10 << 8 | ty, ACK | fl).raw(&[1, 0, 0, 0]);
        f(&mut m);
        self.m.push(m)
    }
    fn chain(&mut self, n: &str, base: Option<(u32, i32, &str, u32)>) {
        self.msg(3, CREATE, |m| {
            m.str(1, T).str(3, n);
            if let Some((hook, prio, ty, policy)) = base {
                m.nest(4, |m| {
                    m.be32(1, hook).be32(2, prio as u32);
                })
                .be32(5, policy)
                .str(7, ty);
            }
        })
    }
    fn rule(&mut self, chain: &str, r: Rule) {
        self.msg(6, CREATE | 0x800, |m| {
            m.str(1, T).str(2, chain).nest(4, |m| {
                for (n, d) in &r.0 {
                    m.nest(1, |m| {
                        m.str(1, n).nest(2, |m| m.0.extend_from_slice(&d.0));
                    });
                }
            });
        })
    }
}

fn build(f: &Fw, offload: bool) -> Vec<Msg> {
    let mut b = Batch { m: Vec::new() };
    let edge = |ty| Msg::new(ty, 0).raw(&[0, 0, 0, 10]); // batch begin/end, resource id = nftables
    b.m.push(edge(16));
    b.msg(0, CREATE, |m| {
        m.str(1, T);
    }); // make sure it exists, so that the delete below works
    b.msg(2, 0, |m| {
        m.str(1, T);
    });
    b.msg(0, CREATE, |m| {
        m.str(1, T);
    });
    if offload {
        b.msg(22, CREATE, |m| {
            m.str(1, T).str(2, "ft").nest(3, |m| {
                m.be32(1, 0).be32(2, 0).nest(3, |m| {
                    for d in &f.offload {
                        m.str(1, d);
                    }
                });
            });
        })
    }
    b.chain("in", Some((1, 0, "filter", 0)));
    b.chain("fwd", Some((2, 0, "filter", 0)));
    b.chain("pre", Some((0, -100, "nat", 1)));
    b.chain("post", Some((4, 100, "nat", 1)));
    for c in ["in_lan", "in_guest", "in_wan"] {
        b.chain(c, None)
    }

    // --- to the router itself ---
    b.rule("in", r().iif("lo").ok());
    b.rule("in", r().ct(6).ok());
    b.rule("in", r().ct(1).drop());
    b.rule("in", r().iif(f.lan).go(V::Jump("in_lan")));
    if let Some((w, _)) = f.wg {
        b.rule("in", r().iif(w).go(V::Jump("in_lan")))
    }
    if let Some(g) = f.guest {
        b.rule("in", r().iif(g).go(V::Jump("in_guest")))
    }
    for (ap_dev, _) in &f.aux {
        b.rule("in", r().iif(ap_dev).ok());
    }
    b.rule("in", r().iif(&f.wan).go(V::Jump("in_wan")));
    // nothing else from there, and nothing is passed on from or to it
    if let Some((m, hub)) = f.mgmt {
        let from = || r().v4().iif(m).load(1, 12, 4).cmp(0, &hub.octets());
        b.rule("in", from().l4(TCP).dport((22, 22)).ok());
        b.rule("in", from().icmp(1, (8, 8)).ok())
    }

    for c in ["in_lan", "in_guest"] {
        for p in [53, 67, 547] {
            b.rule(c, r().l4(UDP).dport((p, p)).ok())
        }
        b.rule(c, r().l4(TCP).dport((53, 53)).ok());
        b.rule(c, r().icmp(1, (8, 8)).ok());
        b.rule(c, r().icmp(58, (128, 136)).ok());
    }
    // admin UI: HTTP only (saves TLS handshake CPU/RAM on single-core router)
    b.rule("in_lan", r().l4(TCP).dport((80, 80)).ok());
    if f.ssh {
        b.rule("in_lan", r().l4(TCP).dport((22, 22)).ok())
    }
    if f.usteer {
        b.rule("in_lan", r().l4(UDP).dport((16720, 16720)).ok())
    }
    b.rule("in_lan", r().reject());
    b.rule("in_guest", r().drop());

    b.rule("in_wan", r().icmp(58, (1, 4)).ok());
    b.rule("in_wan", r().icmp(58, (130, 136)).ok());
    b.rule(
        "in_wan",
        r().v6()
            .load(1, 8, 2)
            .mask(&[0xff, 0xc0])
            .cmp(0, &[0xfe, 0x80])
            .l4(UDP)
            .dport((546, 546))
            .ok(),
    );
    if f.ping {
        b.rule("in_wan", r().icmp(1, (8, 8)).limit(10).ok());
        b.rule("in_wan", r().icmp(58, (128, 128)).limit(10).ok())
    }
    if let Some((_, port)) = f.wg {
        b.rule("in_wan", r().l4(UDP).dport((port, port)).ok())
    }
    for fr in &f.frules {
        for p in &fr.protos {
            let rl = r().l4(*p).dport(fr.ports);
            b.rule("in_wan", if fr.accept { rl.ok() } else { rl.drop() });
        }
    }
    b.rule("in_wan", r().drop());

    // --- aux routed ports (e.g. NAS subnet on lan2) — works in both Router and Dumb AP modes ---
    if !f.aux.is_empty() {
        b.rule("fwd", r().ct(6).ok());
        for (ap_dev, masq) in &f.aux {
            b.rule("fwd", r().iif(f.lan).oif(ap_dev).ok());
            b.rule("fwd", r().iif(ap_dev).oif(f.lan).ok());
            if *masq {
                b.rule("post", r().v4().oif(ap_dev).masq());
            }
        }
    }
    // --- through the router ---
    if f.open {
        for m in &f.blocked {
            b.rule("fwd", r().iif(f.lan).load(0, 6, 6).cmp(0, m).drop())
        }
        b.rule("fwd", r().ct(1).drop());
        // everything through the VPN: nothing else may leave, not even connections from before it was switched on
        let only_vpn = f.vpn.is_some_and(|v| v.1);
        let inside = [Some(f.lan), f.guest, f.wg.map(|w| w.0)];
        if only_vpn {
            for i in inside.into_iter().flatten() {
                b.rule("fwd", r().iif(i).oif(&f.wan).reject())
            }
        }
        // keep TCP segments within the path MTU (PPPoE, WireGuard)
        b.rule(
            "fwd",
            r().l4(TCP)
                .load(2, 13, 1)
                .mask(&[6])
                .cmp(0, &[2])
                .x("rt", |m| {
                    m.be32(1, 1).be32(2, 3);
                })
                .x("byteorder", |m| {
                    m.be32(1, 1).be32(2, 1).be32(3, 1).be32(4, 2).be32(5, 2);
                })
                .x("exthdr", |m| {
                    m.attr(2, &[2]).be32(3, 2).be32(4, 2).be32(6, 1).be32(7, 1);
                }),
        );
        if offload {
            for p in [TCP, UDP] {
                b.rule(
                    "fwd",
                    r().l4(p).ct(2).x("flow_offload", |m| {
                        m.str(1, "ft");
                    }),
                )
            }
        }
        b.rule("fwd", r().ct(6).ok());
        if !only_vpn {
            b.rule("fwd", r().iif(f.lan).oif(&f.wan).ok())
        }
        b.rule("fwd", r().iif(f.lan).oif(f.lan).ok());
        if let Some((v, _)) = f.vpn {
            b.rule("fwd", r().iif(f.lan).oif(v).ok())
        }
        let way_out = match f.vpn {
            Some((v, true)) => v,
            _ => f.wan.as_str(),
        };
        if let Some((w, _)) = f.wg {
            b.rule("fwd", r().iif(f.lan).oif(w).ok());
            for o in [f.lan, way_out] {
                b.rule("fwd", r().iif(w).oif(o).ok())
            }
        }
        if let Some(g) = f.guest {
            b.rule("fwd", r().iif(g).oif(way_out).ok())
        }
        b.rule("fwd", r().iif(&f.wan).dnatted().ok());
        for h in &f.holes {
            for p in &h.protos {
                b.rule(
                    "fwd",
                    r().iif(&f.wan)
                        .oif(f.lan)
                        .v6()
                        .load(1, 24, 16)
                        .cmp(0, &h.to.octets())
                        .l4(*p)
                        .dport(h.ports)
                        .ok(),
                )
            }
        }
        b.rule("fwd", r().iif(f.lan).reject());

        // --- address translation ---
        for w in &f.fwd {
            for p in &w.protos {
                let dnat = |q: Rule| {
                    let q = q.l4(*p).dport(w.ports).imm(1, &w.to.octets());
                    let one = w.ports.0 == w.ports.1;
                    let q = if one {
                        q.imm(2, &w.to_port.to_be_bytes())
                    } else {
                        q
                    };
                    q.x("nat", |m| {
                        m.be32(1, 1).be32(2, 2).be32(3, 1);
                        if one {
                            m.be32(5, 2);
                        }
                    })
                };
                b.rule("pre", dnat(r().v4().iif(&f.wan)));
                if f.hairpin && let Some(ip) = f.wan_ip {
                    b.rule(
                        "pre",
                        dnat(r().v4().iif(f.lan).load(1, 16, 4).cmp(0, &ip.octets())),
                    )
                }
            }
        }
        if let Some(dmz) = f.dmz {
            b.rule(
                "pre",
                r().v4()
                    .iif(&f.wan)
                    .imm(1, &dmz.octets())
                    .x("nat", |m| {
                        m.be32(1, 1).be32(2, 2).be32(3, 1);
                    }),
            );
        }
        if f.hairpin && (!f.fwd.is_empty() || f.dmz.is_some()) {
            b.rule("post", r().v4().iif(f.lan).oif(f.lan).dnatted().masq())
        }
        b.rule("post", r().v4().oif(&f.wan).masq());
        if let Some((v, _)) = f.vpn {
            b.rule("post", r().oif(v).masq())
        }
    }
    if !f.aux_dnat.is_empty() {
        for (alias, target) in &f.aux_dnat {
            b.rule(
                "pre",
                r().v4()
                    .iif(f.lan)
                    .load(1, 16, 4)
                    .cmp(0, &alias.octets())
                    .imm(1, &target.octets())
                    .x("nat", |m| {
                        m.be32(1, 1).be32(2, 2).be32(3, 1);
                    }),
            );
        }
        // Hairpin support when target is also on br-lan (e.g. same subnet alias)
        b.rule("fwd", r().iif(f.lan).oif(f.lan).dnatted().ok());
        b.rule("post", r().v4().iif(f.lan).oif(f.lan).dnatted().masq());
    }
    if !f.ap && (f.force_dns || !f.open) {
        for p in [UDP, TCP] {
            b.rule(
                "pre",
                r().iif(f.lan).l4(p).dport((53, 53)).x("redir", |_| {}),
            )
        }
    }
    b.m.push(edge(17));
    b.m
}

/// Expression names of a rule, for the error message.
fn exprs(m: &Msg) -> String {
    Attrs(m.0.get(20..).unwrap_or(&[]))
        .filter(|a| a.0 == 4)
        .flat_map(|a| Attrs(a.1))
        .filter_map(|e| Attrs(e.1).find(|n| n.0 == 1).map(|n| cstr(n.1)))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Load the firewall. Either all of it becomes active or none of it.
pub fn apply(f: &Fw) -> Result<()> {
    let mut s = Sock::new(12)?;
    if f.offload.len() >= 2 && s.send(&mut build(f, true)).is_ok() {
        return Ok(());
    }
    let (mut s, mut m) = (Sock::new(12)?, build(f, false));
    s.send(&mut m).map(|_| ()).map_err(|e| {
        std::io::Error::other(format!(
            "{e} (rule {}: {})",
            s.bad,
            exprs(&m[s.bad.min(m.len() - 1)])
        ))
    })
}
