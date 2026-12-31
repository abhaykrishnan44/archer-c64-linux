// SPDX-License-Identifier: GPL-2.0-or-later
//! DNS forwarder between dnsmasq and the internet: encrypted upstream (DNS over TLS) and block lists.
//! Runs as its own unprivileged user. Block lists are kept as sorted 5-byte hashes, so 100,000 names
//! need 500 KB instead of the many megabytes dnsmasq would use.
use crate::sys::{self, IN, OUT, PollFd};
use crate::tls::{Ctx, Tls};
use std::collections::{BTreeSet, VecDeque};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, ErrorKind, Read, Result, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileExt;
use std::time::{Duration, Instant, SystemTime};

pub const CONF: &str = "/run/a8/dns.conf";
pub const LIST: &str = "/run/dns/block";
pub const BLOCKED_LOG: &str = "/run/dns/blocked";
const BLOCKED_MAX: usize = 50;
const HASH: usize = 5;

#[derive(Clone, PartialEq)]
struct Up {
    ip: IpAddr,
    name: Option<String>,
    pin: Option<[u8; 32]>,
}
#[derive(Default, PartialEq)]
struct Conf {
    ups: Vec<Up>,
    vpn: bool,
    block: bool,
    deny: Vec<String>,
    allow: Vec<String>,
}
fn conf(text: &str) -> Conf {
    let mut c = Conf::default();
    for l in text.lines() {
        let mut p = l.split(' ');
        match (p.next(), p.next()) {
            (Some("dot"), Some(ip)) => {
                if let Ok(ip) = ip.parse() {
                    c.ups.push(Up {
                        ip,
                        name: Some(p.next().unwrap_or("").into()),
                        pin: p.next().and_then(crate::conf::key32),
                    })
                }
            }
            (Some("plain"), Some(ip)) => {
                if let Ok(ip) = ip.parse() {
                    c.ups.push(Up {
                        ip,
                        name: None,
                        pin: None,
                    })
                }
            }
            (Some("vpn"), _) => c.vpn = true,
            (Some("block"), _) => c.block = true,
            (Some("deny"), Some(d)) => c.deny.push(d.to_ascii_lowercase()),
            (Some("allow"), Some(d)) => c.allow.push(d.to_ascii_lowercase()),
            _ => {}
        }
    }
    c
}

/// First question of a DNS query: lower-case name and the length of header + question.
pub fn question(q: &[u8]) -> Option<(String, usize)> {
    if q.len() < 17 || q[2] & 0x80 != 0 || q[4..6] != [0, 1] {
        return None;
    }
    let (mut s, mut i) = (String::new(), 12);
    loop {
        let n = *q.get(i)? as usize;
        i += 1;
        if n == 0 {
            break;
        }
        if n > 63 || s.len() + n > 253 {
            return None;
        }
        if !s.is_empty() {
            s.push('.')
        }
        for c in q.get(i..i + n)? {
            s.push(if c.is_ascii_graphic() && *c != b'.' {
                c.to_ascii_lowercase() as char
            } else {
                '?'
            })
        }
        i += n;
    }
    (q.len() >= i + 4).then_some((s, i + 4))
}
fn answer(q: &[u8], qlen: usize, rcode: u8, tc: bool) -> Vec<u8> {
    let mut a = q[..qlen].to_vec();
    a[2] = 0x80 | a[2] & 1 | (tc as u8) << 1;
    a[3] = 0x80 | rcode;
    a[6..12].fill(0);
    a
}
pub fn hash(s: &str) -> [u8; HASH] {
    let h = s.bytes().fold(0xcbf29ce484222325u64, |h, c| {
        (h ^ c as u64).wrapping_mul(0x100000001b3)
    });
    let h = (h ^ h >> 29).to_be_bytes();
    [h[3], h[4], h[5], h[6], h[7]]
}
fn suffixes(n: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(n), |s| s.split_once('.').map(|x| x.1))
}
struct Block {
    f: Option<File>,
    n: u64,
    at: Option<SystemTime>,
}
impl Block {
    fn refresh(&mut self) {
        let m = fs::metadata(LIST).ok();
        let at = m.as_ref().and_then(|m| m.modified().ok());
        if at != self.at {
            self.f = File::open(LIST).ok();
            self.n = m.map_or(0, |m| m.len()) / HASH as u64;
            self.at = at
        }
    }
    fn has(&self, h: &[u8; HASH]) -> bool {
        let Some(f) = &self.f else { return false };
        let (mut lo, mut hi, mut b) = (0, self.n, [0u8; HASH]);
        while lo < hi {
            let mid = (lo + hi) / 2;
            if f.read_exact_at(&mut b, mid * HASH as u64).is_err() {
                return false;
            }
            match b.cmp(h) {
                std::cmp::Ordering::Equal => return true,
                std::cmp::Ordering::Less => lo = mid + 1,
                _ => hi = mid,
            }
        }
        false
    }
}

enum From {
    Udp(SocketAddr),
    Tcp(u32),
    Own,
}
struct Pend {
    id: u16,
    orig: [u8; 2],
    q: Vec<u8>,
    qlen: usize,
    from: From,
    t: Instant,
    tried: bool,
}
struct Cli {
    n: u32,
    s: TcpStream,
    b: Vec<u8>,
    t: Instant,
}
struct Link {
    t: Tls,
    out: Vec<u8>,
    inb: Vec<u8>,
    since: Instant,
}
struct Fwd {
    c: Conf,
    block: Block,
    udp: UdpSocket,
    plain: Option<UdpSocket>,
    pend: Vec<Pend>,
    cli: Vec<Cli>,
    next: u32,
    link: Option<Link>,
    ctx: Option<Ctx>,
    up: usize,
    down_until: Instant,
    blocked: u64,
    blocked_log: VecDeque<(u64, u32, String)>,
    blocked_dirty: bool,
    total: u64,
    heard: Option<Instant>,
    own: Option<Vec<u8>>,
}

impl Fwd {
    fn new(c: Conf, udp: UdpSocket) -> Fwd {
        Fwd {
            c,
            block: Block {
                f: None,
                n: 0,
                at: None,
            },
            udp,
            plain: None,
            pend: Vec::new(),
            cli: Vec::new(),
            next: 0,
            link: None,
            ctx: None,
            up: 0,
            down_until: Instant::now(),
            blocked: 0,
            blocked_log: VecDeque::new(),
            blocked_dirty: false,
            total: 0,
            heard: None,
            own: None,
        }
    }
    fn blocked(&self, n: &str) -> bool {
        if !self.c.block {
            return false;
        }
        let hit = |l: &[String]| suffixes(n).any(|s| l.iter().any(|d| d == s));
        !hit(&self.c.allow)
            && (hit(&self.c.deny)
                || suffixes(n)
                    .filter(|s| s.contains('.'))
                    .any(|s| self.block.has(&hash(s))))
    }
    fn reply(&mut self, to: From, mut a: Vec<u8>, qlen: usize) {
        match to {
            From::Own => self.own = Some(a),
            From::Udp(p) => {
                if a.len() > 4096 {
                    a = answer(&a, qlen, 0, true)
                }
                let _ = self.udp.send_to(&a, p);
            }
            From::Tcp(n) => {
                if let Some(c) = self.cli.iter_mut().find(|c| c.n == n) {
                    let mut b = (a.len() as u16).to_be_bytes().to_vec();
                    b.append(&mut a);
                    let _ = c.s.write_all(&b);
                }
            }
        }
    }
    fn query(&mut self, q: Vec<u8>, from: From) {
        let Some((name, qlen)) = question(&q) else {
            return;
        };
        self.total += 1;
        if self.blocked(&name) {
            self.blocked += 1;
            let ts = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            if let Some(pos) = self.blocked_log.iter().position(|e| e.2 == name)
                && let Some(mut e) = self.blocked_log.remove(pos)
            {
                e.0 = ts;
                e.1 = e.1.saturating_add(1);
                self.blocked_log.push_front(e);
            } else {
                if self.blocked_log.len() >= BLOCKED_MAX {
                    self.blocked_log.pop_back();
                }
                self.blocked_log.push_front((ts, 1, name.clone()));
            }
            self.blocked_dirty = true;
            let a = answer(&q, qlen, 3, false);
            return self.reply(from, a, qlen);
        }
        if self.c.ups.is_empty() || self.pend.len() >= 200 {
            let a = answer(&q, qlen, 2, false);
            return self.reply(from, a, qlen);
        }
        let id = loop {
            let id = u16::from_ne_bytes(sys::random());
            if !self.pend.iter().any(|p| p.id == id) {
                break id;
            }
        };
        let mut p = Pend {
            id,
            orig: [q[0], q[1]],
            q,
            qlen,
            from,
            t: Instant::now(),
            tried: false,
        };
        p.q[..2].copy_from_slice(&id.to_be_bytes());
        self.pend.push(p);
        self.transmit(self.pend.len() - 1);
    }
    fn transmit(&mut self, i: usize) {
        let up = self.c.ups[self.up % self.c.ups.len()].clone();
        if up.name.is_none() {
            if self.plain.is_none() {
                self.plain = UdpSocket::bind(if up.ip.is_ipv4() {
                    "0.0.0.0:0"
                } else {
                    "[::]:0"
                })
                .and_then(|s| {
                    s.connect((up.ip, 53))?;
                    s.set_nonblocking(true)?;
                    Ok(s)
                })
                .ok()
            }
            if let Some(s) = &self.plain {
                let _ = s.send(&self.pend[i].q);
            }
            return;
        }
        self.dial();
        if let Some(l) = &mut self.link {
            let q = &self.pend[i].q;
            l.out.extend_from_slice(&(q.len() as u16).to_be_bytes());
            l.out.extend_from_slice(q)
        }
    }
    fn dial(&mut self) {
        if self.link.is_some() || Instant::now() < self.down_until {
            return;
        }
        let up = &self.c.ups[self.up % self.c.ups.len()];
        if self.ctx.is_none() {
            self.ctx = Ctx::client()
        }
        let r = TcpStream::connect_timeout(&(up.ip, 853).into(), Duration::from_secs(2)).and_then(
            |s| {
                s.set_nonblocking(true)?;
                s.set_nodelay(true)?;
                Ok(s)
            },
        );
        self.link = r
            .ok()
            .zip(self.ctx.as_ref())
            .and_then(|(s, c)| c.connect(s, up.name.as_deref().unwrap_or(""), up.pin))
            .map(|t| Link {
                t,
                out: Vec::new(),
                inb: Vec::new(),
                since: Instant::now(),
            });
        if self.link.is_none() {
            self.fail("cannot connect")
        }
    }
    /// Give up on the current server: move on and send unanswered questions once more.
    fn fail(&mut self, why: &str) {
        crate::log(&format!(
            "dns: server {} failed: {why}",
            self.c
                .ups
                .get(self.up % self.c.ups.len().max(1))
                .map_or(String::new(), |u| u.ip.to_string())
        ));
        (self.link, self.plain) = (None, None);
        self.up = self.up.wrapping_add(1);
        if self.c.ups.len() < 2 || self.up % self.c.ups.len() == 0 {
            self.down_until = Instant::now() + Duration::from_secs(1)
        }
        self.resend();
    }
    fn resend(&mut self) {
        for i in 0..self.pend.len() {
            if !self.pend[i].tried {
                self.pend[i].tried = true;
                self.transmit(i)
            }
        }
    }
    fn response(&mut self, mut a: Vec<u8>) {
        if a.len() < 12 {
            return;
        }
        let id = u16::from_be_bytes([a[0], a[1]]);
        // the answer must repeat our question byte for byte (names may differ in case)
        let Some(i) = self.pend.iter().position(|p| {
            p.id == id && a.len() >= p.qlen && a[12..p.qlen].eq_ignore_ascii_case(&p.q[12..p.qlen])
        }) else {
            return;
        };
        let p = self.pend.swap_remove(i);
        a[..2].copy_from_slice(&p.orig);
        self.reply(p.from, a, p.qlen);
    }
    fn pump(&mut self) {
        let Some(l) = &mut self.link else { return };
        let r = (|| -> Result<bool> {
            if let Err(e) = l.t.shake() {
                return if e.kind() == ErrorKind::WouldBlock {
                    Ok(true)
                } else {
                    Err(e)
                };
            }
            while !l.out.is_empty() {
                match l.t.write(&l.out) {
                    Ok(n) => {
                        l.out.drain(..n);
                    }
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    Err(e) => return Err(e),
                }
            }
            let mut b = [0u8; 2048];
            loop {
                match l.t.read(&mut b) {
                    Ok(0) => return Ok(false),
                    Ok(n) => l.inb.extend_from_slice(&b[..n]),
                    Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(true),
                    Err(e) => return Err(e),
                }
            }
        })();
        let mut msgs = Vec::new();
        while l.inb.len() >= 2 {
            let n = u16::from_be_bytes([l.inb[0], l.inb[1]]) as usize;
            if l.inb.len() < n + 2 {
                break;
            }
            msgs.push(l.inb[2..n + 2].to_vec());
            l.inb.drain(..n + 2);
        }
        let shook = l.t.ready();
        if !msgs.is_empty() {
            self.heard = Some(Instant::now())
        }
        for m in msgs {
            self.response(m)
        }
        match r {
            Ok(true) => {}
            // servers close idle connections; that is normal and not a reason to change server
            Ok(false) if shook => {
                self.link = None;
                self.resend()
            }
            Ok(false) => self.fail("closed during handshake"),
            Err(e) => self.fail(&e.to_string()),
        }
    }
    fn tick(&mut self) {
        let c = conf(&fs::read_to_string(CONF).unwrap_or_default());
        if c != self.c {
            if c.ups != self.c.ups || c.vpn != self.c.vpn {
                (self.link, self.plain, self.up, self.down_until) = (None, None, 0, Instant::now())
            }
            self.c = c
        }
        self.block.refresh();
        self.retry();
        self.cli.retain(|c| c.t.elapsed() < Duration::from_secs(20));
        let ok = self.link.as_ref().is_some_and(|l| l.t.ready());
        let _ = fs::write(
            "/run/dns/stat",
            format!(
                "{} {} {} {} {}",
                self.total,
                self.blocked,
                self.block.n,
                ok as u8,
                self.heard
                    .map_or(u32::MAX as u64, |t| t.elapsed().as_secs())
            ),
        );
        if self.blocked_dirty {
            self.blocked_dirty = false;
            let mut s = String::new();
            for (ts, cnt, dom) in &self.blocked_log {
                s.push_str(&format!("{ts} {cnt} {dom}\n"));
            }
            let _ = fs::write(BLOCKED_LOG, s);
        }
    }
    fn retry(&mut self) {
        let stuck = self
            .pend
            .iter()
            .any(|p| !p.tried && p.t.elapsed() > Duration::from_millis(2500))
            && self
                .link
                .as_ref()
                .is_none_or(|l| l.since.elapsed() > Duration::from_millis(2500));
        if stuck && !self.c.ups.is_empty() {
            self.fail("no answer")
        }
        while let Some(i) = self
            .pend
            .iter()
            .position(|p| p.t.elapsed() > Duration::from_secs(6))
        {
            let p = self.pend.swap_remove(i);
            let mut a = answer(&p.q, p.qlen, 2, false);
            a[..2].copy_from_slice(&p.orig);
            self.reply(p.from, a, p.qlen)
        }
    }
}

/// `a8 resolve name:port servers`: find the VPN server. It must not go through the tunnel, which is not up yet,
/// so this does not ask our own service, but starts `a8 lookup`, whose packets take the normal way.
pub fn resolve(host: &str, servers: &str) -> Result<()> {
    let (name, port) = crate::conf::hostport(host).ok_or(ErrorKind::InvalidInput)?;
    let ip = match name.parse() {
        Ok(ip) => Some(ip),
        Err(_) => String::from_utf8_lossy(
            &std::process::Command::new("/sbin/a8")
                .args(["lookup", name, servers])
                .stderr(std::process::Stdio::inherit())
                .output()?
                .stdout,
        )
        .trim()
        .parse::<IpAddr>()
        .ok(),
    };
    crate::web::hook(
        "ev",
        &format!(
            "resolved {}\n",
            ip.map_or(String::new(), |ip| SocketAddr::new(ip, port).to_string())
        ),
    )
}
pub const USER: u32 = 101;
const DIRECT: u32 = 103;
/// `a8 lookup name servers`: print the address, without any rights.
pub fn lookup(name: &str, servers: &str) -> Result<()> {
    sys::drop_to(DIRECT)?;
    let mut f = Fwd::new(conf(servers), UdpSocket::bind("127.0.0.1:0")?);
    for ty in [1u8, 28] {
        let mut q = vec![0, 0, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        for l in name.trim_end_matches('.').split('.') {
            q.push(l.len() as u8);
            q.extend(l.bytes())
        }
        q.extend([0, 0, ty, 0, 1]);
        f.query(q, From::Own);
        let end = Instant::now() + Duration::from_secs(8);
        let mut b = [0u8; 4200];
        while f.own.is_none() && Instant::now() < end {
            let mut p = [
                PollFd {
                    fd: f.link.as_ref().map_or(-1, |l| l.t.sock.as_raw_fd()),
                    events: IN
                        | if f
                            .link
                            .as_ref()
                            .is_some_and(|l| l.t.ready() && !l.out.is_empty())
                        {
                            OUT
                        } else {
                            0
                        },
                    revents: 0,
                },
                PollFd {
                    fd: f.plain.as_ref().map_or(-1, |l| l.as_raw_fd()),
                    events: IN,
                    revents: 0,
                },
            ];
            sys::wait(&mut p, 250);
            while let Some(n) = f.plain.as_ref().and_then(|s| s.recv(&mut b).ok()) {
                f.response(b[..n].to_vec())
            }
            f.pump();
            f.retry();
        }
        if let Some(ip) = f.own.take().and_then(|a| address(&a, ty)) {
            println!("{ip}");
            break;
        }
    }
    Ok(())
}
/// First address of the wanted type (1 = IPv4, 28 = IPv6) in an answer.
fn address(a: &[u8], ty: u8) -> Option<IpAddr> {
    // the name of a record ends with a zero byte or with a two byte reference
    let skip = |mut i: usize| -> Option<usize> {
        loop {
            match *a.get(i)? {
                0 => return Some(i + 1),
                n if n >= 0xc0 => return Some(i + 2),
                n => i += n as usize + 1,
            }
        }
    };
    if a.len() < 12 || a[3] & 15 != 0 || a[4..6] != [0, 1] {
        return None;
    }
    let mut i = skip(12)? + 4;
    for _ in 0..u16::from_be_bytes([a[6], a[7]]) {
        i = skip(i)?;
        let h = a.get(i..i + 10)?;
        let n = u16::from_be_bytes([h[8], h[9]]) as usize;
        let d = a.get(i + 10..i + 10 + n)?;
        if h[..4] == [0, ty, 0, 1] {
            return match ty {
                1 => <[u8; 4]>::try_from(d).ok().map(IpAddr::from),
                _ => <[u8; 16]>::try_from(d).ok().map(IpAddr::from),
            };
        }
        i += 10 + n;
    }
    None
}

pub fn main() -> Result<()> {
    let udp = UdpSocket::bind("127.0.0.1:5353")?;
    let tcp = TcpListener::bind("127.0.0.1:5353")?;
    udp.set_nonblocking(true)?;
    tcp.set_nonblocking(true)?;
    sys::drop_to(USER)?;
    let mut f = Fwd::new(conf(&fs::read_to_string(CONF).unwrap_or_default()), udp);
    let mut last = Instant::now() - Duration::from_secs(9);
    let mut b = vec![0u8; 4200];
    loop {
        let mut p = vec![
            PollFd {
                fd: f.udp.as_raw_fd(),
                events: IN,
                revents: 0,
            },
            PollFd {
                fd: tcp.as_raw_fd(),
                events: IN,
                revents: 0,
            },
        ];
        p.push(PollFd {
            fd: f.link.as_ref().map_or(-1, |l| l.t.sock.as_raw_fd()),
            events: IN
                | if f
                    .link
                    .as_ref()
                    .is_some_and(|l| l.t.ready() && !l.out.is_empty())
                {
                    OUT
                } else {
                    0
                },
            revents: 0,
        });
        p.push(PollFd {
            fd: f.plain.as_ref().map_or(-1, |l| l.as_raw_fd()),
            events: IN,
            revents: 0,
        });
        for c in &f.cli {
            p.push(PollFd {
                fd: c.s.as_raw_fd(),
                events: IN,
                revents: 0,
            })
        }
        sys::wait(&mut p, if f.pend.is_empty() { 2000 } else { 500 });
        if last.elapsed() > Duration::from_millis(500) {
            f.tick();
            last = Instant::now()
        }
        for _ in 0..32 {
            match f.udp.recv_from(&mut b) {
                Ok((n, a)) => f.query(b[..n].to_vec(), From::Udp(a)),
                Err(_) => break,
            }
        }
        if let Ok((s, _)) = tcp.accept()
            && f.cli.len() < 16
            && s.set_nonblocking(true).is_ok()
        {
            f.next = f.next.wrapping_add(1);
            f.cli.push(Cli {
                n: f.next,
                s,
                b: Vec::new(),
                t: Instant::now(),
            })
        }
        let mut i = 0;
        while i < f.cli.len() {
            let c = &mut f.cli[i];
            match c.s.read(&mut b) {
                Ok(0) => {
                    f.cli.swap_remove(i);
                    continue;
                }
                Ok(n) => c.b.extend_from_slice(&b[..n]),
                Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                Err(_) => {
                    f.cli.swap_remove(i);
                    continue;
                }
            }
            let id = c.n;
            if c.b.len() >= 2 {
                let n = u16::from_be_bytes([c.b[0], c.b[1]]) as usize;
                if n > 4096 {
                    f.cli.swap_remove(i);
                    continue;
                }
                if c.b.len() >= n + 2 {
                    let q = c.b[2..n + 2].to_vec();
                    c.b.drain(..n + 2);
                    c.t = Instant::now();
                    f.query(q, From::Tcp(id))
                }
            }
            i += 1;
        }
        while let Some(n) = f.plain.as_ref().and_then(|s| s.recv(&mut b).ok()) {
            f.response(b[..n].to_vec())
        }
        f.pump();
    }
}

// --- block list download (separate short-lived process) ---------------------------------------
/// One line of a hosts file, plain domain list or simple ad-block list.
pub fn list_line(l: &str) -> Option<String> {
    let l = l.split('#').next()?.trim();
    if l.is_empty() || l.starts_with('!') || l.starts_with('@') || l.starts_with('[') {
        return None;
    }
    let d = if let Some(r) = l.strip_prefix("||") {
        let (dom, rest) = r.split_once('^')?;
        // Support AdGuard modifiers like $important / $third-party, skip rewrite/badfilter rules
        if !rest.is_empty() {
            if !rest.starts_with('$')
                || rest.contains("badfilter")
                || rest.contains("dnsrewrite")
                || rest.contains("denyallow")
            {
                return None;
            }
        }
        dom
    } else {
        let mut w = l.split_ascii_whitespace();
        let a = w.next()?;
        match w.next() {
            Some(b) if a.parse::<IpAddr>().is_ok() => b,
            None => a,
            _ => return None,
        }
    };
    let d = d.strip_prefix("*.").unwrap_or(d);
    (d.contains('.')
        && d.parse::<IpAddr>().is_err()
        && crate::conf::check(&crate::conf::T::Host, d).is_ok())
    .then(|| d.to_ascii_lowercase())
}
struct Chunked<R> {
    r: R,
    left: usize,
}
impl<R: BufRead> Read for Chunked<R> {
    fn read(&mut self, b: &mut [u8]) -> Result<usize> {
        if self.left == 0 {
            let mut l = String::new();
            self.r.by_ref().take(40).read_line(&mut l)?;
            if l.trim().is_empty() {
                l.clear();
                self.r.by_ref().take(40).read_line(&mut l)?;
            }
            self.left = usize::from_str_radix(l.trim().split(';').next().unwrap_or(""), 16)
                .map_err(|_| std::io::Error::from(ErrorKind::InvalidData))?;
            if self.left == 0 {
                return Ok(0);
            }
        }
        let n = b.len().min(self.left);
        let n = self.r.read(&mut b[..n])?;
        if n == 0 {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        self.left -= n;
        Ok(n)
    }
}
fn fetch(ctx: &Ctx, url: &str, hops: u32, line: &mut dyn FnMut(&str)) -> Result<()> {
    let bad = |s: &str| std::io::Error::other(s.to_string());
    let r = url
        .strip_prefix("https://")
        .ok_or_else(|| bad("not https"))?;
    let (host, path) = r.split_once('/').unwrap_or((r, ""));
    crate::conf::check(&crate::conf::T::Url, url).map_err(bad)?;
    let mut err = bad("no address");
    let s = std::net::ToSocketAddrs::to_socket_addrs(&(host, 443))?
        .take(4)
        .find_map(|a| {
            TcpStream::connect_timeout(&a, Duration::from_secs(8))
                .map_err(|e| err = e)
                .ok()
        });
    let s = s.ok_or(err)?;
    s.set_read_timeout(Some(Duration::from_secs(20)))?;
    s.set_write_timeout(Some(Duration::from_secs(20)))?;
    let mut t = ctx.connect(s, host, None).ok_or_else(|| bad("TLS"))?;
    t.write_all(format!("GET /{path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: router\r\nAccept-Encoding: identity\r\nConnection: close\r\n\r\n").as_bytes())?;
    let mut r = BufReader::with_capacity(4096, t);
    let (mut l, mut code, mut chunked, mut len, mut loc) =
        (String::new(), 0, false, None, String::new());
    for i in 0..100 {
        l.clear();
        r.by_ref().take(4096).read_line(&mut l)?;
        let l = l.trim_end();
        if i == 0 {
            code = l
                .split(' ')
                .nth(1)
                .and_then(|c| c.parse().ok())
                .unwrap_or(0);
            continue;
        }
        if l.is_empty() {
            break;
        }
        if let Some((k, v)) = l.split_once(':') {
            let v = v.trim();
            match k.to_ascii_lowercase().as_str() {
                "transfer-encoding" => chunked = v.eq_ignore_ascii_case("chunked"),
                "content-length" => len = v.parse::<u64>().ok(),
                "location" => loc = v.into(),
                _ => {}
            }
        }
    }
    if (301..=308).contains(&code) && hops > 0 {
        drop(r);
        return fetch(
            ctx,
            &if loc.starts_with('/') {
                format!("https://{host}{loc}")
            } else {
                loc
            },
            hops - 1,
            line,
        );
    }
    if code != 200 {
        return Err(bad(&format!("server answered {code}")));
    }
    let body: Box<dyn Read> = if chunked {
        Box::new(Chunked { r, left: 0 })
    } else {
        Box::new(r.take(len.unwrap_or(32 << 20)))
    };
    let mut b = BufReader::with_capacity(4096, body);
    let (mut v, mut seen) = (Vec::new(), 0);
    loop {
        v.clear();
        let n = b.by_ref().take(1024).read_until(b'\n', &mut v)?;
        if n == 0 {
            break;
        }
        seen += n as u64;
        if let Ok(s) = std::str::from_utf8(&v) {
            line(s)
        }
    }
    if len.is_some_and(|l| l != seen) {
        return Err(bad("download was cut short"));
    }
    Ok(())
}
/// `a8 ddnsget [wan_ip]`: reads secret HTTPS URL from stdin so it never appears in /proc/*/cmdline.
pub fn ddnsget(args: &[String]) -> Result<()> {
    sys::drop_to(USER)?;
    let mut raw = String::new();
    std::io::stdin().lock().take(256).read_line(&mut raw)?;
    let raw = raw.trim();
    if raw.is_empty() {
        return Err(ErrorKind::InvalidInput.into());
    }
    let url = if let Some(ip) = args.first() {
        raw.replace("%IP%", ip)
    } else {
        raw.to_string()
    };
    let ctx = Ctx::client().ok_or(ErrorKind::Other)?;
    let mut first = String::new();
    match fetch(&ctx, &url, 3, &mut |l| {
        if first.is_empty() {
            let t = l.trim();
            if !t.is_empty() {
                first = t.chars().take(80).collect();
            }
        }
    }) {
        Ok(()) => {
            crate::log(&format!(
                "DDNS updated{}",
                if first.is_empty() {
                    String::new()
                } else {
                    format!(": {first}")
                }
            ));
            Ok(())
        }
        Err(e) => {
            crate::log(&format!("DDNS update failed: {e}"));
            Err(e)
        }
    }
}
/// `a8 blockget max url...`: download, hash, sort, publish.
pub fn blockget(args: &[String]) -> Result<()> {
    sys::drop_to(USER)?;
    let max: usize = args.first().and_then(|a| a.parse().ok()).unwrap_or(100_000);
    let ctx = Ctx::client().ok_or(ErrorKind::Other)?;
    let (mut v, mut over): (Vec<[u8; HASH]>, usize) = (Vec::new(), 0);
    let mut hosts = BTreeSet::new();
    for u in &args[1..] {
        hosts.insert(u);
        let r = fetch(&ctx, u, 3, &mut |l| {
            if let Some(d) = list_line(l) {
                if v.len() < max {
                    if v.len() == v.capacity() {
                        v.reserve_exact(16384)
                    }
                    v.push(hash(&d))
                } else {
                    over += 1
                }
            }
        });
        if let Err(e) = r {
            crate::log(&format!("block list {u}: {e}; keeping the old list"));
            return Err(e);
        }
    }
    v.sort_unstable();
    v.dedup();
    fs::write(format!("{LIST}.new"), v.as_flattened())?;
    fs::rename(format!("{LIST}.new"), LIST)?;
    crate::log(&format!(
        "block list: {} names loaded{}",
        v.len(),
        if over > 0 {
            format!(", {over} left out (memory limit)")
        } else {
            String::new()
        }
    ));
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names() {
        let mut q = vec![0, 1, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 3];
        q.extend(b"WwW");
        q.push(7);
        q.extend(b"example");
        q.push(3);
        q.extend(b"com");
        q.extend([0, 0, 1, 0, 1]);
        assert_eq!(question(&q).unwrap(), ("www.example.com".into(), q.len()));
        for n in 0..q.len() {
            assert!(question(&q[..n]).is_none())
        }
        q[12] = 0xc0;
        assert!(question(&q).is_none());
        assert_eq!(suffixes("a.b.c").collect::<Vec<_>>(), ["a.b.c", "b.c", "c"]);
    }
    #[test]
    fn addresses() {
        let mut a = vec![
            0, 1, 0x81, 0x80, 0, 1, 0, 2, 0, 0, 0, 0, 1, b'v', 2, b'e', b'x', 0, 0, 1, 0, 1,
        ];
        a.extend([0xc0, 12, 0, 5, 0, 1, 0, 0, 0, 60, 0, 4, 1, b'w', 0xc0, 14]); // an alias first
        a.extend([
            1, b'w', 0xc0, 14, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 192, 0, 2, 7,
        ]);
        assert_eq!(address(&a, 1), Some("192.0.2.7".parse().unwrap()));
        assert_eq!(address(&a, 28), None);
        for n in 0..a.len() {
            assert_eq!(address(&a[..n], 1), None)
        }
        a[3] = 0x83;
        assert_eq!(address(&a, 1), None);
    }
    #[test]
    fn lines() {
        for (l, w) in [
            ("0.0.0.0 Ads.Example.com # x", Some("ads.example.com")),
            ("||ads.example.com^", Some("ads.example.com")),
            ("*.x.org", Some("x.org")),
            ("plain.example", Some("plain.example")),
            ("# c", None),
            ("! c", None),
            ("@@||ok.com^", None),
            ("0.0.0.0 0.0.0.0", None),
            ("localhost", None),
            ("||a.com^$third-party", Some("a.com")),
            ("||a.com^$badfilter", None),
            ("||a.com^$dnsrewrite=NOERROR", None),
            ("a b c", None),
        ] {
            assert_eq!(list_line(l).as_deref(), w, "{l}")
        }
    }
}
