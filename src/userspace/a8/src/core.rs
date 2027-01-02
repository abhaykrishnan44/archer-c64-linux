// SPDX-License-Identifier: GPL-2.0-or-later
//! The core process: owns the settings, the network state and all other programs.
//! The web server and the DHCP/PPP hooks talk to it over one unix socket.
use crate::conf::{self, Conf, K, MASK};
use crate::flash::{self, Store};
use crate::json::{self, Obj};
use crate::net::{Addr, Net, Way, Who, sysctl};
use crate::nft;
use crate::svc::{self, Radio, Running, Wan};
use crate::sys::{self, IN, PollFd};
use crate::wg::{Peer, Wg};
use std::collections::VecDeque;
use std::fs::{self, File};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{ErrorKind, Read, Result, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixDatagram, UnixListener, UnixStream};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

const VERSION: &str = match option_env!("A8_VERSION") {
    Some(v) => v,
    None => "dev",
};
const fn env_on(v: Option<&'static str>) -> bool {
    match v {
        Some(s) => !matches!(s.as_bytes(), b"0"),
        None => true,
    }
}
const WITH_SQM: bool = env_on(option_env!("A8_WITH_SQM"));
const WITH_WG: bool = env_on(option_env!("A8_WITH_WG"));
const WITH_PPPOE: bool = env_on(option_env!("A8_WITH_PPPOE"));
const WITH_SSH: bool = env_on(option_env!("A8_WITH_SSH"));
const WITH_IPV6: bool = env_on(option_env!("A8_WITH_IPV6"));
const WITH_ROAMING: bool = env_on(option_env!("A8_WITH_ROAMING"));
const PROF_KEYS: &[&str] = &[
    "sys.mode",
    "ap.proto",
    "lan.ip",
    "ap.gw",
    "ap.dns",
    "aux.on",
    "aux.port",
    "aux.ip",
    "aux.masq",
    "aux.alias",
    "aux.target",
    "uplink.on",
    "uplink.band",
    "uplink.ssid",
    "uplink.key",
    "wifi.ssid",
    "wifi.ssid5",
    "wifi.key",
    "wifi.sec",
    "wifi.country",
    "wifi.roam",
    "wifi.md",
    "wifi.ft_ds",
    "wifi.usteer",
    "wifi.usteer_ssid",
    "iot.on",
    "iot.ssid",
    "iot.key",
];
/// Seconds since 1970 when this firmware was built: the clock never starts earlier than this.
fn built() -> i64 {
    option_env!("A8_BUILD_TIME")
        .and_then(|t| t.parse().ok())
        .unwrap_or(1_798_070_400)
}
fn now() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}
const LOG_MAX: usize = 24 * 1024;
/// Routine chatter that would push useful lines out of the small log.
const QUIET: &[&str] = &[
    "broadcasting discover",
    "broadcasting select",
    "sending renew",
    "DHCPDISCOVER(",
    "DHCPOFFER(",
    "DHCPREQUEST(",
    "compile time options",
    "cleared cache",
    "using only locally",
    "sockets bound exclusively",
    "interface state",
    "rfkill",
    "CTRL-EVENT-SCAN",
    "CTRL-EVENT-REGDOM",
    "CTRL-EVENT-SUBNET",
    "NETWORK-NOT-FOUND",
    "Trying to ",
    "Associated with",
    "nl80211: kernel reports",
];
const FOREVER: u32 = u32::MAX;
const HELD: &str = "kept off, because the router restarted while the radio was being started";

type Reply = (u16, String, String);
fn ok(b: String) -> Reply {
    (200, "-".into(), b)
}
fn done() -> Reply {
    ok("{}".into())
}
fn err(c: u16, m: &str) -> Reply {
    let mut o = Obj::new();
    o.s("error", m);
    (c, "-".into(), o.end())
}

#[derive(Default)]
struct V4 {
    ip: Option<(Ipv4Addr, u8)>,
    gw: Option<Ipv4Addr>,
    dns: Vec<IpAddr>,
    ntp: Vec<IpAddr>,
    mtu: u32,
    up: Option<Instant>,
    clash: bool,
}
struct V6 {
    at: Instant,
    addrs: Vec<Addr>,
    prefixes: Vec<Addr>,
    gws: Vec<Ipv6Addr>,
    dns: Vec<IpAddr>,
}
struct Sess {
    tok: [u8; 32],
    ip: String,
    seen: Instant,
    born: Instant,
}
struct Try {
    ip: String,
    n: u32,
    at: Instant,
}
/// `net`: a public time server answered since the address came, `miss`: questions in a row without an answer.
/// `vote`: a time that is far from ours, and waits for a second server to say the same.
struct Clock {
    at: Instant,
    net: bool,
    miss: u32,
    synced: bool,
    next: Instant,
    wait: u64,
    idx: usize,
    sock: Option<(UdpSocket, [u8; 8])>,
    vote: Option<Vote>,
    ntp_ips: Vec<IpAddr>,
    ntp_at: Option<Instant>,
}
struct Vote {
    from: IpAddr,
    t: i64,
    at: Instant,
}
/// The client that brings the internet over Wi-Fi: what it told us last.
#[derive(Default)]
struct Join {
    on: bool,
    chan: u32,
    state: String,
    why: &'static str,
    phy: Option<u32>,
    wds: bool,
}
/// Joined to the Wi-Fi that brings the internet, but nothing answers there: since when, and what was tried.
#[derive(Default)]
struct Deaf {
    since: Option<Instant>,
    tried: u32,
    /** the internet has worked since the start */
    worked: bool,
}
#[derive(Clone, Copy, PartialEq, Debug)]
enum Cure {
    Wifi,
    Router,
}
/// What to do after so many seconds of silence. The whole router restarts only where the connection has worked since the
/// last start, so a dead router next door costs one restart and not one after the other.
fn cure(secs: u64, tried: u32, worked: bool) -> Option<Cure> {
    let due = match tried {
        0 => 30,
        1 => 120,
        2 => 300,
        n => 1800 * (n as u64 - 2),
    };
    (secs >= due).then_some(if tried == 2 && worked {
        Cure::Router
    } else {
        Cure::Wifi
    })
}
/// The kernel's list of neighbours: did this router fail to answer when it was last asked for its hardware address?
fn silent(arp: &str, gw: Ipv4Addr, dev: &str) -> bool {
    let gw = gw.to_string();
    arp.lines().any(|l| {
        let w: Vec<&str> = l.split_whitespace().collect();
        w.len() == 6 && w[0] == gw && w[5] == dev && w[2] == "0x0"
    })
}
#[derive(Clone, Copy, PartialEq)]
enum Later {
    Reboot,
    Factory,
    Flash,
}

struct Core {
    c: Conf,
    store: Store,
    dirty: bool,
    net: Net,
    run: Vec<Running>,
    once: Vec<(Child, &'static str)>,
    phys: String,
    ports: Vec<String>,
    mac: [u8; 6],
    pin: Option<String>,
    radios: Vec<Radio>,
    v4: V4,
    v6: V6,
    ppp6: bool,
    carrier: bool,
    since: Instant,
    go6: bool,
    image_at: Instant,
    sess: Vec<Sess>,
    tries: Vec<Try>,
    wrong: (u32, Instant),
    known: Vec<String>, // addresses that have logged in since the start, the latest last
    fence: Option<Option<(Ipv4Addr, u8)>>,
    log: VecDeque<String>,
    log_size: usize,
    pipe: Option<std::io::PipeWriter>,
    clock: Clock,
    far: Option<Ipv4Addr>, // our address in the management tunnel, once it is there
    cpu: (Option<(u64, u64)>, u8),
    cpu_hist: VecDeque<u8>,
    rate_prev: Option<(u64, u64, Instant)>,
    rate_hist: VecDeque<(u64, u64)>,
    cpu_at: Instant,
    vpn_ep: Option<SocketAddr>,
    vpn_try: Option<Instant>,
    proven: bool,
    sig: [u64; 4],
    image: Option<File>,
    later: Option<(Later, Instant)>,
    wifi: String,
    wifi_at: Instant,
    lists: Option<Instant>,
    lists_ok: bool,
    ddns_at: Option<Instant>,
    ddns_ok: bool,
    ddns_ip: Option<Ipv4Addr>,
    ddns_sent_ip: Option<Ipv4Addr>,
    last_cron_min: u64,
    boot: Instant,
    fw_error: bool,
    button: Option<Instant>,
    apply: Option<Instant>,
    dog: Option<File>,
    usteer: crate::usteer::Usteer,
    test: Option<u64>,
    contact: bool,
    join: Join,
    deaf: Deaf,
    prove: Option<Instant>,
    noradio: bool,
    lamps: [u8; 6],
    lamp_dev: [String; 6],
    boot_done: Option<Instant>,
    /** own networks on the air: 2.4, 5 GHz */
    air: [bool; 2],
}
fn sig(x: &impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    x.hash(&mut h);
    h.finish()
}
fn ips(s: Option<&str>) -> Vec<IpAddr> {
    s.unwrap_or("")
        .split(' ')
        .filter_map(|x| x.parse().ok())
        .filter(|a: &IpAddr| !a.is_unspecified() && !a.is_loopback() && !a.is_multicast())
        .take(4)
        .collect()
}
fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}
fn mac_s(m: &[u8; 6]) -> String {
    m.iter()
        .map(|x| format!("{x:02x}"))
        .collect::<Vec<_>>()
        .join(":")
}
/// "addr/len,preferred,valid ..." as odhcp6c prints it.
fn v6list(s: Option<&str>) -> Vec<Addr> {
    s.unwrap_or("")
        .split(' ')
        .filter_map(|x| {
            let mut p = x.split(',');
            let (ip, len) = conf::cidr(p.next()?)?;
            if !ip.is_ipv6() {
                return None;
            }
            let pref = p.next()?.parse().ok()?;
            Some(Addr {
                ip,
                len,
                pref,
                valid: p.next()?.parse().ok()?,
            })
        })
        .filter(|a| a.valid > 0)
        .take(8)
        .collect()
}
/// The n-th /64 inside a delegated prefix.
fn subnet(p: &Addr, n: u32) -> Option<Ipv6Addr> {
    let IpAddr::V6(a) = p.ip else { return None };
    if p.len > 64 || p.len < 16 || (p.len >= 33 && n as u64 >= 1 << (64 - p.len)) {
        return None;
    }
    let net = u128::from(a) & (u128::MAX << (128 - p.len as u32));
    Some((net | (n as u128) << 64).into())
}
fn der(tag: u8, b: &[u8]) -> Vec<u8> {
    let mut v = vec![tag, b.len() as u8];
    v.extend_from_slice(b);
    v
}
fn pwhash(pw: &str) -> String {
    let s = sys::random::<16>();
    format!(
        "{}{}",
        conf::b64(&s),
        conf::b64(&sys::argon2(pw.as_bytes(), &s))
    )
}
fn pwcheck(h: &str, pw: &str) -> bool {
    let (s, d) = (
        h.get(..24)
            .and_then(conf::unb64)
            .and_then(|s| <[u8; 16]>::try_from(s).ok()),
        h.get(24..).and_then(conf::key32),
    );
    match (s, d) {
        (Some(s), Some(d)) => sys::same(&sys::argon2(pw.as_bytes(), &s), &d),
        _ => false,
    }
}
fn weak(pw: &str, pin: Option<&str>) -> Option<&'static str> {
    let l = pw.to_lowercase();
    if pw.chars().count() < 10 {
        return Some("use at least 10 characters");
    }
    if pw.len() > 128 || pw.chars().any(char::is_control) {
        return Some("that password contains characters that cannot be used");
    }
    let distinct = l.chars().collect::<std::collections::BTreeSet<_>>().len();
    if distinct < 5
        || [
            "password",
            "12345678",
            "qwerty",
            "administrator",
            "letmein",
            "tplink",
            "archer",
        ]
        .iter()
        .any(|w| l.contains(w))
        || pin.is_some_and(|p| l.contains(p))
    {
        return Some("that password is too easy to guess");
    }
    None
}

/// One setting as it comes from the page.
fn change(n: &mut Conf, k: &str, v: &str) -> std::result::Result<(), Reply> {
    match conf::find(k) {
        None => Err(err(
            400,
            &format!("unknown setting {}", k.chars().take(40).collect::<String>()),
        )),
        Some(d) if d.k == K::Internal => Err(err(403, "that setting cannot be changed here")),
        Some(d) if d.k == K::Secret && v == MASK => Ok(()),
        _ => n.set(k, v).map_err(|m| err(400, &m)),
    }
}

impl Core {
    fn logs(&mut self, s: &str) {
        let s: String = s
            .trim_end()
            .chars()
            .filter(|c| !c.is_control())
            .take(300)
            .collect();
        if s.is_empty()
            || QUIET.iter().any(|q| s.contains(q))
            || self
                .log
                .back()
                .and_then(|l| l.split_once(' '))
                .is_some_and(|l| l.1 == s)
        {
            return;
        }
        let l = format!(
            "{} {s}",
            if self.clock.synced {
                now()
            } else {
                -(self.boot.elapsed().as_secs() as i64) - 1
            }
        );
        self.log_size += l.len();
        self.log.push_back(l);
        while self.log_size > LOG_MAX {
            match self.log.pop_front() {
                Some(l) => self.log_size -= l.len(),
                None => break,
            }
        }
    }
    /// The client says on its output why a connection failed.
    fn heard(&mut self, l: &str) {
        if !l.contains("CTRL-EVENT-") {
            return;
        }
        if l.contains("reason=WRONG_KEY") || l.contains("reason=AUTH_FAILED") {
            self.join.why = "the password was refused"
        } else if l.contains("ASSOC-REJECT")
            || l.contains("AUTH-REJECT")
            || l.contains("reason=CONN_FAILED")
        {
            self.join.why = "the network refuses the connection"
        }
    }
    fn save(&mut self) -> std::result::Result<(), String> {
        self.dirty = false;
        let t = self.c.text();
        self.store.save(&t).map_err(|e| {
            self.logs(&format!("settings could not be saved: {e}"));
            "the settings could not be saved to flash".to_string()
        })
    }

    // --- network ---------------------------------------------------------------------------------
    fn detect(&mut self) {
        let l = self.net.links();
        let has = |n: &str| l.iter().any(|l| l.name == n);
        if has("wan") {
            // DSA switch ports
            self.phys = "wan".into();
            self.ports = l
                .iter()
                .filter(|l| l.name.starts_with("lan"))
                .map(|l| l.name.clone())
                .collect();
            for l in l.iter().filter(|l| l.name.starts_with("eth")) {
                let _ = self.net.up(l.idx, true);
            } // CPU port first
        } else {
            self.phys = "eth0".into();
            self.ports = l
                .iter()
                .filter(|l| l.name.starts_with("eth") && l.name != "eth0")
                .map(|l| l.name.clone())
                .collect();
        }
        let (mac, pin) = flash::profile();
        self.mac = mac
            .or_else(|| {
                l.iter()
                    .find(|l| Some(&l.name) == self.ports.first())
                    .map(|l| l.mac)
            })
            .unwrap_or([2, 0xa8, 0, 0, 0, 1]);
        self.pin = pin;
    }
    /// Which wireless interface serves which band. Called when the radio helper reports success.
    fn find_radios(&mut self) {
        let all = crate::radio::list();
        let two = all.iter().position(|p| !p.two.is_empty());
        let five = all
            .iter()
            .enumerate()
            .position(|(i, p)| Some(i) != two && !p.five.is_empty());
        self.radios.clear();
        self.stop_once("channel2");
        self.stop_once("channel5");
        if let Some(p) = two.map(|i| &all[i]) {
            let chans: Vec<u32> = p.two.iter().copied().filter(|c| *c < 12).collect();
            self.radios.push(Radio {
                dev: p.dev.clone(),
                phy: p.phy,
                five: false,
                auto: None,
                since: None,
                sta_chans: chans.clone(),
                chans,
            })
        }
        if let Some(p) = five.map(|i| &all[i]) {
            self.radios.push(Radio {
                dev: p.dev.clone(),
                phy: p.phy,
                five: true,
                auto: None,
                since: None,
                chans: p
                    .five
                    .iter()
                    .copied()
                    .filter(|c| matches!(c, 36..=64 | 100..=144 | 149..=165))
                    .collect(),
                sta_chans: p.sta_five.clone(),
            })
        }
        self.apply_txpower();
        for (i, r) in self.radios.iter().enumerate() {
            let (d, m) = (r.dev.clone(), self.ap_mac(i as u8));
            if let Some(l) = self.net.link(&d)
                && !l.up
            {
                let _ = self.net.mac(l.idx, &m);
            }
        }
        self.wifi = if self.radios.is_empty() {
            "no radio was found".into()
        } else {
            String::new()
        };
        if !self.radios.iter().any(|r| r.five) && !self.radios.is_empty() {
            self.logs("Wi-Fi: 5 GHz did not start or no channel is allowed; 2.4 GHz only")
        }
    }
    /// "Automatic": the channels are measured first, by a separate process, and the access point starts when it reports.
    fn stop_once(&mut self, name: &str) {
        self.once.retain_mut(|(c, n)| {
            if *n == name {
                let _ = c.kill();
                let _ = c.wait();
                false
            } else {
                true
            }
        })
    }
    fn measure(&mut self) {
        let list = |v: &[u32]| v.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
        for i in 0..self.radios.len() {
            let r = &self.radios[i];
            let (want, name) = (
                r.measure(&self.c, self.pin.as_deref()),
                if r.five { "channel5" } else { "channel2" },
            );
            if want == r.since.is_some() {
                continue;
            }
            let argv = vec![
                "/sbin/a8".into(),
                "channel".into(),
                r.dev.clone(),
                self.c
                    .get(if r.five { "wifi.width5" } else { "wifi.width2" })
                    .into(),
                list(&r.choices()),
                list(&r.chans),
            ];
            self.radios[i].since = want.then(Instant::now);
            if want {
                self.spawn(argv, name, 300)
            } else {
                self.stop_once(name)
            }
        }
    }
    fn measured(&mut self, dev: &str, ch: u32, why: &str) {
        let odd = self.mac[5] as usize % 2;
        let Some(r) = self
            .radios
            .iter_mut()
            .find(|r| r.dev == dev && r.since.is_some())
        else {
            return;
        };
        let band = if r.five { "5 GHz" } else { "2.4 GHz" };
        let ok = r.chans.contains(&ch);
        let ch = if ok {
            ch
        } else if r.five {
            36
        } else {
            [6, 11][odd]
        };
        (r.auto, r.since) = (Some(ch), None);
        let m = if ok {
            format!("Wi-Fi {band}: automatic channel {ch} ({why})")
        } else {
            format!("Wi-Fi {band}: the channels could not be measured ({why}); using {ch}")
        };
        self.logs(&m);
        self.services();
    }
    /// Start the driver in a separate process, so that nothing else waits for it.
    fn apply_txpower(&mut self) {
        let mut errs = Vec::new();
        for r in &self.radios {
            let dbm = self.c.num(if r.five { "wifi.txp5" } else { "wifi.txp2" });
            if let Err(e) = crate::radio::set_txpower(r.phy, dbm) {
                errs.push(format!("{} txpower ({dbm} dBm): {e}", r.dev));
            }
        }
        for msg in errs {
            self.logs(&msg);
        }
    }
    fn start_wifi(&mut self) {
        if !self.c.on("wifi.radio") || self.noradio {
            self.wifi = "switched off".into();
            return;
        }
        // The last start with exactly this firmware and these radio duties never got as far as "it works": do not try again by itself.
        if self.c.get("radio.state") == format!("try {}", self.duty()) {
            self.wifi = HELD.into();
            self.logs("Wi-Fi: not started, because the last start of the radio ended in a restart");
            return;
        }
        self.guard();
        self.wifi = "starting".into();
        self.wifi_at = Instant::now();
        self.spawn(
            vec![
                "/sbin/a8".into(),
                "radio".into(),
                self.c.get("wifi.country").into(),
            ],
            "radio",
            300,
        )
    }
    /// Names this firmware and what it asks of the radio.
    fn duty(&self) -> String {
        format!(
            "{:016x}",
            sig(&(
                VERSION,
                built(),
                fs::read_to_string("/proc/version").unwrap_or_default(),
                self.up(),
                self.c.get("uplink.band")
            ))
        )
    }
    /// Before the radio does something for the first time: leave a note on the flash chip. If the router dies now, the next
    /// start finds the note and leaves the radio off. `tick` replaces it once everything has run for a minute.
    fn guard(&mut self) {
        let d = self.duty();
        if self.c.get("radio.state") == format!("ok {d}") {
            return;
        }
        let _ = self.c.set("radio.state", &format!("try {d}"));
        let _ = self.save();
        self.prove = Some(Instant::now());
    }
    fn mac_plus(&self, n: u8) -> [u8; 6] {
        let mut m = self.mac;
        let v = u32::from_be_bytes([0, m[3], m[4], m[5]])
            .wrapping_add(n as u32)
            .to_be_bytes();
        m[3..].copy_from_slice(&v[1..]);
        m
    }
    /// Address of an access point: marked as locally made, and even, because hostapd gives the guest network the next one.
    fn ap_mac(&self, n: u8) -> [u8; 6] {
        let mut m = self.mac;
        m[0] = (m[0] & 0xfc | 2) ^ ((n + 1) << 4);
        m[5] &= 0xfe;
        m
    }
    /// Interface below IP: the port itself or a VLAN on it.
    fn l2(&self) -> &str {
        if self.c.num("wan.vlan") > 0 && !self.up() {
            "wanvlan"
        } else {
            self.port()
        }
    }
    /// Is this unit acting as a Dumb AP (Ethernet bridge on the main router's LAN)?
    fn ap_mode(&self) -> bool {
        self.c.get("sys.mode") == "ap" && self.ready()
    }
    /// True L2 WDS / 4addr wireless extender (bridged into br-lan, no NAT or double DHCP).
    fn wds_mode(&self) -> bool {
        self.ap_mode() && self.c.on("uplink.on") && self.c.on("uplink.wds")
    }
    /// Does the internet come in over Wi-Fi (either routed repeater or L2 WDS extender)?
    fn up(&self) -> bool {
        (!self.ap_mode() && self.c.on("uplink.on") || self.wds_mode()) && self.ready()
    }
    /// What stands in for the internet port.
    fn port(&self) -> &str {
        if self.up() { "uplink" } else { &self.phys }
    }
    /// The client's interface: there while it is wanted and its radio runs, on the radio of the chosen band.
    fn uplink(&mut self) {
        let five = self.c.get("uplink.band") == "5";
        let wds = self.wds_mode();
        let r = self
            .radios
            .iter()
            .find(|r| r.five == five)
            .filter(|_| self.up())
            .map(|r| r.phy);
        let link = self.net.link("uplink");
        let mac = self.up_mac();
        if let Some(l) = &link
            && (r != self.join.phy || r.is_none() || l.mac != mac || self.join.wds != wds)
        {
            let _ = self.net.master(l.idx, 0);
            crate::radio::remove(l.idx);
            self.join = Join::default()
        } else if let Some(l) = &link {
            if wds
                && let Some(br) = self.net.link("br-lan").map(|x| x.idx)
            {
                let _ = self.net.master(l.idx, br);
            }
            return;
        }
        let Some(p) = r else { return };
        sysctl("net/ipv4/conf/default/arp_ignore", "1");
        match crate::radio::station_wds(p, "uplink", &mac, wds) {
            Ok(()) => {
                self.join = Join {
                    phy: r,
                    wds,
                    ..Default::default()
                };
                if let Some(l) = self.net.link("uplink") {
                    if wds
                        && let Some(br) = self.net.link("br-lan").map(|x| x.idx)
                    {
                        let _ = self.net.master(l.idx, br);
                    }
                    let _ = self.net.up(l.idx, true);
                }
            }
            Err(e) => self.logs(&format!("Wi-Fi: no client interface for the internet: {e}")),
        }
    }
    fn up_mac(&self) -> [u8; 6] {
        conf::mac(self.c.get("wan.mac")).unwrap_or_else(|| self.ap_mac(2))
    }
    // --- front lights -----
    /// 0 off, 1 on, 2 slow blinking, 3 blinking. Written only when it changes; a write that failed is tried again.
    fn lamp(&mut self, i: usize, mode: u8) {
        self.lamp_on(i, mode, "");
    }
    fn lamp_on(&mut self, i: usize, mode: u8, dev: &str) {
        let is_act = mode == 4 || mode == 5;
        if self.lamps[i] == mode && (!is_act || self.lamp_dev[i] == dev) {
            return;
        }
        let p = format!(
            "/sys/class/leds/{}",
            [
                "green:power",
                "green:wlan2g",
                "green:wlan5g",
                "green:lan",
                "green:wan",
                "orange:wan"
            ][i]
        );
        let w = |f: &str, v: &str| fs::write(format!("{p}/{f}"), v);
        let r = if mode < 2 {
            w("trigger", "none").and_then(|_| w("brightness", if mode == 1 { "1" } else { "0" }))
        } else if is_act {
            // mode 4 = ON when idle (blink OFF on traffic); mode 5 = inverted (OFF when idle, blink ON on traffic)
            let link = if mode == 5 { "0" } else { "1" };
            w("trigger", "netdev")
                .and_then(|_| w("device_name", dev))
                .and_then(|_| w("link", link))
                .and_then(|_| w("tx", "1"))
                .and_then(|_| w("rx", "1"))
                .map(|_| {
                    let _ = w("interval", "50");
                })
        } else {
            let t = if mode == 2 { "1000" } else { "250" };
            w("trigger", "timer")
                .and_then(|_| w("delay_on", t))
                .and_then(|_| w("delay_off", t))
        };
        if r.is_ok() {
            self.lamps[i] = mode;
            self.lamp_dev[i] = if is_act {
                dev.to_string()
            } else {
                String::new()
            };
        } else {
            self.lamps[i] = 9;
            self.lamp_dev[i].clear();
        }
    }
    /// What each light should say, taken from what really runs.
    fn lights(&mut self) {
        let links = self.net.links();
        let run = |k: &Self, n: &str| k.run.iter().any(|r| r.spec.name == n && r.pid().is_some());
        let radio = |k: &Self, five: bool| {
            if k.up() && (k.c.get("uplink.band") == "5") == five {
                if k.join.on {
                    1
                } else if k.join.phy.is_some()
                    && links.iter().any(|l| l.name == "uplink" && l.up)
                    && run(k, "uplink")
                {
                    2
                } else {
                    0
                }
            } else {
                k.air[five as usize] as u8
            }
        };
        let (w2, w5) = (radio(self, false), radio(self, true));
        let lan = self
            .ports
            .iter()
            .any(|p| links.iter().any(|l| l.name == *p && l.carrier));
        let ready = run(self, "web")
            && (self.ap_mode() || run(self, "dnsmasq"))
            && self.wifi != "starting";
        let good = self.carrier && self.online();
        // Progressive 5-LED boot loading bar: power -> wlan2g -> wlan5g -> lan -> wan.
        // Strictly owns all LEDs until boot finishes, holds all 5 on for 2 s, then hands off to led.* settings.
        if let Some(done_at) = self.boot_done {
            if done_at.elapsed() < Duration::from_secs(2) {
                return;
            }
        } else if self.boot.elapsed() < Duration::from_secs(90) {
            let mut stage: usize = 1;
            if !self.ports.is_empty() {
                stage = 2;
            }
            if stage >= 2 && links.iter().any(|l| l.name == "br-lan") {
                stage = 3;
            }
            if stage >= 3 && ready {
                stage = 4;
            }
            if stage >= 4
                && (self.air[0]
                    || self.air[1]
                    || self.join.on
                    || self.radios.is_empty()
                    || self.noradio)
            {
                stage = 5;
                self.boot_done = Some(Instant::now());
            }
            for i in 0..5 {
                self.lamp_on(i, u8::from(i < stage), "");
            }
            self.lamp_on(5, 0, "");
            return;
        } else {
            self.boot_done = Some(Instant::now() - Duration::from_secs(5));
        }
        let all_on = self.c.on("led.on");
        let act_mode = if self.c.on("led.act_inv") { 5 } else { 4 };
        let ov = |key: &str, auto_mode: u8| -> u8 {
            if !all_on {
                return 0;
            }
            match self.c.get(key) {
                "on" => 1,
                "off" => 0,
                "activity" => act_mode,
                _ => auto_mode,
            }
        };
        let (m0, m1, m2, m3) = (
            ov("led.power", if ready { 1 } else { 3 }),
            ov("led.wlan2g", w2),
            ov("led.wlan5g", w5),
            ov("led.lan", lan as u8),
        );
        let wan_mode = if !all_on {
            "off"
        } else {
            self.c.get("led.wan")
        };
        let (m4, m5) = match wan_mode {
            "off" => (0, 0),
            "on" => (1, 0),
            "activity" => (act_mode, 0),
            _ => {
                let other = self.carrier && !good;
                if good { (1, 0) } else { (0, other as u8) }
            }
        };
        let w2_dev = if self.up() && self.c.get("uplink.band") != "5" {
            "uplink"
        } else {
            "wlan0"
        };
        let w5_dev = if self.up() && self.c.get("uplink.band") == "5" {
            "uplink"
        } else {
            "wlan1"
        };
        let wan_dev = if self.ap_mode() {
            "br-lan".to_string()
        } else if self.up() {
            "uplink".to_string()
        } else {
            self.phys.clone()
        };
        self.lamp_on(0, m0, "");
        self.lamp_on(1, m1, w2_dev);
        self.lamp_on(2, m2, w5_dev);
        self.lamp_on(3, m3, "br-lan");
        // WAN LED pair: turn off the inactive color first
        if m4 == 1 || m4 == 4 || m4 == 5 {
            self.lamp_on(5, 0, "");
            self.lamp_on(4, m4, &wan_dev);
        } else {
            self.lamp_on(4, 0, "");
            self.lamp_on(5, m5, "");
        }
    }
    /// Does the internet work, not just the connection to the next router? A public time server is asked once a minute;
    /// where those do not answer, a fresh answer over the encrypted connection to a name server is the proof. An open
    /// connection alone is none: it looks the same when everything behind the next router is dead.
    fn online(&self) -> bool {
        let addr = self.v4.ip.is_some() && !self.v4.clash || !self.v6.gws.is_empty();
        let c = &self.clock;
        addr && (c.net && c.miss < 3
            || self
                .named()
                .is_some_and(|age| age < c.at.elapsed().as_secs().min(75)))
    }
    /// Seconds since the last answer over the encrypted connection to a name server.
    fn named(&self) -> Option<u64> {
        self.run.iter().find(|r| r.spec.name == "dns")?.pid()?;
        fs::read_to_string("/run/dns/stat")
            .ok()?
            .rsplit(' ')
            .next()?
            .parse()
            .ok()
    }
    /// The internet side changed: prove again that it works.
    fn recheck(&mut self) {
        self.clock.at = Instant::now();
        (
            self.clock.net,
            self.clock.miss,
            self.clock.sock,
            self.clock.next,
            self.clock.wait,
        ) = (false, 0, None, Instant::now(), 4)
    }
    /// Ask the client program how it is doing.
    fn poll(&mut self) -> bool {
        if !self.up() {
            return false;
        }
        let t = ctl("/run/uplink", "uplink", "STATUS").unwrap_or_default();
        let g = |k: &str| t.lines().find_map(|l| l.strip_prefix(k)).unwrap_or("");
        let on = g("wpa_state=") == "COMPLETED";
        self.join.state = g("wpa_state=").chars().take(24).collect();
        let f: u32 = g("freq=").parse().unwrap_or(0);
        if on {
            let c = if f > 5000 {
                (f - 5000) / 5
            } else {
                f.saturating_sub(2407) / 5
            };
            if self.join.on && self.join.chan != c {
                self.logs(&format!("Wi-Fi internet: now on channel {c}"))
            }
            self.join.chan = c;
            self.join.why = "";
        }
        self.join.on = on;
        on
    }
    /// Native OpenWrt `usteer` UDP peer sync & 802.11k neighbor reports (Dumb AP mode).
    fn tick_usteer(&mut self) {
        if !(WITH_ROAMING && self.ap_mode() && self.c.on("wifi.usteer")) {
            self.usteer.stop();
            return;
        }
        let send_every = Duration::from_millis(self.c.num("wifi.usteer_int").clamp(500, 30000) as u64);
        let peer_ttl = Duration::from_secs(self.c.num("wifi.usteer_timeout").clamp(5, 120) as u64);
        let ssid_filter = self.c.get("wifi.usteer_ssid").to_string();
        self.usteer.poll(peer_ttl, &ssid_filter);
        // Only run netlink link/station dumps when actually due to broadcast
        if !self.usteer.send_due(send_every) {
            return;
        }
        let (ip, len) = self.v4.ip.unwrap_or_else(|| svc::lan(&self.c));
        let mask = conf::mask(len);
        let bcast = Ipv4Addr::from(u32::from(ip) | !mask);
        let links = self.net.links();
        let host = self.c.get("sys.name");
        let mut nodes = Vec::new();
        for r in &self.radios {
            if !self.air[r.five as usize] || r.since.is_some() {
                continue;
            }
            let Some(l) = links.iter().find(|l| l.name == r.dev) else {
                continue;
            };
            let ch = r
                .channel(self.c.num(if r.five { "wifi.chan5" } else { "wifi.chan2" }))
                .unwrap_or(0);
            let s5 = self.c.get("wifi.ssid5");
            let ssid = if r.five && !s5.is_empty() {
                s5
            } else {
                self.c.get("wifi.ssid")
            };
            let live: Vec<([u8; 6], i32)> = crate::radio::peers(l.idx)
                .into_iter()
                .map(|(m, s, _)| (m, s))
                .collect();
            let node_name = format!("{host}.{}", r.dev);
            let stas = self.usteer.track_stas(&node_name, &live, Instant::now());
            let oc = crate::usteer::op_class(ch);
            let nr_hex = crate::usteer::build_nr_hex(l.mac, oc, ch, r.five);
            nodes.push(crate::usteer::LocalNode {
                name: node_name,
                ssid: ssid.to_string(),
                bssid: l.mac,
                freq: crate::usteer::freq_mhz(ch),
                channel: ch,
                op_class: oc,
                max_assoc: 40,
                nr_hex,
                stas,
            });
        }
        self.usteer.broadcast(bcast, &nodes);
        // Sync 802.11k neighbor reports (other local band + remote usteer peers) into hostapd
        for n in &nodes {
            let Some(dev) = n.name.rsplit('.').next() else {
                continue;
            };
            let mut desired: Vec<([u8; 6], String, String)> = Vec::new();
            for other in &nodes {
                if other.bssid != n.bssid && other.ssid == n.ssid && !other.nr_hex.is_empty() {
                    desired.push((other.bssid, other.ssid.clone(), other.nr_hex.clone()));
                }
            }
            for p in &self.usteer.peers {
                if p.bssid != n.bssid && p.ssid == n.ssid && !p.nr_hex.is_empty() {
                    desired.push((p.bssid, p.ssid.clone(), p.nr_hex.clone()));
                }
            }
            for cmd in self.usteer.diff_neighbors(dev, &desired) {
                let _ = ctl("/run/hostapd", dev, &cmd);
            }
        }
        // Conservative 802.11v BSS_TM_REQ steering (disabled when wifi.usteer_roam_trig >= 0)
        let roam_trig: i32 = self.c.get("wifi.usteer_roam_trig").parse().unwrap_or(0);
        if roam_trig < 0 {
            let max_load = self.c.num("wifi.usteer_load") as i32;
            let max_nr = self.c.num("wifi.usteer_max_nr").clamp(1, 8) as usize;
            let now = Instant::now();
            let mut logs = Vec::new();
            for n in &nodes {
                let Some(dev) = n.name.rsplit('.').next() else {
                    continue;
                };
                for (cmd, msg) in self
                    .usteer
                    .btm_commands(n, &nodes, roam_trig, max_load, max_nr, now)
                {
                    let _ = ctl("/run/hostapd", dev, &cmd);
                    logs.push(format!("{msg} on {dev}"));
                }
            }
            for m in logs {
                self.logs(&m);
            }
        }
    }
    /// Joined, but the next router no longer answers, not even with its hardware address: then the radio is stuck, here or
    /// there. A dead internet behind a router that answers is not a reason. Nobody may be near to switch it off and on.
    fn listen(&mut self) {
        if !self.up() || self.wds_mode() || self.v4.clash || self.later.is_some() {
            self.deaf = Deaf::default();
            return;
        }
        // A restart of the Wi-Fi drops the connection: that must not count as an answer. A new one gets time to settle.
        if !self.join.on || self.since.elapsed() < Duration::from_secs(20) {
            return;
        }
        let quiet = match (self.v4.ip.is_some(), self.v4.gw) {
            (true, Some(gw)) => silent(
                &fs::read_to_string("/proc/net/arp").unwrap_or_default(),
                gw,
                self.l2(),
            ),
            (true, None) => false,
            (false, _) => self.deaf.worked && self.v6.gws.is_empty(),
        };
        if !quiet {
            if self.deaf.tried > 0 {
                self.logs("Wi-Fi internet: the other router answers again")
            }
            self.deaf = Deaf {
                worked: self.deaf.worked || self.online(),
                ..Default::default()
            };
            return;
        }
        let secs = self
            .deaf
            .since
            .get_or_insert_with(Instant::now)
            .elapsed()
            .as_secs();
        let Some(what) = cure(secs, self.deaf.tried, self.deaf.worked) else {
            return;
        };
        self.deaf.tried += 1;
        if what == Cure::Router {
            self.logs("Wi-Fi internet: still no answer from the other router; restarting this router");
            self.later = Some((Later::Reboot, Instant::now()));
            return;
        }
        self.logs(&format!(
            "Wi-Fi internet: connected, but the other router has not answered for {secs} s; restarting the Wi-Fi"
        ));
        let pipe = &self.pipe;
        svc::again(&mut self.run, &["wifi2", "wifi5", "uplink"], &|| {
            pipe.as_ref()
                .and_then(|p| p.try_clone().ok())
                .map(Stdio::from)
        });
    }
    /// Why there is no connection, in words for the page.
    fn up_why(&self) -> &str {
        if self.join.on {
            ""
        } else if self.join.phy.is_none() {
            "the radio for this band is not running"
        } else if !self.join.why.is_empty() {
            self.join.why
        } else {
            match self.join.state.as_str() {
                "" => "starting",
                "SCANNING" | "DISCONNECTED" | "INACTIVE" => {
                    "looking for the network; it is not in reach or has another name"
                }
                _ => "connecting",
            }
        }
    }
    fn wan(&self) -> &str {
        if self.ap_mode() {
            "br-lan"
        } else if self.c.get("wan.proto") == "pppoe" {
            "ppp0"
        } else {
            self.l2()
        }
    }
    fn mtu(&self) -> u32 {
        self.c.num("wan.mtu")
    }
    fn ready(&self) -> bool {
        self.c.on("setup.done")
    }

    fn base(&mut self) -> Result<()> {
        for (k, v) in [
            ("net/ipv4/conf/all/rp_filter", "2"),
            ("net/ipv4/conf/default/rp_filter", "2"),
            ("net/ipv4/conf/all/accept_redirects", "0"),
            ("net/ipv4/conf/default/accept_redirects", "0"),
            ("net/ipv4/conf/all/send_redirects", "0"),
            ("net/ipv6/conf/all/accept_redirects", "0"),
            ("net/ipv6/conf/default/accept_redirects", "0"),
            ("net/ipv4/conf/all/accept_source_route", "0"),
            ("net/ipv4/tcp_syncookies", "1"),
            ("net/ipv6/conf/default/accept_ra", "0"),
            ("net/ipv6/conf/all/accept_ra", "0"),
            // without this one fragmented allocation locks 4 MB away for a while and programs get killed with memory free
            ("vm/watermark_boost_factor", "0"),
            ("vm/page-cluster", "0"),
            ("net/netfilter/nf_conntrack_max", "6144"),
            ("net/netfilter/nf_conntrack_tcp_timeout_established", "7440"),
            ("net/ipv4/neigh/default/gc_thresh3", "512"),
            ("net/ipv6/neigh/default/gc_thresh3", "512"),
            ("vm/min_free_kbytes", "768"),
            ("vm/swappiness", "100"),
            ("vm/panic_on_oom", "0"),
            ("kernel/panic", "5"),
            ("kernel/panic_on_oops", "1"),
            ("kernel/kptr_restrict", "2"),
            ("kernel/dmesg_restrict", "1"),
            ("kernel/unprivileged_bpf_disabled", "1"),
        ] {
            sysctl(k, v)
        }
        let _ = fs::write("/proc/sys/kernel/hostname", self.c.get("sys.name"));
        let n = &mut self.net;
        if let Some(l) = n.link("lo") {
            n.up(l.idx, true)?
        }
        let mac = self.mac;
        let br = n.create("br-lan", "bridge", 0, |_| {})?;
        n.mac(br, &mac)?;
        let aux_port = (self.c.on("aux.on") && self.ready())
            .then(|| self.c.get("aux.port").to_string());
        for p in self.ports.clone() {
            if let Some(l) = self.net.link(&p) {
                sysctl(&format!("net/ipv6/conf/{p}/disable_ipv6"), "1");
                if aux_port.as_deref() == Some(p.as_str()) {
                    let _ = self.net.master(l.idx, 0);
                } else {
                    self.net.master(l.idx, br)?;
                }
                self.net.up(l.idx, true)?
            }
        }
        self.net.up(br, true)?;
        let wm = conf::mac(self.c.get("wan.mac")).unwrap_or_else(|| self.mac_plus(1));
        if self.ap_mode() {
            if let Some(l) = self.net.link(&self.phys.clone()) {
                self.net.master(l.idx, br)?;
                self.net.up(l.idx, true)?;
            }
            return Ok(());
        }
        if let Some(l) = self.net.link(&self.phys.clone()) {
            let _ = self.net.master(l.idx, 0);
        }
        if self.up() {
            return Ok(());
        } // the port stays down meanwhile
        if let Some(l) = self.net.link(&self.phys.clone()) {
            if l.mac != wm {
                let _ = self.net.up(l.idx, false);
                if self.net.mac(l.idx, &wm).is_err() {
                    self.logs("the internet port keeps its built-in hardware address")
                }
            }
            self.net.up(l.idx, true)?
        }
        Ok(())
    }
    /// Bring everything in line with the settings and the current connection state. Safe to call any time.
    /// Everything through the VPN: home, guests, incoming WireGuard devices, and the program that looks up names.
    /// Own networks first, then table 51, and if that has no way, none at all. Lookups may only go to a server at home.
    /// The rules are there before the programs start, and stay in place while other settings change.
    fn fence(&mut self) -> Result<()> {
        let on = svc::only_vpn(&self.c).then(|| {
            let (a, l) = svc::lan(&self.c);
            (Ipv4Addr::from(u32::from(a) & conf::mask(l)), l)
        });
        if self.fence == Some(on) {
            return Ok(());
        }
        self.fence = None;
        let from = [Who::From("br-lan"), Who::From("br-guest"), Who::From("wg0")];
        for v6 in [false, true] {
            if on.is_none() {
                for p in [100, 101, 102] {
                    self.net.no_rules(v6, p)
                }
                continue;
            }
            for who in from.into_iter().chain([Who::User(crate::dns::USER)]) {
                self.net.rule(v6, 102, who, Way::Nowhere)?;
                self.net.rule(v6, 101, who, Way::Table(51))?;
            }
            self.net.no_rules(v6, 100);
            for who in from {
                self.net.rule(v6, 100, who, Way::Near(None))?
            }
            if !v6 {
                self.net
                    .rule(v6, 100, Who::User(crate::dns::USER), Way::Near(on))?
            }
        }
        self.fence = Some(on);
        Ok(())
    }
    /// While a change of settings waits for its answer to reach the browser, nothing may restart a program, whatever else
    /// happens: the main loop does all of this a moment later.
    fn refresh(&mut self) {
        if self.apply.is_some() {
            return;
        }
        if let Err(e) = self.fence() {
            self.logs(&format!(
                "VPN rules could not be set, name lookups stopped: {e}"
            ))
        }
        if let Err(e) = self.refresh_net() {
            self.logs(&format!("network set-up problem: {e}"))
        }
        self.services();
        self.extras()
    }
    /// Collect all active routed aux ports (primary `aux.*` plus extra `auxp.*` rows).
    /// Skips `wan` outside Dumb AP mode so router mode never detaches its own uplink.
    fn active_aux(&self) -> Vec<(String, (Ipv4Addr, u8), bool, Option<(Ipv4Addr, Ipv4Addr)>)> {
        if !self.ready() {
            return Vec::new();
        }
        let ap = self.ap_mode();
        let mut out = Vec::new();
        let mut seen = Vec::new();
        let mut push = |port: &str, ip: &str, masq: bool, alias: &str, target: &str| {
            if !ap && port == self.phys {
                return;
            }
            if seen.iter().any(|x: &String| x == port) {
                return;
            }
            let Some(cidr) = conf::cidr4(ip) else {
                return;
            };
            let dnat = match (alias.parse::<Ipv4Addr>(), target.parse::<Ipv4Addr>()) {
                (Ok(a), Ok(t)) => Some((a, t)),
                _ => None,
            };
            seen.push(port.to_string());
            out.push((port.to_string(), cidr, masq, dnat));
        };
        if self.c.on("aux.on") {
            push(
                self.c.get("aux.port"),
                self.c.get("aux.ip"),
                self.c.on("aux.masq"),
                self.c.get("aux.alias"),
                self.c.get("aux.target"),
            );
        }
        for (_, r) in self.c.recs("auxp") {
            if r.first() == Some(&"1") && r.len() >= 6 {
                push(r[1], r[2], r[3] == "1", r[4], r[5]);
            }
        }
        out
    }
    /// Configure or remove all optional routed aux ports (primary + `auxp.*`).
    /// Returns the list of detached interface indices.
    fn apply_aux(&mut self, br: u32) -> Vec<u32> {
        let active = self.active_aux();
        let mut names = self.ports.clone();
        if self.ap_mode() && !names.iter().any(|p| p == &self.phys) {
            names.push(self.phys.clone());
        }
        let mut idxs = Vec::new();
        for p in names {
            let Some(l) = self.net.link(&p) else {
                continue;
            };
            if let Some((_, (a, len), _, _)) = active.iter().find(|x| x.0 == p) {
                let _ = self.net.master(l.idx, 0);
                let _ = self.net.up(l.idx, true);
                let _ = self
                    .net
                    .set_addrs(l.idx, false, &[Addr::new((*a).into(), *len)]);
                idxs.push(l.idx);
            } else {
                let _ = self.net.set_addrs(l.idx, false, &[]);
                let _ = self.net.master(l.idx, br);
            }
        }
        idxs
    }
    fn refresh_net(&mut self) -> Result<()> {
        let c = self.c.clone();
        let (ip, len) = svc::lan(&c);
        if self.ap_mode() {
            // Dumb AP / L2 bridge: WAN port is bridged into br-lan unless detached as a routed aux port.
            let br = self.net.create("br-lan", "bridge", 0, |_| {})?;
            let aux_idxs = self.apply_aux(br);
            let aux_list = self.active_aux();
            let aux_on = !aux_list.is_empty();
            if let Some(p) = self.net.link(&self.phys.clone())
                && !aux_idxs.contains(&p.idx)
            {
                let _ = self.net.master(p.idx, br);
                let _ = self.net.up(p.idx, true);
            }
            self.uplink();
            self.net.delete("br-guest");
            self.net.delete("wanvlan");
            if c.get("ap.proto") == "static" {
                self.v4 = V4 {
                    ip: Some((ip, len)),
                    gw: c.get("ap.gw").parse().ok(),
                    dns: ips(Some(c.get("ap.dns"))),
                    up: self.v4.up.or(Some(Instant::now())),
                    ..Default::default()
                };
            }
            self.v4.clash = false;
            let mut addrs: Vec<Addr> = self
                .v4
                .ip
                .iter()
                .map(|(a, l)| Addr::new((*a).into(), *l))
                .collect();
            for (_, _, _, dnat) in &aux_list {
                if let Some((alias, _)) = dnat
                    && !self.v4.ip.is_some_and(|(a, _)| a == *alias)
                    && !addrs.iter().any(|x| x.ip == std::net::IpAddr::V4(*alias))
                {
                    addrs.push(Addr::new((*alias).into(), len));
                }
            }
            self.net.set_addrs(br, false, &addrs)?;
            self.net
                .flush_routes(false, |t, o| t != 254 || (o != br && !aux_idxs.contains(&o)));
            if let Some(g) = self.v4.gw {
                self.net.route(None, false, Some(g.into()), br, 10, 254)?;
            }
            self.apply_routes();
            self.firewall();
            sysctl(
                "net/ipv4/ip_forward",
                if aux_on && !self.fw_error { "1" } else { "0" },
            );
            return Ok(());
        }
        self.uplink();
        if let Some(l) = self.net.link(&self.phys.clone())
            && l.up == self.up()
        {
            self.net.up(l.idx, !self.up())?
        }
        // home network
        let br = self.net.create("br-lan", "bridge", 0, |_| {})?;
        let mut lan_addrs = vec![Addr::new(ip.into(), len)];
        for (_, _, _, dnat) in self.active_aux() {
            if let Some((alias, _)) = dnat
                && alias != ip
                && !lan_addrs.iter().any(|x| x.ip == std::net::IpAddr::V4(alias))
            {
                lan_addrs.push(Addr::new(alias.into(), len));
            }
        }
        self.net.set_addrs(br, false, &lan_addrs)?;
        let _ = self.apply_aux(br);
        // guest network
        let guest = c.on("guest.on") && self.ready();
        if guest {
            let g = self.net.create("br-guest", "bridge", 0, |_| {})?;
            self.net.up(g, true)?;
            if let Some((a, l)) = conf::cidr4(c.get("guest.ip")) {
                self.net.set_addrs(g, false, &[Addr::new(a.into(), l)])?
            }
        } else {
            self.net.delete("br-guest")
        }
        // provider VLAN
        let vlan = c.num("wan.vlan");
        if self.sig[0] != sig(&vlan) {
            self.net.delete("wanvlan");
            self.sig[0] = sig(&vlan)
        }
        if vlan > 0
            && let Some(p) = self.net.link(&self.phys.clone())
        {
            let i = self.net.create("wanvlan", "vlan", p.idx, |m| {
                m.attr(1, &(vlan as u16).to_ne_bytes());
            })?;
            self.net.up(i, true)?
        }
        // internet address
        if c.get("wan.proto") == "static" {
            self.v4 = V4 {
                ip: conf::cidr4(c.get("wan.ip")),
                gw: c.get("wan.gw").parse().ok(),
                dns: ips(Some(&format!(
                    "{} {}",
                    c.get("wan.dns1"),
                    c.get("wan.dns2")
                ))),
                up: self.v4.up.or(Some(Instant::now())),
                ..Default::default()
            }
        }
        let clash = |a: Ipv4Addr, l: u8| {
            let m = conf::mask(l.min(len));
            u32::from(a) & m == u32::from(ip) & m
        };
        self.v4.clash =
            c.get("wan.proto") != "pppoe" && self.v4.ip.is_some_and(|(a, l)| clash(a, l));
        let dev = self.wan().to_string();
        // whatever carried the internet before must not keep its address or route
        for d in [self.phys.clone(), "wanvlan".into(), "uplink".into()] {
            if d != dev
                && let Some(o) = self.net.link(&d)
            {
                self.net.set_addrs(o.idx, false, &[])?;
                self.net.set_addrs(o.idx, true, &[])?;
                for v6 in [false, true] {
                    self.net.flush_routes(v6, |t, i| t != 254 || i != o.idx)
                }
            }
        }
        if let Some(w) = self.net.link(&dev) {
            if dev != "ppp0" {
                let _ = self.net.mtu(
                    w.idx,
                    if self.v4.mtu >= 1280 {
                        self.mtu().min(self.v4.mtu)
                    } else {
                        self.mtu()
                    },
                );
                let a: Vec<Addr> = self
                    .v4
                    .ip
                    .iter()
                    .filter(|_| !self.v4.clash)
                    .map(|(a, l)| Addr::new((*a).into(), *l))
                    .collect();
                self.net.set_addrs(w.idx, false, &a)?;
            }
            sysctl(&format!("net/ipv6/conf/{dev}/accept_ra"), "0");
            self.net.flush_routes(false, |t, o| {
                t != 254 || o != w.idx || self.v4.ip.is_some() && !self.v4.clash
            });
            if self.v4.ip.is_some() && !self.v4.clash {
                if dev == "ppp0" {
                    self.net.route(None, false, None, w.idx, 10, 254)?
                } else if let Some(g) = self.v4.gw {
                    self.net
                        .route(None, false, Some(g.into()), w.idx, 10, 254)?
                }
            }
            // IPv6: our own address, default routes, and one /64 per inside network
            let on = c.on("wan.ip6") && self.ready();
            let age = self.v6.at.elapsed().as_secs() as u32;
            let left = |a: &Addr| Addr {
                valid: if a.valid == FOREVER {
                    FOREVER
                } else {
                    a.valid.saturating_sub(age)
                },
                pref: if a.pref == FOREVER {
                    FOREVER
                } else {
                    a.pref.saturating_sub(age)
                },
                ..a.clone()
            };
            let addrs: Vec<Addr> = self
                .v6
                .addrs
                .iter()
                .filter(|_| on)
                .map(&left)
                .filter(|a| a.valid > 0)
                .collect();
            self.net.set_addrs(w.idx, true, &addrs)?;
            self.net.flush_routes(true, |t, o| {
                t != 254 || o != w.idx || on && !self.v6.gws.is_empty()
            });
            if on {
                for g in self.v6.gws.clone() {
                    self.net
                        .route(None, true, Some(g.into()), w.idx, 512, 254)?
                }
            }
            for (n, b) in [(0, "br-lan"), (1, "br-guest")] {
                if let Some(l) = self.net.link(b) {
                    let a: Vec<Addr> = self
                        .v6
                        .prefixes
                        .iter()
                        .filter(|_| on)
                        .map(&left)
                        .filter(|p| p.valid > 0)
                        .filter_map(|p| {
                            subnet(&p, n).map(|s| Addr {
                                ip: Ipv6Addr::from(u128::from(s) | 1).into(),
                                len: 64,
                                ..p
                            })
                        })
                        .collect();
                    self.net.set_addrs(l.idx, true, &a)?
                }
            }
        }
        self.firewall();
        if let Err(e) = self.mgmt(&c) {
            self.sig[3] = 0;
            self.logs(&format!("management tunnel: {e}"))
        }
        let fwd = if self.ready() && !self.fw_error {
            "1"
        } else {
            "0"
        };
        sysctl("net/ipv4/ip_forward", fwd);
        sysctl("net/ipv6/conf/all/forwarding", fwd);
        self.apply_routes();
        Ok(())
    }
    fn apply_routes(&self) {
        for (_, r) in self.c.recs("route") {
            if r.first() != Some(&"1") || r.len() < 3 {
                continue;
            }
            let _ = Command::new("/bin/busybox")
                .args(["ip", "route", "replace", &r[1], "via", &r[2]])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
    fn firewall(&mut self) {
        let c = &self.c;
        let pr = |s: &str| match s {
            "tcp" => vec![nft::TCP],
            "udp" => vec![nft::UDP],
            _ => vec![nft::TCP, nft::UDP],
        };
        let wan = self.wan().to_string();
        let vpn = c.on("vpn.on").then(|| ("wgvpn", c.on("vpn.all")));
        let aux_list = self.active_aux();
        let mut offload: Vec<String> = self
            .ports
            .iter()
            .filter(|p| !aux_list.iter().any(|x| x.0 == **p))
            .cloned()
            .collect();
        offload.push(self.port().to_string());
        // Shaping needs to see every packet, so the fast path is off while it is on; Dumb AP doesn't route.
        if self.ap_mode() || c.on("sqm.on") || wan == "ppp0" {
            offload.clear()
        }
        let aux = aux_list.iter().map(|x| (x.0.clone(), x.2)).collect();
        let aux_dnat = aux_list.iter().filter_map(|x| x.3).collect();
        let f = nft::Fw {
            lan: "br-lan",
            guest: (c.on("guest.on") && self.ready()).then_some("br-guest"),
            wan,
            wan_ip: self.v4.ip.map(|a| a.0),
            open: self.ready() && !self.ap_mode(),
            ap: self.ap_mode(),
            aux,
            aux_dnat,
            ssh: c.on("ssh.on"),
            usteer: WITH_ROAMING && c.on("wifi.usteer"),
            ping: c.on("fw.ping"),
            dmz: (!self.ap_mode()).then(|| c.get("fw.dmz").parse().ok()).flatten(),
            hairpin: c.on("fw.hairpin"),
            force_dns: c.on("dns.force"),
            wg: (c.on("wg.on") && self.ready()).then(|| ("wg0", c.num("wg.port") as u16)),
            mgmt: (c.on("mgmt.on") && self.ready())
                .then(|| c.get("mgmt.hub").parse().ok())
                .flatten()
                .map(|h| ("wgmgmt", h)),
            vpn,
            fwd: c
                .recs("fwd")
                .filter(|(_, r)| r[0] == "1")
                .filter_map(|(_, r)| {
                    let ports = conf::ports(r[3])?;
                    let p: u16 = r[5].parse().ok()?;
                    Some(nft::Fwd {
                        protos: pr(r[2]),
                        ports,
                        to: r[4].parse().ok()?,
                        to_port: if p == 0 { ports.0 } else { p },
                    })
                })
                .collect(),
            holes: c
                .recs("hole")
                .filter(|(_, r)| r[0] == "1")
                .filter_map(|(_, r)| {
                    Some(nft::Hole {
                        protos: pr(r[2]),
                        ports: conf::ports(r[3])?,
                        to: r[4].parse().ok()?,
                    })
                })
                .collect(),
            frules: c
                .recs("frule")
                .filter(|(_, r)| r[0] == "1" && r.len() >= 5)
                .filter_map(|(_, r)| {
                    Some(nft::FRule {
                        protos: pr(r[2]),
                        ports: conf::ports(r[3])?,
                        accept: r[4] == "accept",
                    })
                })
                .collect(),
            blocked: c
                .recs("dev")
                .filter(|(_, r)| r[2] == "1")
                .filter_map(|(_, r)| conf::mac(r[0]))
                .collect(),
            offload,
        };
        match nft::apply(&f) {
            Ok(()) => self.fw_error = false,
            // never route without a firewall
            Err(e) => {
                self.fw_error = true;
                self.logs(&format!(
                    "FIREWALL could not be loaded, internet sharing stopped: {e}"
                ))
            }
        }
    }
    fn isp_dns(&self) -> Vec<IpAddr> {
        let mut dns = if self.v4.clash {
            vec![]
        } else {
            self.v4.dns.clone()
        };
        dns.extend(self.v6.dns.iter().take(2));
        dns
    }
    fn services(&mut self) {
        if self.apply.is_some() {
            return;
        }
        let c = &self.c;
        if self.ap_mode() {
            let mut want = vec![svc::web(c)];
            if c.get("ap.proto") == "dhcp" {
                want.push(svc::ap_dhcp(c));
            }
            let dns_on = c.on("dns.ap");
            let dhcp_on = c.on("dhcp.ap");
            if dns_on || dhcp_on {
                let dns = self.isp_dns();
                let w = Wan { dns: &dns };
                let own = svc::own_dns(c);
                let ap_net = self.v4.ip.filter(|_| !self.v4.clash);
                want.push(svc::dnsmasq_ap(c, &w, own, dns_on, dhcp_on, ap_net));
                if dns_on && own {
                    want.push(svc::dns(c, &w));
                }
            }
            if self.wds_mode()
                && self.join.phy.is_some()
                && let Some(r) = self
                    .radios
                    .iter()
                    .find(|r| r.five == (c.get("uplink.band") == "5"))
            {
                want.push(svc::uplink(c, &r.sta_chans, &mac_s(&self.up_mac()), true))
            }
            for r in &self.radios {
                want.extend(svc::hostapd(
                    c,
                    r,
                    self.pin.as_deref(),
                    &hex(&self.mac[4..]),
                ))
            }
            if WITH_SSH {
                want.extend(svc::dropbear(c, self.far));
            }
            let pipe = &self.pipe;
            svc::reconcile(&mut self.run, want, &|| {
                pipe.as_ref()
                    .and_then(|p| p.try_clone().ok())
                    .map(Stdio::from)
            });
            self.measure();
            return;
        }
        let dev = self.wan().to_string();
        let dns = self.isp_dns();
        let w = Wan { dns: &dns };
        let own = svc::own_dns(c);
        let mut want = vec![svc::web(c), svc::dnsmasq(c, &w, own)];
        // not before the rules that keep its lookups inside the VPN
        if own && (!svc::only_vpn(c) || self.fence.flatten().is_some()) {
            want.push(svc::dns(c, &w))
        }
        if !self.up() || self.join.phy.is_some() {
            want.extend(svc::wan(c, self.l2(), self.mtu()))
        }
        if c.on("wan.ip6") && self.go6 && (dev != "ppp0" || self.ppp6) {
            want.push(svc::dhcp6(&dev))
        }
        if self.up()
            && self.join.phy.is_some()
            && let Some(r) = self
                .radios
                .iter()
                .find(|r| r.five == (c.get("uplink.band") == "5"))
        {
            want.push(svc::uplink(c, &r.sta_chans, &mac_s(&self.up_mac()), false))
        }
        for r in &self.radios {
            want.extend(svc::hostapd(
                c,
                r,
                self.pin.as_deref(),
                &hex(&self.mac[4..]),
            ))
        }
        if WITH_SSH {
            want.extend(svc::dropbear(c, self.far));
        }
        let pipe = &self.pipe;
        svc::reconcile(&mut self.run, want, &|| {
            pipe.as_ref()
                .and_then(|p| p.try_clone().ok())
                .map(Stdio::from)
        });
        self.measure(); // after the access point program has stopped
    }
    /// WireGuard and traffic shaping: only touched when their own settings change.
    fn extras(&mut self) {
        if self.ap_mode() {
            return;
        }
        let c = self.c.clone();
        let list: Vec<_> = c
            .iter()
            .filter(|(k, _)| {
                k.starts_with("wg.")
                    || k.starts_with("vpn.") && *k != "vpn.dns"
                    || k.starts_with("setup")
            })
            .collect();
        let s = sig(&(list, self.vpn_ep));
        if WITH_WG && s != self.sig[1] {
            self.sig[1] = s;
            if let Err(e) = self.wireguard(&c) {
                self.logs(&format!("WireGuard: {e}"));
                self.sig[1] = 0
            }
        }
        let link = self
            .net
            .link(self.wan().to_string().as_str())
            .map(|l| l.idx);
        let s = sig(&(c.on("sqm.on"), c.num("sqm.down"), c.num("sqm.up"), link));
        if WITH_SQM && s != self.sig[2] {
            self.sig[2] = s;
            let (d, u) = if c.on("sqm.on") {
                (c.num("sqm.down"), c.num("sqm.up"))
            } else {
                (0, 0)
            };
            if link.is_some()
                && let Err(e) = self.net.sqm(self.wan().to_string().as_str(), d, u)
            {
                self.logs(&format!("traffic shaping: {e}"))
            }
        }
    }
    /// The owner's tunnel. It exists before SSH starts, which listens on its address. No name lookup, no VPN in between.
    fn mgmt(&mut self, c: &Conf) -> Result<()> {
        if !WITH_WG || self.ap_mode() {
            return Ok(());
        }
        let on = c.on("mgmt.on") && self.ready();
        let s = sig(&(
            on,
            c.iter()
                .filter(|(k, _)| k.starts_with("mgmt."))
                .collect::<Vec<_>>(),
        ));
        if s == self.sig[3] {
            return Ok(());
        }
        let ip = |k: &str| c.get(k).parse::<Ipv4Addr>().ok();
        let (true, Some(key), Some(peer), Some(me), Some(hub)) = (
            on,
            conf::key32(c.get("mgmt.key")),
            conf::key32(c.get("mgmt.peer")),
            ip("mgmt.ip"),
            ip("mgmt.hub"),
        ) else {
            self.net.delete("wgmgmt");
            self.far = None;
            self.sig[3] = s;
            return Ok(());
        };
        let i = self.net.create("wgmgmt", "wireguard", 0, |_| {})?;
        Wg::new()?.set(
            "wgmgmt",
            &key,
            0,
            &[Peer {
                key: peer,
                psk: conf::key32(c.get("mgmt.psk")),
                endpoint: c.get("mgmt.host").parse().ok(),
                keepalive: 25,
                nets: vec![(hub.into(), 32)],
            }],
        )?;
        self.net.set_addrs(i, false, &[Addr::new(me.into(), 32)])?;
        let _ = self.net.mtu(i, 1280);
        self.net.up(i, true)?;
        self.net
            .route(Some((hub.into(), 32)), false, None, i, 5, 254)?;
        self.far = Some(me);
        self.sig[3] = s;
        Ok(())
    }
    fn wireguard(&mut self, c: &Conf) -> Result<()> {
        if c.on("wg.on")
            && self.ready()
            && let (Some(k), Some((ip, len))) =
                (conf::key32(c.get("wg.key")), conf::cidr4(c.get("wg.ip")))
        {
            let peers: Vec<Peer> = c
                .recs("wg.peer")
                .filter(|(_, r)| r[0] == "1")
                .filter_map(|(_, r)| {
                    Some(Peer {
                        key: conf::key32(r[2])?,
                        psk: conf::key32(r[3]),
                        endpoint: None,
                        keepalive: 0,
                        nets: vec![(host_in(ip, len, r[4].parse().ok()?).into(), 32)],
                    })
                })
                .collect();
            let i = self.net.create("wg0", "wireguard", 0, |_| {})?;
            Wg::new()?.set("wg0", &k, c.num("wg.port") as u16, &peers)?;
            self.net.set_addrs(i, false, &[Addr::new(ip.into(), len)])?;
            let _ = self.net.mtu(i, 1420);
            self.net.up(i, true)?;
        } else {
            self.net.delete("wg0")
        }
        let vpn = c.on("vpn.on") && self.ready();
        if !vpn {
            self.net.delete("wgvpn");
            self.vpn_ep = None;
            return Ok(());
        }
        let (Some(k), Some(pk)) = (
            conf::key32(c.get("vpn.key")),
            conf::key32(c.get("vpn.peer")),
        ) else {
            return Ok(());
        };
        let nets: Vec<(IpAddr, u8)> = c
            .get("vpn.nets")
            .split(',')
            .filter_map(|n| conf::cidr(n.trim()))
            .collect();
        let i = self.net.create("wgvpn", "wireguard", 0, |_| {})?;
        Wg::new()?.set(
            "wgvpn",
            &k,
            0,
            &[Peer {
                key: pk,
                psk: conf::key32(c.get("vpn.psk")),
                endpoint: self.vpn_ep,
                keepalive: 25,
                nets: nets.clone(),
            }],
        )?;
        let mine: Vec<Addr> = c
            .get("vpn.ip")
            .split(',')
            .filter_map(|n| conf::cidr(n.trim()))
            .map(|(a, l)| Addr::new(a, l))
            .collect();
        for v6 in [false, true] {
            let a: Vec<Addr> = mine
                .iter()
                .filter(|a| a.ip.is_ipv6() == v6)
                .cloned()
                .collect();
            self.net.set_addrs(i, v6, &a)?
        }
        let _ = self.net.mtu(i, 1420);
        self.net.up(i, true)?;
        for (a, l) in nets {
            let all = c.on("vpn.all");
            if all || l > 0 {
                let _ = self.net.route(
                    (l > 0).then_some((a, l)),
                    a.is_ipv6(),
                    None,
                    i,
                    5,
                    if all { 51 } else { 254 },
                );
            }
        }
        Ok(())
    }

    // --- events from udhcpc, odhcp6c, pppd -----------------------------------------------------------
    fn event(&mut self, body: &str) {
        let mut l = body.lines();
        let mut head = l.next().unwrap_or("").split(' ');
        let kv: Vec<(&str, &str)> = l.filter_map(|l| l.split_once('=')).collect();
        let g = |k: &str| kv.iter().find(|x| x.0 == k).map(|x| x.1);
        let (kind, op) = (head.next().unwrap_or(""), head.next().unwrap_or(""));
        match (kind, op) {
            ("dhcp4", "bound" | "renew") if self.c.get("wan.proto") == "dhcp" => {
                let (Some(ip), Some(len)) = (
                    g("ip").and_then(|i| i.parse::<Ipv4Addr>().ok()),
                    g("mask")
                        .and_then(|m| m.parse::<u8>().ok())
                        .filter(|m| (8..=32).contains(m)),
                ) else {
                    return self.logs("unusable DHCP offer ignored");
                };
                let gw = ips(g("router"))
                    .into_iter()
                    .find_map(|a| if let IpAddr::V4(a) = a { Some(a) } else { None });
                let new = V4 {
                    ip: Some((ip, len)),
                    gw,
                    dns: ips(g("dns")),
                    ntp: ips(g("ntpsrv")),
                    mtu: g("mtu").and_then(|m| m.parse().ok()).unwrap_or(0),
                    up: self.v4.up.or(Some(Instant::now())),
                    clash: false,
                };
                if (new.ip, new.gw, &new.dns, new.mtu)
                    == (self.v4.ip, self.v4.gw, &self.v4.dns, self.v4.mtu)
                {
                    return;
                }
                self.logs(&format!("internet address {ip}/{len}"));
                self.recheck();
                self.v4 = new;
                self.refresh();
                if self.v4.clash {
                    self.logs("the internet side uses the same address range as the home network; change the home network address")
                }
                if self.c.on("mgmt.on")
                    && ["mgmt.ip", "mgmt.hub"]
                        .iter()
                        .filter_map(|k| self.c.get(k).parse::<Ipv4Addr>().ok())
                        .any(|a| u32::from(a) & conf::mask(len) == u32::from(ip) & conf::mask(len))
                {
                    self.logs("the internet side uses the same address range as the management tunnel; give the tunnel other addresses (NET= of hub-add-router.sh)")
                }
                self.clock.next = Instant::now();
            }
            ("dhcp4", "deconfig" | "leasefail" | "nak") => {
                if self.v4.ip.is_some() && self.c.get("wan.proto") == "dhcp" && op != "leasefail" {
                    self.logs("internet address lost");
                    self.v4 = V4::default();
                    self.refresh()
                }
            }
            ("dhcp6", _) => {
                let mut dns = ips(g("RDNSS"));
                dns.extend(ips(g("RA_DNS")));
                let mut addrs = v6list(g("ADDRESSES"));
                addrs.extend(v6list(g("RA_ADDRESSES")));
                for a in &mut addrs {
                    if a.len == 64 && a.valid == 0 {
                        a.len = 128
                    }
                }
                let gws = g("RA_ROUTES")
                    .unwrap_or("")
                    .split(' ')
                    .filter_map(|r| {
                        let mut p = r.split(',');
                        if p.next()? != "::/0" {
                            return None;
                        }
                        let g = p.next()?.parse().ok()?;
                        (p.next()?.parse::<u32>().ok()? > 0).then_some(g)
                    })
                    .take(4)
                    .collect();
                let n = V6 {
                    at: Instant::now(),
                    addrs,
                    prefixes: v6list(g("PREFIXES")),
                    gws,
                    dns,
                };
                if n.prefixes
                    .iter()
                    .map(|p| p.ip)
                    .ne(self.v6.prefixes.iter().map(|p| p.ip))
                    && let Some(p) = n.prefixes.first()
                {
                    let m = format!("IPv6 network {}/{}", p.ip, p.len);
                    self.logs(&m)
                }
                self.v6 = n;
                self.refresh();
            }
            ("ppp-up", _) => {
                let a: Vec<&str> = body.lines().next().unwrap_or("").split(' ').collect();
                let Some(ip) = a.get(4).and_then(|i| i.parse::<Ipv4Addr>().ok()) else {
                    return;
                };
                self.logs(&format!("PPPoE connected, address {ip}"));
                self.v4 = V4 {
                    ip: Some((ip, 32)),
                    gw: a.get(5).and_then(|i| i.parse().ok()),
                    dns: ips(Some(&format!(
                        "{} {}",
                        g("DNS1").unwrap_or(""),
                        g("DNS2").unwrap_or("")
                    ))),
                    up: Some(Instant::now()),
                    ..Default::default()
                };
                self.refresh();
                self.clock.next = Instant::now();
            }
            ("ppp-up6", _) => {
                self.ppp6 = true;
                self.refresh()
            }
            ("ppp-down", _) => {
                self.logs("PPPoE disconnected");
                self.v4 = V4::default();
                self.v6 = no6();
                self.ppp6 = false;
                self.refresh()
            }
            ("resolved", a) => {
                if let Ok(a) = a.parse::<SocketAddr>()
                    && self.vpn_ep != Some(a)
                {
                    self.vpn_ep = Some(a);
                    self.logs(&format!("VPN server is {a}"));
                    self.extras()
                }
            }
            ("channel", dev) => {
                let (ch, why) = (
                    g("chan").and_then(|c| c.parse().ok()).unwrap_or(0),
                    g("why").unwrap_or("").chars().take(300).collect::<String>(),
                );
                self.measured(dev, ch, &why)
            }
            ("wifi", "ok") => {
                self.find_radios();
                let m = if self.wifi.is_empty() {
                    "Wi-Fi radio is ready".into()
                } else {
                    format!("Wi-Fi: {}", self.wifi)
                };
                self.logs(&m);
                self.refresh()
            }
            ("wifi", "fail") => {
                self.wifi = g("why")
                    .unwrap_or("unknown reason")
                    .chars()
                    .take(200)
                    .collect();
                self.radios.clear();
                let m = format!("Wi-Fi did not start: {}", self.wifi);
                self.logs(&m);
                self.services()
            }
            _ => {}
        }
    }

    // --- requests from the web server and the command line -----------------------------------------
    fn session(&mut self, tok: &str, ip: &str) -> bool {
        let idle = Duration::from_secs(self.c.num("sys.sess").clamp(5, 1440) as u64 * 60);
        self.sess.retain(|s| {
            s.seen.elapsed() < idle && s.born.elapsed() < Duration::from_secs(43200)
        });
        let Some(t) = crate::image::unhex(tok) else {
            return false;
        };
        match self
            .sess
            .iter_mut()
            .find(|s| sys::same(&s.tok, &t) && s.ip == ip)
        {
            Some(s) => {
                s.seen = Instant::now();
                true
            }
            None => false,
        }
    }
    fn login(&mut self, ip: &str) -> Reply {
        let tok = sys::random::<32>();
        if self.sess.len() >= 6 {
            self.sess.remove(0);
        }
        self.sess.push(Sess {
            tok,
            ip: ip.into(),
            seen: Instant::now(),
            born: Instant::now(),
        });
        self.known.retain(|k| k != ip);
        if self.known.len() >= 8 {
            self.known.remove(0);
        }
        self.known.push(ip.into());
        (200, hex(&tok), "{}".into())
    }
    /// Slow down guessing: after 5 wrong passwords from one address, 30 s pause, doubling up to 15 min. Changing the
    /// address does not help: after 20 from all together only one more a minute. `own`: this address has proved itself,
    /// so only its own mistakes count. Otherwise anybody at home could keep the owner out with one wrong password a minute.
    fn locked(&self, ip: &str, own: bool) -> Option<u64> {
        let all = spare(self.wrong.0, self.wrong.1.elapsed().as_secs())
            .err()
            .filter(|_| !own);
        let Some(t) = self.tries.iter().find(|t| t.ip == ip) else {
            return all;
        };
        let pause = if t.n < 5 {
            0
        } else {
            (30u64 << (t.n - 5).min(5)).min(900)
        };
        pause
            .checked_sub(t.at.elapsed().as_secs())
            .filter(|s| *s > 0)
            .max(all)
    }
    /// `inside`: the request comes from an open session (or from the console).
    /// `user`: the name given at the login; None inside a session, where only the password is asked for again.
    fn password(
        &mut self,
        ip: &str,
        pw: &str,
        user: Option<&str>,
    ) -> std::result::Result<(), Reply> {
        let own = user.is_none() || self.known.iter().any(|k| k == ip);
        if let Some(s) = self.locked(ip, own) {
            return Err(err(
                429,
                &format!("too many wrong passwords, wait {s} seconds"),
            ));
        }
        // the password is always worked out, so the time does not tell whether the name was right
        let named = user.is_none_or(|u| u == self.c.get("admin.name"));
        if pw.len() <= 128 && pwcheck(self.c.get("admin.pass"), pw) && named {
            self.tries.retain(|t| t.ip != ip);
            return Ok(());
        }
        self.tries
            .retain(|t| t.at.elapsed() < Duration::from_secs(3600));
        if let Some(t) = self.tries.iter_mut().find(|t| t.ip == ip) {
            t.n += 1;
            t.at = Instant::now()
        } else {
            if self.tries.len() >= 64 {
                self.tries.remove(0);
            }
            self.tries.push(Try {
                ip: ip.into(),
                n: 1,
                at: Instant::now(),
            })
        }
        if !own {
            self.wrong = (
                spare(self.wrong.0, self.wrong.1.elapsed().as_secs()).unwrap_or(19) + 1,
                Instant::now(),
            );
        }
        self.logs(&format!("wrong admin password from {ip}"));
        Err(err(
            401,
            if user.is_some() {
                "wrong user name or password"
            } else {
                "wrong password"
            },
        ))
    }
    fn commit(&mut self, mut n: Conf) -> Reply {
        if let Err(m) = n.consistent() {
            return err(400, &m);
        }
        if n.on("wg.on") && n.get("wg.key").is_empty() {
            let _ = n.set("wg.key", &conf::b64(&sys::random::<32>()));
        }
        if n.on("ssh.on") && n.get("ssh.host").is_empty() {
            match hostkey() {
                Some(k) => {
                    let _ = n.set("ssh.host", &conf::b64(&k));
                }
                None => return err(500, "could not create the SSH host key"),
            }
        }
        if n.get("tls.cert").is_empty()
            || n.get("lan.ip") != self.c.get("lan.ip")
            || n.get("sys.name") != self.c.get("sys.name")
        {
            cert(&mut n)
        }
        let old = std::mem::replace(&mut self.c, n);
        if let Err(m) = self.save() {
            self.c = old;
            return err(500, &m);
        }
        let new = self.c.clone();
        let ch = |k: &str| {
            old.iter()
                .filter(|x| x.0.starts_with(k))
                .ne(new.iter().filter(|x| x.0.starts_with(k)))
        };
        if ch("ntp.") {
            self.clock.ntp_at = None;
            self.clock.next = Instant::now();
            self.clock.wait = 4;
        }
        if ch("sys.mode") || ch("ap.") || ch("aux.") {
            self.v4 = V4::default();
            self.sig = [0; 4];
            self.fence = None;
            self.usteer.stop();
            let _ = self.base();
        }
        if ch("uplink.") {
            self.join.why = "";
            (self.v4, self.v6) = (V4::default(), no6());
            let _ = self.base();
            if !self.radios.is_empty() {
                self.guard()
            }
        }
        if ch("wifi.radio") {
            if self.c.on("wifi.radio") {
                if self.radios.is_empty() && self.wifi != "starting" {
                    let _ = self.c.set("radio.state", "");
                    self.start_wifi()
                }
            } else {
                self.radios.clear();
                self.wifi = "switched off".into()
            }
        }
        if ch("wan.") {
            if ch("wan.proto") || ch("wan.vlan") || self.c.get("wan.proto") == "pppoe" {
                self.v4 = V4::default();
                self.v6 = no6();
                self.ppp6 = false
            }
            self.sig[2] = 0;
            let _ = self.base();
        }
        if ch("dns.block") || ch("dns.list") {
            self.lists = None;
            self.lists_ok = false;
            if !self.c.on("dns.block") {
                let _ = fs::remove_file(crate::dns::LIST);
            }
        }
        if ch("ddns.") {
            self.ddns_at = None;
            self.ddns_ip = None;
            self.ddns_ok = false;
        }
        if ch("vpn.host") {
            self.vpn_ep = None
        }
        if ch("vpn.") {
            self.vpn_try = None
        }
        if ch("led.") && self.boot_done.is_some() {
            self.boot_done = Some(Instant::now() - Duration::from_secs(5));
            self.lights();
        }
        if ch("wifi.country") && !self.radios.is_empty() {
            let _ = crate::radio::set_country(self.c.get("wifi.country"));
            self.find_radios();
        }
        if ch("wifi.txp") && !self.radios.is_empty() {
            self.apply_txpower();
        }
        // a changed channel or width: measure (again) if it is automatic
        for r in &mut self.radios {
            let k = if r.five {
                ["wifi.chan5", "wifi.width5"]
            } else {
                ["wifi.chan2", "wifi.width2"]
            };
            if r.since.is_none() && k.iter().any(|k| ch(k)) {
                r.auto = None
            }
        }
        if ch("sys.name") {
            let _ = fs::write("/proc/sys/kernel/hostname", self.c.get("sys.name"));
        }
        done()
    }
    fn call(&mut self, uid: u32, req: &str) -> (Reply, Option<File>) {
        let mut p = req.splitn(4, '\n');
        let (cmd, tok, ip, body) = (
            p.next().unwrap_or(""),
            p.next().unwrap_or(""),
            p.next().unwrap_or(""),
            p.next().unwrap_or(""),
        );
        if uid == 0 && cmd == "ev" {
            self.event(body);
            return (done(), None);
        }
        if uid != 0 && uid != 100 {
            return (err(403, "no"), None);
        }
        self.contact |= uid == 100;
        if cmd == "upload" {
            if !(uid == 0 || self.session(tok, ip)) {
                return (err(401, "please log in"), None);
            }
            self.image = None;
            // The file is kept in memory. Running out would make the kernel kill everything, so ask first.
            let free = meminfo("MemAvailable");
            if free < body.parse::<u64>().unwrap_or(u64::MAX / 2) / 1024 + 1200 {
                return (
                    err(
                        503,
                        &format!(
                            "not enough free memory right now ({:.1} MB); restart the router and update before using it",
                            free as f32 / 1024.0
                        ),
                    ),
                    None,
                );
            }
            return match sys::memfd("firmware") {
                Ok(f) => {
                    self.image = f.try_clone().ok();
                    self.image_at = Instant::now();
                    (done(), Some(f))
                }
                Err(_) => (err(503, "not enough memory"), None),
            };
        }
        let j = match json::flat(if body.is_empty() { "{}" } else { body }) {
            Some(j) => j,
            None => return (err(400, "bad request"), None),
        };
        let a = |k: &str| j.iter().find(|x| x.0 == k).map_or("", |x| x.1.as_str());
        let r = match cmd {
            "hello" => {
                let mut o = Obj::new();
                let inside = self.session(tok, ip);
                if inside {
                    o.s("user", self.c.get("admin.name"));
                }
                let mut f = Obj::new();
                f.b("sqm", WITH_SQM)
                    .b("wg", WITH_WG)
                    .b("pppoe", WITH_PPPOE)
                    .b("ssh", WITH_SSH)
                    .b("ipv6", WITH_IPV6)
                    .b("roam", WITH_ROAMING);
                o.b("setup", self.ready())
                    .b("in", inside)
                    .s("name", self.c.get("sys.name"))
                    .s("version", VERSION)
                    .b("pin", self.pin.is_some())
                    .raw("feat", &f.end());
                ok(o.end())
            }
            "login" => {
                if !self.ready() {
                    err(409, "set-up comes first")
                } else {
                    // without a name (older programs) the usual one is meant
                    let user = j.iter().find(|x| x.0 == "user").map_or("admin", |x| &x.1);
                    match self.password(ip, a("password"), Some(user)) {
                        Ok(()) => {
                            self.logs(&format!("admin logged in from {ip}"));
                            self.login(ip)
                        }
                        Err(e) => e,
                    }
                }
            }
            "setup" => self.setup(ip, &j),
            _ if uid != 0 && !self.session(tok, ip) => err(401, "please log in"),
            "logout" => {
                if let Some(t) = crate::image::unhex(tok) {
                    self.sess.retain(|s| s.tok != t)
                }
                (200, "!".into(), "{}".into())
            }
            "session" => done(),
            "status" => ok(self.status()),
            "devices" => ok(self.devices()),
            "wifiscan" => {
                let band = a("band");
                let fresh = a("fresh") == "1";
                let mut devs: Vec<String> = self
                    .radios
                    .iter()
                    .filter(|r| match band {
                        "2" => !r.five,
                        "5" => r.five,
                        _ => true,
                    })
                    .map(|r| r.dev.clone())
                    .collect();
                if self.up() {
                    let up_band = self.c.get("uplink.band");
                    if band == "all" || band.is_empty() || band == up_band {
                        if fresh {
                            let _ = ctl("/run/uplink", "uplink", "SCAN");
                        }
                        if !devs.iter().any(|d| d == "uplink") {
                            devs.push("uplink".into());
                        }
                    }
                }
                let mut note_s = String::new();
                if fresh {
                    let mut triggered = false;
                    for d in &devs {
                        if d != "uplink" && crate::radio::trigger_scan(d).is_ok() {
                            triggered = true;
                        } else if d == "uplink" {
                            triggered = true;
                        }
                    }
                    if !triggered {
                        note_s = "active scan unavailable on current radio state; showing cached results".into();
                    }
                }
                let refs: Vec<&str> = devs.iter().map(String::as_str).collect();
                let aps = crate::radio::scan_results(&refs);
                let mut arr = Obj::arr();
                for ap in aps {
                    let mut q = Obj::new();
                    q.s("ssid", &ap.ssid)
                        .s("bssid", &ap.bssid)
                        .s("band", ap.band)
                        .n("chan", ap.chan as u64)
                        .n("freq", ap.freq as u64)
                        .raw("signal", &ap.signal.to_string())
                        .s("sec", &ap.sec)
                        .b("enc", ap.enc);
                    arr.item(&q.end());
                }
                let mut o = Obj::new();
                o.raw("aps", &arr.end()).b("scanning", fresh);
                if !note_s.is_empty() {
                    o.s("note", &note_s);
                }
                ok(o.end())
            }
            "ntpnow" => {
                self.clock.next = Instant::now();
                self.clock.wait = 4;
                self.clock.ntp_at = None;
                done()
            }
            "zram" => {
                let disk_b: u64 = fs::read_to_string("/sys/block/zram0/disksize")
                    .ok()
                    .and_then(|s| s.trim().parse().ok())
                    .unwrap_or(0);
                let mm: Vec<u64> = fs::read_to_string("/sys/block/zram0/mm_stat")
                    .unwrap_or_default()
                    .split_whitespace()
                    .filter_map(|x| x.parse().ok())
                    .collect();
                let algos = fs::read_to_string("/sys/block/zram0/comp_algorithm")
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                let used_kb: u64 = fs::read_to_string("/proc/swaps")
                    .unwrap_or_default()
                    .lines()
                    .find(|l| l.starts_with("/dev/zram0"))
                    .and_then(|l| l.split_whitespace().nth(3))
                    .and_then(|x| x.parse().ok())
                    .unwrap_or(0);
                let mut o = Obj::new();
                o.b("active", disk_b > 0)
                    .n("disk_kb", disk_b / 1024)
                    .n("used_kb", used_kb)
                    .n("orig_b", mm.first().copied().unwrap_or(0))
                    .n("compr_b", mm.get(1).copied().unwrap_or(0))
                    .n("mem_b", mm.get(2).copied().unwrap_or(0))
                    .s("algos", &algos);
                ok(o.end())
            }
            "procs" => ok(self.procs_json()),
            "kill" => {
                let Ok(pid) = a("pid").parse::<i32>() else {
                    return (err(400, "invalid pid"), None);
                };
                if pid <= 1 {
                    return (err(400, "refusing to signal init (pid <= 1)"), None);
                }
                let sig = match a("sig") {
                    "1" => 1,
                    "9" => 9,
                    "15" => 15,
                    _ => return (err(400, "allowed signals: 1 (HUP), 15 (TERM), 9 (KILL)"), None),
                };
                sys::sig(pid, sig);
                done()
            }
            "svcs" => {
                let mut arr = Obj::arr();
                for r in &self.run {
                    let mut o = Obj::new();
                    o.s("name", r.spec.name)
                        .n("pid", r.pid().unwrap_or(0) as u64)
                        .n("starts", r.starts as u64)
                        .b("up", r.pid().is_some());
                    arr.item(&o.end());
                }
                ok(arr.end())
            }
            "svcact" => {
                let name = a("name");
                let act = a("act");
                let Some(r) = self.run.iter().find(|r| r.spec.name == name) else {
                    return (err(404, "service not found"), None);
                };
                if name == "web" && act == "stop" {
                    return (err(400, "cannot stop web server from UI"), None);
                }
                if let Some(pid) = r.pid() {
                    match act {
                        "restart" | "stop" => {
                            sys::sig(pid as i32, 15);
                            done()
                        }
                        "hup" => {
                            sys::sig(pid as i32, 1);
                            done()
                        }
                        _ => err(400, "invalid action"),
                    }
                } else {
                    self.dirty = true;
                    done()
                }
            }
            "wol" => {
                let Some(mac) = conf::mac(a("mac")) else {
                    return (err(400, "invalid MAC address"), None);
                };
                let mut pkt = [0u8; 102];
                pkt[..6].fill(0xff);
                for i in 0..16 {
                    pkt[6 + i * 6..12 + i * 6].copy_from_slice(&mac);
                }
                let (ip, len) = self.v4.ip.unwrap_or_else(|| svc::lan(&self.c));
                let bcast = Ipv4Addr::from(u32::from(ip) | !conf::mask(len));
                let aux_bcasts: Vec<Ipv4Addr> = self
                    .active_aux()
                    .into_iter()
                    .map(|(_, (aip, alen), _, _)| {
                        Ipv4Addr::from(u32::from(aip) | !conf::mask(alen))
                    })
                    .collect();
                let ok_send = UdpSocket::bind("0.0.0.0:0").and_then(|s| {
                    s.set_broadcast(true)?;
                    let r = s
                        .send_to(&pkt, (bcast, 9))
                        .or_else(|_| s.send_to(&pkt, (Ipv4Addr::BROADCAST, 9)));
                    for ab in aux_bcasts {
                        let _ = s.send_to(&pkt, (ab, 9));
                    }
                    r
                });
                match ok_send {
                    Ok(_) => {
                        self.logs(&format!("WoL magic packet sent to {}", mac_s(&mac)));
                        done()
                    }
                    Err(e) => err(500, &format!("WoL failed: {e}")),
                }
            }
            "netdiag" => {
                let tool = a("tool");
                let target = a("target");
                if target.is_empty()
                    || target.len() > 128
                    || target.starts_with('-')
                    || !target
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b".:-".contains(&b))
                {
                    return (err(400, "invalid host or IP"), None);
                }
                let args: Vec<&str> = match tool {
                    "ping" => vec!["ping", "-c", "3", "-W", "2", target],
                    "ping6" => vec!["ping6", "-c", "3", "-W", "2", target],
                    "traceroute" => vec!["traceroute", "-m", "8", "-w", "2", target],
                    "nslookup" => vec!["nslookup", target],
                    _ => return (err(400, "unknown diagnostic tool"), None),
                };
                match Command::new("/bin/busybox").args(&args).output() {
                    Ok(out) => {
                        let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
                        if !out.stderr.is_empty() {
                            if !text.is_empty() {
                                text.push('\n');
                            }
                            text.push_str(&String::from_utf8_lossy(&out.stderr));
                        }
                        if text.len() > 4096 {
                            text.truncate(4096);
                        }
                        let mut o = Obj::new();
                        o.s("text", &text).b("ok", out.status.success());
                        ok(o.end())
                    }
                    Err(e) => err(500, &format!("diagnostic failed: {e}")),
                }
            }
            "klog" => {
                let text = Command::new("/bin/busybox")
                    .arg("dmesg")
                    .output()
                    .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
                    .unwrap_or_default();
                let mut arr = Obj::arr();
                let lines: Vec<&str> = text.lines().collect();
                for l in lines.iter().skip(lines.len().saturating_sub(200)) {
                    arr.str(l);
                }
                ok(arr.end())
            }
            "routes" => {
                let mut rarr = Obj::arr();
                for l in fs::read_to_string("/proc/net/route")
                    .unwrap_or_default()
                    .lines()
                    .skip(1)
                {
                    let f: Vec<&str> = l.split_whitespace().collect();
                    if f.len() < 8 {
                        continue;
                    }
                    let ip_hex = |s: &str| {
                        u32::from_str_radix(s, 16)
                            .ok()
                            .map(|v| Ipv4Addr::from(v.to_le_bytes()).to_string())
                            .unwrap_or_default()
                    };
                    let mut o = Obj::new();
                    o.s("dev", f[0])
                        .s("dst", &ip_hex(f[1]))
                        .s("gw", &ip_hex(f[2]))
                        .s("mask", &ip_hex(f[7]))
                        .s("flags", f[3])
                        .s("metric", f[6]);
                    rarr.item(&o.end());
                }
                let mut aarr = Obj::arr();
                for l in fs::read_to_string("/proc/net/arp")
                    .unwrap_or_default()
                    .lines()
                    .skip(1)
                {
                    let f: Vec<&str> = l.split_whitespace().collect();
                    if f.len() < 6 {
                        continue;
                    }
                    let mut o = Obj::new();
                    o.s("ip", f[0])
                        .s("mac", f[3])
                        .s("dev", f[5])
                        .s("flags", f[2]);
                    aarr.item(&o.end());
                }
                let mut o = Obj::new();
                o.raw("routes", &rarr.end()).raw("arp", &aarr.end());
                ok(o.end())
            }
            "leases" => {
                let mut arr = Obj::arr();
                for l in fs::read_to_string("/run/dnsmasq/leases")
                    .unwrap_or_default()
                    .lines()
                {
                    let f: Vec<&str> = l.split_whitespace().collect();
                    if f.len() < 4 {
                        continue;
                    }
                    let mut o = Obj::new();
                    o.s("exp", f[0])
                        .s("mac", f[1])
                        .s("ip", f[2])
                        .s("host", if f[3] == "*" { "" } else { f[3] });
                    arr.item(&o.end());
                }
                ok(arr.end())
            }
            "portstats" => {
                let links = self.net.links();
                let mut names = vec![self.phys.clone()];
                names.extend(self.ports.iter().cloned());
                let rd = |p: &str, f: &str| {
                    fs::read_to_string(format!("/sys/class/net/{p}/{f}"))
                        .ok()
                        .and_then(|s| s.trim().parse::<u64>().ok())
                        .unwrap_or(0)
                };
                let mut arr = Obj::arr();
                for name in names {
                    let lk = links.iter().find(|l| l.name == name);
                    let (spd, full) = link_speed(&name);
                    let mut o = Obj::new();
                    o.s("name", &name)
                        .b("admin_up", lk.is_some_and(|l| l.up))
                        .b("up", lk.is_some_and(|l| l.carrier))
                        .n("speed", spd as u64)
                        .b("full", full)
                        .n("mtu", lk.map_or(1500, |l| l.mtu as u64))
                        .n("rx", rd(&name, "statistics/rx_bytes"))
                        .n("tx", rd(&name, "statistics/tx_bytes"))
                        .n("rx_err", rd(&name, "statistics/rx_errors"))
                        .n("tx_err", rd(&name, "statistics/tx_errors"))
                        .n("rx_drop", rd(&name, "statistics/rx_dropped"))
                        .n("tx_drop", rd(&name, "statistics/tx_dropped"));
                    arr.item(&o.end());
                }
                ok(arr.end())
            }
            "portset" => {
                let port = a("port");
                if port != self.phys && !self.ports.iter().any(|p| p == port) {
                    return (err(400, "unknown port"), None);
                }
                let Some(idx) = self.net.link(port).map(|l| l.idx) else {
                    return (err(404, "port not found"), None);
                };
                let up_s = a("up");
                if up_s == "0" || up_s == "1" {
                    let _ = self.net.up(idx, up_s == "1");
                }
                let mtu_s = a("mtu");
                if !mtu_s.is_empty() {
                    let Ok(mtu) = mtu_s.parse::<u32>() else {
                        return (err(400, "invalid MTU"), None);
                    };
                    if !(576..=1500).contains(&mtu) {
                        return (err(400, "MTU must be 576-1500"), None);
                    }
                    let _ = Command::new("/bin/busybox")
                        .args(["ip", "link", "set", port, "mtu", &mtu.to_string()])
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status();
                }
                self.logs(&format!("port {port} updated (up={up_s}, mtu={mtu_s})"));
                done()
            }
            "dnsblocked" => {
                let mut arr = Obj::arr();
                for l in fs::read_to_string(crate::dns::BLOCKED_LOG)
                    .unwrap_or_default()
                    .lines()
                {
                    let mut p = l.split_ascii_whitespace();
                    let (Some(ts), Some(cnt), Some(dom)) = (p.next(), p.next(), p.next()) else {
                        continue;
                    };
                    let mut o = Obj::new();
                    o.n("ts", ts.parse().unwrap_or(0))
                        .n("count", cnt.parse().unwrap_or(1))
                        .s("domain", dom);
                    arr.item(&o.end());
                }
                ok(arr.end())
            }
            "dnsallow" => {
                let dom = a("domain").trim().to_ascii_lowercase();
                if let Err(e) = conf::check(&conf::T::Host, &dom) {
                    return (err(400, e), None);
                }
                if self.c.list("dns.allow").any(|(_, v)| v.eq_ignore_ascii_case(&dom)) {
                    return (done(), None);
                }
                let Some(slot) = (0..64)
                    .map(|i| format!("dns.allow.{i}"))
                    .find(|k| self.c.get(k).is_empty())
                else {
                    return (err(400, "whitelist is full (max 64 entries)"), None);
                };
                let mut n = self.c.clone();
                if let Err(e) = change(&mut n, &slot, &dom) {
                    return (e, None);
                }
                let r = self.commit(n);
                if r.0 == 200 {
                    self.dirty = true;
                }
                r
            }
            "ddnsnow" => {
                if !self.c.on("ddns.on") || self.c.get("ddns.url").is_empty() {
                    return (err(400, "enable DDNS and set an HTTPS update URL first"), None);
                }
                self.ddns_at = None;
                self.ddns_ip = None;
                done()
            }
            "profiles" => ok(self.profiles_json()),
            "profsave" => {
                let slot = match a("slot") {
                    "0" => "prof.0",
                    "1" => "prof.1",
                    "2" => "prof.2",
                    _ => return (err(400, "invalid profile slot (use 0, 1, or 2)"), None),
                };
                let name = a("name").trim();
                if name.is_empty() || name.len() > 32 {
                    return (err(400, "profile name must be 1 to 32 characters"), None);
                }
                let mut parts = vec![crate::svc::hexs(name)];
                for k in PROF_KEYS {
                    parts.push(crate::svc::hexs(self.c.get(k)));
                }
                let enc = parts.join(":");
                let mut n = self.c.clone();
                if let Err(e) = n.set(slot, &enc) {
                    return (err(400, &e), None);
                }
                self.commit(n)
            }
            "profapply" => {
                let slot = match a("slot") {
                    "0" => "prof.0",
                    "1" => "prof.1",
                    "2" => "prof.2",
                    _ => return (err(400, "invalid profile slot (use 0, 1, or 2)"), None),
                };
                let raw = self.c.get(slot).to_string();
                if raw.is_empty() {
                    return (err(404, "profile slot is empty"), None);
                }
                let parts: Vec<&str> = raw.split(':').collect();
                if parts.len() != PROF_KEYS.len() + 1 {
                    return (err(400, "saved profile format is invalid"), None);
                }
                let mut n = self.c.clone();
                for (i, k) in PROF_KEYS.iter().enumerate() {
                    let Some(bytes) = crate::svc::unhexs(parts[i + 1]) else {
                        return (err(400, "saved profile is corrupted"), None);
                    };
                    let val = String::from_utf8_lossy(&bytes).into_owned();
                    if let Err(e) = change(&mut n, k, &val) {
                        return (e, None);
                    }
                }
                let r = self.commit(n);
                if r.0 == 200 {
                    self.dirty = true;
                }
                r
            }
            "profdel" => {
                let slot = match a("slot") {
                    "0" => "prof.0",
                    "1" => "prof.1",
                    "2" => "prof.2",
                    _ => return (err(400, "invalid profile slot (use 0, 1, or 2)"), None),
                };
                let mut n = self.c.clone();
                if let Err(e) = n.set(slot, "") {
                    return (err(400, &e), None);
                }
                self.commit(n)
            }
            "log" => {
                let mut o = Obj::arr();
                for l in &self.log {
                    o.str(l);
                }
                ok(o.end())
            }
            "config" => {
                let mut o = Obj::new();
                for d in conf::DEFS
                    .iter()
                    .filter(|d| d.max == 0 && d.k != K::Internal)
                {
                    let v = self.c.get(d.key);
                    o.s(
                        d.key,
                        if d.k == K::Secret && !v.is_empty() {
                            MASK
                        } else {
                            v
                        },
                    );
                }
                for (k, v) in self.c.iter() {
                    if conf::find(k).is_some_and(|d| d.max > 0) {
                        o.s(k, v);
                    }
                }
                ok(o.end())
            }
            "set" => {
                let mut n = self.c.clone();
                for (k, v) in &j {
                    if let Err(e) = change(&mut n, k, v) {
                        return (e, None);
                    }
                }
                if let Err(m) = n.servers(&self.c) {
                    return (err(400, &m), None);
                }
                let r = self.commit(n);
                if r.0 == 200 {
                    self.dirty = true
                }
                r
            }
            "passwd" => match self.password(ip, a("old"), None) {
                Err(e) => e,
                Ok(()) => match weak(a("password"), self.pin.as_deref()) {
                    Some(m) => err(400, m),
                    None => {
                        let mut n = self.c.clone();
                        if !a("user").is_empty()
                            && let Err(m) = n.set("admin.name", a("user"))
                        {
                            return (err(400, &m.replace("admin.name", "the user name")), None);
                        }
                        let _ = n.set("admin.pass", &pwhash(a("password")));
                        let r = self.commit(n);
                        if r.0 == 200 {
                            self.sess.clear();
                            self.login(ip)
                        } else {
                            r
                        }
                    }
                },
            },
            "radio" => {
                if self.wifi == "starting" {
                    err(409, "the radio is starting")
                } else {
                    let _ = self.c.set("radio.state", "");
                    self.start_wifi();
                    done()
                }
            }
            "diag" => {
                let mut o = Obj::new();
                o.s("text", &self.diag());
                ok(o.end())
            }
            "wgpeer" => self.wgpeer(a("name"), a("split") == "1"),
            "wgkey" => {
                let k = sys::random::<32>();
                let mut o = Obj::new();
                o.s("key", &conf::b64(&k))
                    .s("pub", &conf::b64(&sys::x25519_pub(&k)));
                ok(o.end())
            }
            "backup" => {
                if a("password").len() < 10 {
                    err(400, "use a backup password of at least 10 characters")
                } else {
                    let s = sys::random::<16>();
                    let mut b = s.to_vec();
                    b.extend(sys::lock(
                        &sys::argon2(a("password").as_bytes(), &s),
                        self.c.text().as_bytes(),
                    ));
                    let mut o = Obj::new();
                    o.s("data", &format!("A8BACKUP1 {}", conf::b64(&b)));
                    ok(o.end())
                }
            }
            "restore" => {
                let t = a("data")
                    .trim()
                    .strip_prefix("A8BACKUP1 ")
                    .and_then(conf::unb64)
                    .filter(|b| b.len() > 56)
                    .and_then(|b| {
                        let s: [u8; 16] = b[..16].try_into().ok()?;
                        sys::unlock(&sys::argon2(a("password").as_bytes(), &s), &b[16..])
                    })
                    .and_then(|t| String::from_utf8(t).ok());
                match t {
                    None => err(400, "wrong backup password or damaged file"),
                    Some(t) => {
                        let (n, bad) = Conf::parse(&t);
                        if !n.on("setup.done") || n.get("admin.pass").is_empty() {
                            err(400, "the backup is incomplete")
                        } else {
                            let r = self.commit(n);
                            if r.0 == 200 {
                                self.dirty = true;
                                for b in bad {
                                    self.logs(&format!("restore: {b}"))
                                }
                                self.sess.clear();
                                (200, "!".into(), "{}".into())
                            } else {
                                r
                            }
                        }
                    }
                }
            }
            "image" => match self.image.as_ref().map(sys::Map::seal) {
                Some(Ok(m)) => match crate::image::check(&m) {
                    Ok(i) => {
                        let mut o = Obj::new();
                        o.s("version", &i.version)
                            .b("signed", i.signed)
                            .n("size", i.len as u64);
                        ok(o.end())
                    }
                    Err(e) => {
                        self.image = None;
                        err(400, e)
                    }
                },
                _ => {
                    self.image = None;
                    err(400, "nothing was uploaded")
                }
            },
            "flash" => match if uid == 0 {
                Ok(())
            } else {
                self.password(ip, a("password"), None)
            } {
                Err(e) => e,
                Ok(()) => match self.image.as_ref().map(sys::Map::seal) {
                    Some(Ok(m)) => match crate::image::check(&m) {
                        Ok(i) if i.signed || a("unsigned") == "1" => {
                            self.logs(&format!("updating firmware to {}", i.version));
                            self.later = Some((Later::Flash, Instant::now()));
                            done()
                        }
                        Ok(_) => err(400, "this file is not signed with your update key"),
                        Err(e) => err(400, e),
                    },
                    _ => err(400, "upload the file first"),
                },
            },
            // Test firmware only (a8.test=): a shell command for the logged-in owner, at most 20 seconds.
            "sh" if SHELL && self.test.is_some() => {
                let mut o = Obj::new();
                o.s("out", &self.shell(a("cmd")));
                ok(o.end())
            }
            "reboot" => {
                if a("page") == "1" {
                    page_next()
                }
                self.later = Some((Later::Reboot, Instant::now()));
                done()
            }
            "factory" => {
                let r = if uid == 0 {
                    Ok(())
                } else {
                    self.password(ip, a("password"), None)
                };
                match r {
                    Err(e) => e,
                    Ok(()) => {
                        self.later = Some((Later::Factory, Instant::now()));
                        done()
                    }
                }
            }
            _ => err(404, "unknown request"),
        };
        (r, None)
    }
    /// First start: the admin's name and password, the Wi-Fi, and any other setting (where the internet comes from, the
    /// management tunnel). All of it is saved in one step, or nothing.
    fn setup(&mut self, ip: &str, j: &[(String, String)]) -> Reply {
        if self.ready() {
            return err(409, "already set up");
        }
        let a = |k: &str| j.iter().find(|x| x.0 == k).map_or("", |x| x.1.as_str());
        let (pw, ssid, key) = (a("password"), a("ssid"), a("key"));
        if let Some(m) = weak(pw, self.pin.as_deref()) {
            return err(400, m);
        }
        if key == pw {
            return err(400, "use different passwords for the router and the Wi-Fi");
        }
        let mut n = self.c.clone();
        for (k, v) in [("wifi.ssid", ssid), ("wifi.key", key)] {
            if !v.is_empty()
                && let Err(m) = n.set(k, v)
            {
                return err(400, &m);
            }
        }
        if !self.radios.is_empty() && key.is_empty() {
            return err(400, "choose a Wi-Fi password");
        }
        for (k, v) in j {
            if !matches!(k.as_str(), "password" | "user" | "ssid" | "key")
                && let Err(e) = change(&mut n, k, v)
            {
                return e;
            }
        }
        if let Err(m) = n.set("admin.name", a("user")) {
            return err(400, &m.replace("admin.name", "the user name"));
        }
        let _ = n.set("admin.pass", &pwhash(pw));
        let _ = n.set("setup.done", "1");
        let r = self.commit(n);
        if r.0 != 200 {
            return r;
        }
        self.dirty = true;
        self.logs("set-up finished, internet sharing is on");
        self.login(ip)
    }
    fn wgpeer(&mut self, name: &str, split: bool) -> Reply {
        let mut n = self.c.clone();
        if !n.on("wg.on") {
            return err(400, "turn the WireGuard server on first");
        }
        let (Some(srv), Some((sip, len))) =
            (conf::key32(n.get("wg.key")), conf::cidr4(n.get("wg.ip")))
        else {
            return err(500, "server key missing");
        };
        let used: Vec<u32> = n
            .recs("wg.peer")
            .filter_map(|(_, r)| r[4].parse().ok())
            .chain([u32::from(sip) & !conf::mask(len)])
            .collect();
        let Some(h) = (2..(!conf::mask(len)).min(255)).find(|h| !used.contains(h)) else {
            return err(400, "the WireGuard network is full");
        };
        let Some(slot) = (0..16).find(|i| !n.list("wg.peer").any(|(j, _)| j == *i)) else {
            return err(400, "at most 16 WireGuard devices");
        };
        let (k, psk) = (sys::random::<32>(), conf::b64(&sys::random::<32>()));
        if let Err(m) = n.set(
            &format!("wg.peer.{slot}"),
            &format!("1|{name}|{}|{psk}|{h}", conf::b64(&sys::x25519_pub(&k))),
        ) {
            return err(400, &m);
        }
        let host = if n.get("wg.host").is_empty() {
            self.v4
                .ip
                .map_or("YOUR-ADDRESS".into(), |a| a.0.to_string())
        } else {
            n.get("wg.host").to_string()
        };
        let (l, ll) = svc::lan(&n);
        let nets = if split {
            format!(
                "{}/{ll}, {}/{len}",
                Ipv4Addr::from(u32::from(l) & conf::mask(ll)),
                Ipv4Addr::from(u32::from(sip) & conf::mask(len))
            )
        } else {
            "0.0.0.0/0, ::/0".into()
        };
        let t = format!(
            "[Interface]\nPrivateKey = {}\nAddress = {}/32\nDNS = {sip}\n\n[Peer]\nPublicKey = {}\nPresharedKey = {psk}\nEndpoint = {host}:{}\nAllowedIPs = {nets}\nPersistentKeepalive = 25\n",
            conf::b64(&k),
            host_in(sip, len, h),
            conf::b64(&sys::x25519_pub(&srv)),
            n.num("wg.port")
        );
        let r = self.commit(n);
        if r.0 != 200 {
            return r;
        }
        self.dirty = true;
        let mut o = Obj::new(); // the private key is shown once and not kept
        o.s("conf", &t);
        ok(o.end())
    }
    fn profiles_json(&self) -> String {
        let dec = |h: &str| {
            crate::svc::unhexs(h)
                .map(|b| String::from_utf8_lossy(&b).into_owned())
                .unwrap_or_default()
        };
        let mut arr = Obj::arr();
        for (i, slot) in ["prof.0", "prof.1", "prof.2"].iter().enumerate() {
            let raw = self.c.get(slot);
            if raw.is_empty() {
                continue;
            }
            let p: Vec<&str> = raw.split(':').collect();
            if p.len() != PROF_KEYS.len() + 1 {
                continue;
            }
            let get = |k: &str| {
                PROF_KEYS
                    .iter()
                    .position(|x| *x == k)
                    .map(|idx| dec(p[idx + 1]))
                    .unwrap_or_default()
            };
            let mut o = Obj::new();
            o.n("slot", i as u64)
                .s("name", &dec(p[0]))
                .s("mode", &get("sys.mode"))
                .s("ap_proto", &get("ap.proto"))
                .s("lan_ip", &get("lan.ip"))
                .s("up_on", &get("uplink.on"))
                .s("up_ssid", &get("uplink.ssid"))
                .s("ssid", &get("wifi.ssid"))
                .s("country", &get("wifi.country"))
                .s("roam", &get("wifi.roam"))
                .s("usteer", &get("wifi.usteer"));
            arr.item(&o.end());
        }
        arr.end()
    }
    fn procs_json(&self) -> String {
        let total_kb = meminfo("MemTotal").max(1);
        let mut rows: Vec<(u32, String, u64, String)> = Vec::new();
        if let Ok(rd) = fs::read_dir("/proc") {
            for e in rd.flatten() {
                let Ok(pid) = e.file_name().to_string_lossy().parse::<u32>() else {
                    continue;
                };
                let d = format!("/proc/{pid}");
                let st = fs::read_to_string(format!("{d}/status")).unwrap_or_default();
                let mut name = String::new();
                let mut rss = 0u64;
                let mut state = String::new();
                for l in st.lines() {
                    if let Some(v) = l.strip_prefix("Name:\t") {
                        name = v.trim().to_string();
                    } else if let Some(v) = l.strip_prefix("State:\t") {
                        state = v.split_whitespace().next().unwrap_or("").to_string();
                    } else if let Some(v) = l.strip_prefix("VmRSS:\t") {
                        rss = v
                            .split_whitespace()
                            .next()
                            .and_then(|x| x.parse().ok())
                            .unwrap_or(0);
                    }
                }
                let raw_cmd = fs::read(format!("{d}/cmdline")).unwrap_or_default();
                let cmd = if raw_cmd.is_empty() {
                    format!("[{name}]")
                } else {
                    raw_cmd
                        .split(|&b| b == 0)
                        .filter(|s| !s.is_empty())
                        .map(|s| String::from_utf8_lossy(s).into_owned())
                        .collect::<Vec<_>>()
                        .join(" ")
                };
                rows.push((pid, cmd, rss, state));
            }
        }
        rows.sort_by_key(|r| r.0);
        let mut arr = Obj::arr();
        for (pid, cmd, rss, state) in rows {
            let mut o = Obj::new();
            o.n("pid", pid as u64)
                .s("cmd", &cmd.chars().take(120).collect::<String>())
                .n("rss", rss)
                .n("mem_pct", rss * 100 / total_kb)
                .s("state", &state);
            arr.item(&o.end());
        }
        arr.end()
    }
    fn traffic_totals(&self, links: &[crate::net::Link]) -> (u64, u64) {
        if self.ap_mode() {
            // In Dumb AP mode br-lan only counts CPU-bound frames; sum physical switch & Wi-Fi ports.
            links
                .iter()
                .filter(|x| {
                    x.name == self.phys
                        || self.ports.iter().any(|p| p == &x.name)
                        || x.name.starts_with("wlan")
                        || x.name == "uplink"
                })
                .fold((0u64, 0u64), |(r, t), x| (r + x.rx, t + x.tx))
        } else {
            let wan = self.wan();
            links
                .iter()
                .find(|l| l.name == wan)
                .map_or((0, 0), |wl| (wl.rx, wl.tx))
        }
    }
    fn sample_cpu(&mut self) {
        if self.cpu.0.is_some() && self.cpu_at.elapsed() < Duration::from_secs(10) {
            return;
        }
        self.cpu_at = Instant::now();
        if let Some((tot, idle)) = read_cpu_stat() {
            if let Some((pt, pi)) = self.cpu.0 {
                let dt = tot.saturating_sub(pt);
                if dt > 0 {
                    let di = idle.saturating_sub(pi);
                    let pct = (dt.saturating_sub(di).saturating_mul(100) / dt).min(100) as u8;
                    self.cpu.1 = pct;
                    if self.cpu_hist.len() >= 60 {
                        self.cpu_hist.pop_front();
                    }
                    self.cpu_hist.push_back(pct);
                }
            }
            self.cpu.0 = Some((tot, idle));
        }
        let links = self.net.links();
        let (rx, tx) = self.traffic_totals(&links);
        let now_i = Instant::now();
        if let Some((pr, pt, pi)) = self.rate_prev {
            let ms = now_i.duration_since(pi).as_millis() as u64;
            if ms >= 1000 {
                let r_bps = rx.saturating_sub(pr).saturating_mul(1000) / ms;
                let t_bps = tx.saturating_sub(pt).saturating_mul(1000) / ms;
                if self.rate_hist.len() >= 60 {
                    self.rate_hist.pop_front();
                }
                self.rate_hist.push_back((r_bps, t_bps));
            }
        }
        self.rate_prev = Some((rx, tx, now_i));
    }
    fn status(&mut self) -> String {
        let links = self.net.links();
        let l = |n: &str| {
            links
                .iter()
                .find(|l| l.name == n)
                .cloned()
                .unwrap_or_default()
        };
        let up = |t: Option<Instant>| t.map_or(0, |t| t.elapsed().as_secs());
        let mut o = Obj::new();
        o.s("version", VERSION)
            .s("mode", self.c.get("sys.mode"))
            .b("offload", !self.ap_mode() && !self.c.on("sqm.on") && self.wan() != "ppp0")
            .b("dns_ok", self.lists_ok)
            .n("uptime", self.boot.elapsed().as_secs())
            .n("time", now() as u64)
            .b("synced", self.clock.synced)
            .b("crashed", last_crash().is_some())
            .b("proven", self.proven)
            .b("online", self.carrier && self.online())
            .b("saved", self.store.persistent())
            .b("firewall", !self.fw_error);
        let mut w = Obj::new();
        let (rx_tot, tx_tot) = self.traffic_totals(&links);
        w.b(
            "cable",
            if self.up() {
                self.join.on
            } else {
                l(&self.phys).carrier
            },
        )
        .s("proto", self.c.get("wan.proto"))
        .s(
            "ip",
            &self
                .v4
                .ip
                .filter(|_| !self.v4.clash)
                .map_or(String::new(), |a| a.0.to_string()),
        )
        .s("gw", &self.v4.gw.map_or(String::new(), |a| a.to_string()))
        .b("clash", self.v4.clash)
        .n("up", up(self.v4.up))
        .n("rx", rx_tot)
        .n("tx", tx_tot)
        .s(
            "ip6",
            &self
                .v6
                .addrs
                .first()
                .map_or(String::new(), |a| a.ip.to_string()),
        )
        .s(
            "net6",
            &self
                .v6
                .prefixes
                .first()
                .map_or(String::new(), |a| format!("{}/{}", a.ip, a.len)),
        );
        let mut d = Obj::arr();
        for x in &self.v4.dns {
            d.str(&x.to_string());
        }
        w.raw("dns", &d.end());
        if !self.up() {
            let (ws, wf) = link_speed(&self.phys);
            w.n("speed", ws as u64).b("full", wf);
        }
        if self.up() {
            let p = crate::radio::peers(l("uplink").idx).into_iter().next();
            let mut u = Obj::new();
            u.s("ssid", self.c.get("uplink.ssid"))
                .s("band", self.c.get("uplink.band"))
                .b("on", self.join.on)
                .b("wds", self.wds_mode())
                .s("why", self.up_why())
                .n(
                    "chan",
                    if self.join.on {
                        self.join.chan as u64
                    } else {
                        0
                    },
                )
                .s(
                    "signal",
                    &p.as_ref().map_or(String::new(), |p| p.1.to_string()),
                )
                .s("link", p.as_ref().map_or("", |p| &p.2));
            w.raw("wifi", &u.end());
        }
        o.raw("wan", &w.end());
        let mut d = Obj::arr();
        for p in &self.ports {
            let (spd, full) = link_speed(p);
            let mut q = Obj::new();
            q.s("name", p)
                .b("up", l(p).carrier)
                .n("speed", spd as u64)
                .b("full", full);
            d.item(&q.end());
        }
        o.raw("ports", &d.end());
        {
            let (ws, wf) = link_speed(&self.phys);
            let wl = l(&self.phys);
            let mut wp = Obj::new();
            wp.s("name", &self.phys)
                .b("up", wl.carrier)
                .n("speed", ws as u64)
                .b("full", wf)
                .s("mac", &mac_s(&wl.mac))
                .n("rx", wl.rx)
                .n("tx", wl.tx);
            o.raw("wan_port", &wp.end());
        }
        {
            let mut ifa = Obj::arr();
            let br = l("br-lan");
            let mut bi = Obj::new();
            let br_ip = if self.ap_mode() {
                self.v4
                    .ip
                    .filter(|_| !self.v4.clash)
                    .map(|a| format!("{}/{}", a.0, a.1))
                    .unwrap_or_else(|| self.c.get("lan.ip").to_string())
            } else {
                self.c.get("lan.ip").to_string()
            };
            bi.s("id", "lan")
                .s("dev", "br-lan")
                .s(
                    "proto",
                    if self.ap_mode() {
                        if self.c.get("ap.proto") == "dhcp" {
                            "DHCP client"
                        } else {
                            "Static address"
                        }
                    } else if self.c.on("dhcp.on") {
                        "Static + DHCP server"
                    } else {
                        "Static address"
                    },
                )
                .b("up", br.up)
                .b("carrier", br.carrier)
                .s("mac", &mac_s(&br.mac))
                .n("rx", br.rx)
                .n("tx", br.tx)
                .s("ip", &br_ip)
                .n("uptime", self.boot.elapsed().as_secs());
            ifa.item(&bi.end());
            if !self.ap_mode() {
                let wdev = self.wan().to_string();
                let wl = l(&wdev);
                let mut wi = Obj::new();
                wi.s("id", "wan")
                    .s("dev", &wdev)
                    .s(
                        "proto",
                        if self.up() {
                            "Wi-Fi STA"
                        } else {
                            self.c.get("wan.proto")
                        },
                    )
                    .b("up", wl.up)
                    .b("carrier", if self.up() { self.join.on } else { wl.carrier })
                    .s("mac", &mac_s(&wl.mac))
                    .n("rx", wl.rx)
                    .n("tx", wl.tx)
                    .s(
                        "ip",
                        &self
                            .v4
                            .ip
                            .filter(|_| !self.v4.clash)
                            .map_or(String::new(), |a| format!("{}/{}", a.0, a.1)),
                    )
                    .n("uptime", up(self.v4.up));
                ifa.item(&wi.end());
            } else if self.wds_mode() {
                let ul = l("uplink");
                let mut wi = Obj::new();
                wi.s("id", "uplink")
                    .s("dev", "uplink")
                    .s("proto", "WDS 4addr STA")
                    .b("up", ul.up)
                    .b("carrier", self.join.on)
                    .s("mac", &mac_s(&ul.mac))
                    .n("rx", ul.rx)
                    .n("tx", ul.tx)
                    .s("ip", "")
                    .n("uptime", self.boot.elapsed().as_secs());
                ifa.item(&wi.end());
            }
            for (idx, (adev, (aip, alen), masq, _)) in self.active_aux().into_iter().enumerate() {
                let al = l(&adev);
                let mut ai = Obj::new();
                let id = if idx == 0 {
                    "aux".to_string()
                } else {
                    format!("aux{}", idx + 1)
                };
                ai.s("id", &id)
                    .s("dev", &adev)
                    .s(
                        "proto",
                        if masq {
                            "Static (NAT)"
                        } else {
                            "Static (routed)"
                        },
                    )
                    .b("up", al.up)
                    .b("carrier", al.carrier)
                    .s("mac", &mac_s(&al.mac))
                    .n("rx", al.rx)
                    .n("tx", al.tx)
                    .s("ip", &format!("{aip}/{alen}"))
                    .n("uptime", self.boot.elapsed().as_secs());
                ifa.item(&ai.end());
            }
            if self.c.on("wg.on") {
                let gl = l("wg0");
                let mut gi = Obj::new();
                gi.s("id", "wg0")
                    .s("dev", "wg0")
                    .s("proto", "WireGuard VPN")
                    .b("up", gl.up)
                    .b("carrier", gl.up)
                    .s("mac", "")
                    .n("rx", gl.rx)
                    .n("tx", gl.tx)
                    .s("ip", self.c.get("wg.ip"))
                    .n("uptime", self.boot.elapsed().as_secs());
                ifa.item(&gi.end());
            }
            o.raw("ifaces", &ifa.end());
        }
        o.n("cpu", self.cpu.1 as u64);
        let mut ch = Obj::arr();
        for &v in &self.cpu_hist {
            ch.item(&v.to_string());
        }
        o.raw("cpu_hist", &ch.end());
        let mut rh = Obj::arr();
        for &(r, t) in &self.rate_hist {
            rh.item(&format!("[{r},{t}]"));
        }
        o.raw("rate_hist", &rh.end());
        let m = fs::read_to_string("/proc/meminfo").unwrap_or_default();
        let g = |k: &str| {
            m.lines()
                .find_map(|l| l.strip_prefix(k))
                .and_then(|v| v.trim().trim_end_matches(" kB").parse::<u64>().ok())
                .unwrap_or(0)
        };
        o.n("mem", g("MemTotal:")).n("free", g("MemAvailable:"));
        let zdisk_b: u64 = fs::read_to_string("/sys/block/zram0/disksize")
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0);
        if zdisk_b > 0 {
            let zused: u64 = fs::read_to_string("/proc/swaps")
                .unwrap_or_default()
                .lines()
                .find(|l| l.starts_with("/dev/zram0"))
                .and_then(|l| l.split_whitespace().nth(3))
                .and_then(|x| x.parse().ok())
                .unwrap_or(0);
            let mut z = Obj::new();
            z.n("disk_kb", zdisk_b / 1024).n("used_kb", zused);
            o.raw("zram", &z.end());
        }
        let cron_n = self.c.recs("cron").filter(|(_, r)| r.first() == Some(&"1")).count() as u64;
        o.n("cron_n", cron_n);
        o.s(
            "load",
            fs::read_to_string("/proc/loadavg")
                .unwrap_or_default()
                .split(' ')
                .next()
                .unwrap_or(""),
        );
        o.n(
            "conns",
            fs::read_to_string("/proc/sys/net/netfilter/nf_conntrack_count")
                .ok()
                .and_then(|s| s.trim().parse().ok())
                .unwrap_or(0),
        );
        o.n(
            "conns_max",
            fs::read_to_string("/proc/sys/net/netfilter/nf_conntrack_max")
                .ok()
                .and_then(|s| s.trim().parse().ok())
                .unwrap_or(6144),
        );
        {
            let mtd = |want: &str| -> u64 {
                fs::read_to_string("/proc/mtd")
                    .unwrap_or_default()
                    .lines()
                    .find(|l| l.contains(&format!("\"{want}\"")))
                    .and_then(|l| l.split_whitespace().nth(1))
                    .and_then(|h| u64::from_str_radix(h, 16).ok())
                    .map(|b| b / 1024)
                    .unwrap_or(0)
            };
            let mut fo = Obj::new();
            fo.n("fw_kb", mtd("firmware"))
                .n("rootfs_kb", mtd("rootfs"))
                .n("cfg_kb", mtd("config"));
            o.raw("flash", &fo.end());
        }
        let st: Vec<u64> = fs::read_to_string("/run/dns/stat")
            .unwrap_or_default()
            .split(' ')
            .filter_map(|x| x.parse().ok())
            .collect();
        if self.run.iter().any(|r| r.spec.name == "dns") && st.len() == 5 {
            let mut d = Obj::new();
            d.n("total", st[0])
                .n("blocked", st[1])
                .n("names", st[2])
                .b("tls", st[3] == 1);
            o.raw("dns", &d.end());
        }
        let mut d = Obj::arr();
        for r in &self.radios {
            let on = self.air[r.five as usize] && r.since.is_none();
            let mut q = Obj::new();
            q.s("dev", &r.dev).b("five", r.five).b("on", on);
            if r.since.is_some() {
                q.s("why", "listening for a free channel");
            } else if !on {
                q.s(
                    "why",
                    self.log
                        .iter()
                        .rev()
                        .find(|l| l.contains(&r.dev) || l.contains("hostapd"))
                        .and_then(|l| l.split_once(' '))
                        .map_or("", |l| l.1),
                );
            }
            d.item(&q.end());
        }
        o.raw("radios", &d.end()).s("wifi", &self.wifi);
        if self.c.on("ddns.on") {
            let mut dd = Obj::new();
            dd.b("ok", self.ddns_ok)
                .s("ip", &self.ddns_ip.map_or(String::new(), |a| a.to_string()))
                .b("ran", self.ddns_at.is_some());
            o.raw("ddns", &dd.end());
        }
        if WITH_ROAMING && self.c.on("wifi.usteer") {
            let mut u = Obj::arr();
            for p in &self.usteer.peers {
                let mut q = Obj::new();
                q.s("name", &p.name)
                    .s("ssid", &p.ssid)
                    .s("bssid", &mac_s(&p.bssid))
                    .n("freq", p.freq.max(0) as u64)
                    .n("chan", p.channel.max(0) as u64)
                    .n("assoc", p.n_assoc.max(0) as u64)
                    .n("load", p.load.max(0) as u64)
                    .n("age", p.seen.elapsed().as_secs());
                u.item(&q.end());
            }
            o.raw("usteer", &u.end());
        }
        if let Ok(mut g) = Wg::new() {
            let t = now() as u64;
            for (dev, key) in [("wg0", "wg"), ("wgvpn", "vpn"), ("wgmgmt", "mgmt")] {
                if links.iter().any(|l| l.name == dev) {
                    let mut d = Obj::arr();
                    for s in g.stats(dev) {
                        let mut q = Obj::new();
                        q.s("key", &conf::b64(&s.key))
                            .s("from", &s.endpoint)
                            .n(
                                "ago",
                                if s.seen == 0 {
                                    0
                                } else {
                                    t.saturating_sub(s.seen).max(1)
                                },
                            )
                            .n("rx", s.rx)
                            .n("tx", s.tx);
                        d.item(&q.end());
                    }
                    o.raw(key, &d.end());
                }
            }
        }
        if let Some(k) = conf::key32(self.c.get("wg.key")) {
            o.s("wgpub", &conf::b64(&sys::x25519_pub(&k)));
        }
        let mut d = Obj::new();
        for r in &self.run {
            d.n(
                r.spec.name,
                if r.pid().is_some() {
                    r.starts as u64
                } else {
                    0
                },
            );
        }
        o.raw("svc", &d.end());
        o.end()
    }
    fn devices(&mut self) -> String {
        let links = self.net.links();
        let idx = |n: &str| links.iter().find(|l| l.name == n).map_or(0, |l| l.idx);
        let (lan, guest) = (idx("br-lan"), idx("br-guest"));
        struct D {
            mac: String,
            ip: String,
            ip6: String,
            name: String,
            iface: String,
            guest: bool,
            on: bool,
            signal: String,
        }
        let mut v: Vec<D> = Vec::new();
        for l in fs::read_to_string("/run/dnsmasq/leases")
            .unwrap_or_default()
            .lines()
        {
            let p: Vec<&str> = l.split(' ').collect();
            if p.len() >= 4 && conf::mac(p[1]).is_some() {
                v.push(D {
                    mac: p[1].into(),
                    ip: p[2].into(),
                    ip6: String::new(),
                    name: if p[3] == "*" {
                        String::new()
                    } else {
                        p[3].into()
                    },
                    iface: "LAN".into(),
                    guest: false,
                    on: false,
                    signal: String::new(),
                })
            }
        }
        for n in self.net.neigh() {
            if n.idx != lan && n.idx != guest
                || n.idx == 0
                || n.state & 0xe2 != 0 && n.state & 0x1e == 0
            {
                continue;
            }
            let m = mac_s(&n.mac);
            let i = v.iter().position(|d| d.mac == m).unwrap_or_else(|| {
                v.push(D {
                    mac: m,
                    ip: String::new(),
                    ip6: String::new(),
                    name: String::new(),
                    iface: if n.idx == guest { "guest" } else { "LAN" }.into(),
                    guest: false,
                    on: false,
                    signal: String::new(),
                });
                v.len() - 1
            });
            let d = &mut v[i];
            d.guest = n.idx == guest;
            if d.guest {
                d.iface = "guest".into();
            }
            d.on |= n.state & 0x1a != 0;
            match n.ip {
                IpAddr::V4(a) => d.ip = a.to_string(),
                IpAddr::V6(a) => {
                    if a.segments()[0] & 0xffc0 != 0xfe80 {
                        d.ip6 = a.to_string()
                    }
                }
            }
        }
        for r in &self.radios {
            for b in [
                r.dev.clone(),
                format!("{}-iot", r.dev),
                format!("{}-guest", r.dev),
            ] {
                let is_guest = b.ends_with("-guest");
                for (m, s) in stations(&b) {
                    if let Some(d) = v.iter_mut().find(|d| d.mac == m) {
                        d.on = true;
                        d.signal = s;
                        d.iface = b.clone();
                        d.guest |= is_guest;
                    } else {
                        v.push(D {
                            mac: m,
                            ip: String::new(),
                            ip6: String::new(),
                            name: String::new(),
                            iface: b.clone(),
                            guest: is_guest,
                            on: true,
                            signal: s,
                        });
                    }
                }
            }
        }
        let mut o = Obj::arr();
        for d in v.iter().take(200) {
            let mut q = Obj::new();
            q.s("mac", &d.mac)
                .s("ip", &d.ip)
                .s("ip6", &d.ip6)
                .s("name", &d.name)
                .s("iface", &d.iface)
                .b("guest", d.guest)
                .b("on", d.on)
                .s("signal", &d.signal);
            o.item(&q.end());
        }
        o.end()
    }

    /// Everything that helps to find a fault or a bottleneck, as text. No keys and no passwords in it.
    fn diag(&mut self) -> String {
        let mut o = String::new();
        let mut add = |t: &str, s: &str| o += &format!("==== {t}\n{}\n", s.trim_end());
        add(
            "state",
            &format!(
                "{VERSION}, {}, up {} s, radio note \"{}\", Wi-Fi \"{}\"",
                fs::read_to_string("/proc/version")
                    .unwrap_or_default()
                    .trim(),
                self.boot.elapsed().as_secs(),
                self.c.get("radio.state").get(..3).unwrap_or(""),
                self.wifi
            ),
        );
        let c = &self.clock;
        add(
            "internet check",
            &format!(
                "online {}, time server answered {}, unanswered {}, next in {} s, clock set {}, name service {}",
                self.carrier && self.online(),
                c.net,
                c.miss,
                c.next.saturating_duration_since(Instant::now()).as_secs(),
                c.synced,
                fs::read_to_string("/run/dns/stat").unwrap_or_default()
            ),
        );
        let links = self.net.links();
        for l in &links {
            add(
                &format!("interface {}", l.name),
                &format!(
                    "up {} carrier {} mtu {} rx {} tx {}",
                    l.up, l.carrier, l.mtu, l.rx, l.tx
                ),
            )
        }
        if self.up() {
            add(
                "internet over Wi-Fi",
                &format!(
                    "{} (state {})\n{}\n{}",
                    self.up_why(),
                    self.join.state,
                    ctl("/run/uplink", "uplink", "SIGNAL_POLL").unwrap_or_default(),
                    ctl("/run/uplink", "uplink", "SCAN_RESULTS")
                        .unwrap_or_default()
                        .lines()
                        .take(30)
                        .collect::<Vec<_>>()
                        .join("\n")
                ),
            )
        }
        for l in links
            .iter()
            .filter(|l| l.name == "uplink" || l.name.starts_with("wlan"))
        {
            for p in crate::radio::peers(l.idx) {
                add(&format!("{} peer {}", l.name, mac_s(&p.0)), &p.2)
            }
        }
        for f in [
            "loadavg",
            "stat",
            "softirqs",
            "interrupts",
            "meminfo",
            "net/snmp",
            "net/softnet_stat",
        ] {
            let t = fs::read_to_string(format!("/proc/{f}")).unwrap_or_default();
            add(
                f,
                &t.lines()
                    .take(if f == "meminfo" { 24 } else { 60 })
                    .map(|l| {
                        if l.starts_with("intr") {
                            ""
                        } else {
                            l.trim_end()
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
            )
        }
        for d in fs::read_dir("/sys/kernel/debug/ieee80211")
            .into_iter()
            .flatten()
            .flatten()
        {
            for f in [
                "mt76/tx_stats",
                "mt76/queues",
                "mt76/ampdu_stat",
                "mt76/radio",
                "mt76/temperature",
            ] {
                if let Ok(t) = fs::read_to_string(d.path().join(f)) {
                    add(&format!("{} {f}", d.file_name().to_string_lossy()), &t)
                }
            }
        }
        add(
            "programs",
            &self
                .run
                .iter()
                .map(|r| {
                    format!(
                        "{} started {} times{}",
                        r.spec.name,
                        r.starts,
                        if r.pid().is_some() {
                            ""
                        } else {
                            ", NOT RUNNING"
                        }
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"),
        );
        add(
            "log",
            &self
                .log
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join("\n"),
        );
        if let Some(t) = last_crash() {
            add("before the crash", &t)
        }
        add("kernel", &crate::radio::kernel_text(48 * 1024));
        o
    }

    // --- time -----------------------------------------------------------------------------------
    /// Small SNTP client. Servers are asked by address, so it works before DNS does.
    fn sntp(&mut self) {
        if let Some((s, id)) = &self.clock.sock {
            let mut b = [0u8; 96];
            if let Ok(n) = s.recv(&mut b) {
                if let Some(t) = sntp_time(&b[..n], id, built()) {
                    let from = s
                        .peer_addr()
                        .map_or(Ipv4Addr::UNSPECIFIED.into(), |a| a.ip());
                    if public(from) {
                        (self.clock.net, self.clock.miss) = (true, 0)
                    }
                    let off = t - now();
                    if off.abs() > STEP && !self.vote(from, t) {
                        self.clock.sock = None;
                        self.clock.wait = self.clock.wait.min(16);
                        self.clock.next = Instant::now() + Duration::from_secs(1);
                        return;
                    }
                    self.clock.vote = None;
                    if off.abs() > 1 {
                        let _ = sys::set_clock(t);
                    }
                    if !self.clock.synced {
                        self.clock.synced = true;
                        self.logs("clock set from the internet");
                        self.services()
                    }
                    self.clock.sock = None;
                    // In Dumb AP mode there is no online() check; poll every 10 min once synced.
                    (self.clock.next, self.clock.wait) = (
                        Instant::now()
                            + Duration::from_secs(if self.ap_mode() { 600 } else { 64 }),
                        4,
                    );
                    return;
                }
            }
        }
        if !self.c.on("ntp.on")
            || Instant::now() < self.clock.next
            || self.v4.ip.is_none() && self.v6.gws.is_empty()
            || self.v4.clash
        {
            return;
        }
        if self.clock.sock.is_some() {
            self.clock.miss += 1;
            // no answer: ask our name service something, past the cache, so that online() has something to go by
            if !self.ap_mode() {
                let id = sys::random::<2>();
                let q = [
                    &id[..],
                    b"\x01\0\0\x01\0\0\0\0\0\0\x07example\x03com\0\0\x01\0\x01",
                ]
                .concat();
                let _ =
                    UdpSocket::bind("127.0.0.1:0").and_then(|s| s.send_to(&q, "127.0.0.1:5353"));
            }
        }
        if self
            .clock
            .ntp_at
            .is_none_or(|t| t.elapsed() > Duration::from_secs(6 * 3600))
        {
            self.clock.ntp_ips.clear();
            let dns_sa = if !self.ap_mode() {
                Some(SocketAddr::from(([127, 0, 0, 1], 5353)))
            } else {
                self.v4
                    .dns
                    .first()
                    .copied()
                    .or(self.v4.gw.map(IpAddr::from))
                    .map(|ip| SocketAddr::new(ip, 53))
            };
            let mut all_ok = true;
            for (_, h) in self.c.list("ntp.srv") {
                if let Ok(ip) = h.parse::<IpAddr>() {
                    self.clock.ntp_ips.push(ip);
                } else if let Some(sa) = dns_sa
                    && let Some(ip) = resolve_a(h, sa)
                {
                    self.clock.ntp_ips.push(ip);
                } else {
                    all_ok = false;
                }
            }
            // Retry after 60s if any hostname failed to resolve (e.g. early boot); otherwise cache 6h.
            self.clock.ntp_at = Some(if all_ok {
                Instant::now()
            } else {
                Instant::now() - Duration::from_secs(6 * 3600 - 60)
            });
        }
        let mut srv: Vec<IpAddr> = self.clock.ntp_ips.clone();
        if !self.clock.synced && self.c.on("ntp.dhcp") {
            srv.extend(self.v4.ntp.iter().copied());
        }
        srv.extend(
            [
                Ipv4Addr::new(162, 159, 200, 1),
                Ipv4Addr::new(216, 239, 35, 0),
                Ipv4Addr::new(162, 159, 200, 123),
                Ipv4Addr::new(129, 6, 15, 28),
            ]
            .map(IpAddr::from),
        );
        if !self.clock.synced {
            srv.extend(self.v4.gw.map(IpAddr::from))
        }
        let a = srv[self.clock.idx % srv.len()];
        self.clock.idx += 1;
        self.clock.next = Instant::now() + Duration::from_secs(self.clock.wait);
        if self.clock.idx % srv.len() == 0 {
            // quicker while a time waits to be confirmed: all servers are asked again within two minutes
            self.clock.wait =
                (self.clock.wait * 2).min(if self.clock.vote.is_some() { 16 } else { 64 })
        }
        let id = sys::random::<8>();
        let mut q = [0u8; 48];
        q[0] = 0x23;
        q[40..].copy_from_slice(&id);
        self.clock.sock = UdpSocket::bind(if a.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" })
            .and_then(|s| {
                s.set_nonblocking(true)?;
                s.connect((a, 123))?;
                s.send(&q)?;
                Ok(s)
            })
            .ok()
            .map(|s| (s, id));
    }

    /// A big step of the clock needs two servers that agree, at least one of them on the internet. If only one ever
    /// answers, its time is used after LONE seconds: better than none.
    fn vote(&mut self, from: IpAddr, t: i64) -> bool {
        match weigh(self.clock.vote.as_ref(), from, t, Instant::now()) {
            Weigh::Take => true,
            Weigh::Alone => {
                self.logs(&format!(
                    "clock: only {from} answers, its time is used although nobody confirms it"
                ));
                true
            }
            Weigh::Keep => false,
            Weigh::New => {
                self.clock.vote = Some(Vote {
                    from,
                    t,
                    at: Instant::now(),
                });
                false
            }
        }
    }
    /// Remember the time for the next start. The hub of the management tunnel refuses a handshake that is older than the
    /// last one it has seen, so a clock far behind keeps us out. It does not matter whether a time server has answered:
    /// without one the clock is the time saved last plus the time since then, still nearer to the truth than the old one.
    fn keep_time(&mut self) {
        let _ = self.c.set("time.last", &now().to_string());
    }

    fn tick(&mut self) {
        // From now on a crash restarts the router instead of leaving it on the factory's upload page.
        if !self.proven && self.boot.elapsed().as_secs() >= PROVEN {
            self.proven = ["web", "dnsmasq"].iter().all(|n| {
                self.run
                    .iter()
                    .any(|r| r.spec.name == *n && r.pid().is_some())
            }) && fs::write("/sys/module/a8_ramlog/parameters/proven", "1").is_ok();
        }
        let pipe = &self.pipe;
        svc::check(&mut self.run, &|| {
            pipe.as_ref()
                .and_then(|p| p.try_clone().ok())
                .map(Stdio::from)
        });
        // guests on different bands must not reach each other either (hostapd only separates them within one band)
        for r in &self.radios {
            let p = format!("/sys/class/net/{}-guest/brport/isolated", r.dev);
            if fs::read(&p).is_ok_and(|v| v.first() == Some(&b'0')) {
                let _ = fs::write(&p, "1");
            }
        }
        let mut fin = Vec::new();
        self.once.retain_mut(|(c, n)| match c.try_wait() {
            Ok(None) => true,
            s => {
                fin.push((*n, s.ok().flatten().is_some_and(|s| s.success())));
                false
            }
        });
        for (n, good) in fin {
            if n == "blockget" {
                self.lists_ok = good
            } else if n == "ddnsget" {
                self.ddns_ok = good;
                if good {
                    self.ddns_ip = self.ddns_sent_ip;
                }
            }
        }
        if self.wifi == "starting" && self.wifi_at.elapsed() > Duration::from_secs(60) {
            self.wifi = "the Wi-Fi driver does not answer; switch the router off and on".into();
            self.logs("Wi-Fi: the driver does not answer")
        }
        // a minute without a crash, whether the radio works or not: next time it may start without a note
        if self
            .prove
            .is_some_and(|t| t.elapsed() > Duration::from_secs(60))
            && self.wifi != "starting"
            && !self.wifi.contains("does not answer")
        {
            self.prove = None;
            let d = self.duty();
            let _ = self.c.set("radio.state", &format!("ok {d}"));
            let _ = self.save();
        }
        let late: Vec<String> = self
            .radios
            .iter()
            .filter(|r| {
                r.since
                    .is_some_and(|t| t.elapsed() > Duration::from_secs(25))
            })
            .map(|r| r.dev.clone())
            .collect();
        for d in late {
            self.stop_once("channel2");
            self.stop_once("channel5");
            self.measured(&d, 0, "no answer")
        }
        self.sntp();
        let last = self.c.get("time.last").parse::<i64>().unwrap_or(0);
        if self.ready() && (now() - last).abs() > 86400 {
            self.keep_time();
            let _ = self.save();
        }
        for five in [false, true] {
            self.air[five as usize] = self
                .radios
                .iter()
                .find(|r| r.five == five)
                .filter(|_| {
                    self.run.iter().any(|x| {
                        x.spec.name == if five { "wifi5" } else { "wifi2" } && x.pid().is_some()
                    })
                })
                .and_then(|r| ctl("/run/hostapd", &r.dev, "STATUS"))
                .is_some_and(|s| s.lines().any(|l| l == "state=ENABLED"))
        }
        // internet cable plugged in again: ask for an address at once
        let car = if self.up() {
            self.poll()
        } else {
            self.net.link(&self.phys.clone()).is_some_and(|l| l.carrier)
        };
        if car != self.carrier {
            self.recheck();
            self.carrier = car;
            self.since = Instant::now();
            let m = match (self.up(), car) {
                (true, true) => format!(
                    "Wi-Fi internet: connected to {}, channel {}",
                    self.c.get("uplink.ssid"),
                    self.join.chan
                ),
                (true, false) => "Wi-Fi internet: connection lost".into(),
                (_, true) => "internet cable connected".into(),
                _ => "internet cable unplugged".into(),
            };
            self.logs(&m);
            if car
                && let Some(p) = self
                    .run
                    .iter()
                    .find(|r| r.spec.name == "dhcp4")
                    .and_then(Running::pid)
            {
                sys::sig(p as i32, 10);
            }
        }
        self.listen();
        self.tick_usteer();
        // DHCPv6 needs a settled link-local address, which takes a moment after the cable is in
        let go6 = car && self.since.elapsed() > Duration::from_secs(3);
        if go6 != self.go6 {
            self.go6 = go6;
            self.services()
        }
        // an uploaded file that nobody installs gives its memory back
        if self.image.is_some()
            && self.later.is_none()
            && self.image_at.elapsed() > Duration::from_secs(600)
        {
            self.image = None
        }
        // block lists: fetch when online and the clock is right, again every day, retry after 10 minutes
        let urls: Vec<String> = self.c.list("dns.list").map(|x| x.1.to_string()).collect();
        let due = self.lists.is_none_or(|t| {
            t.elapsed() > Duration::from_secs(if self.lists_ok { 86400 } else { 600 })
        });
        if self.ready()
            && (!self.ap_mode() || self.c.on("dns.ap"))
            && self.c.on("dns.block")
            && !urls.is_empty()
            && due
            && self.clock.synced
            && self.v4.ip.is_some()
            && !self.once.iter().any(|o| o.1 == "blockget")
        {
            self.lists = Some(Instant::now());
            let free = meminfo("MemAvailable") as usize;
            let max = (free / 4 * 1024 / 10).clamp(5_000, 150_000); // list file plus sorting buffer, 5 bytes each, at most a quarter of what is free
            let mut a: Vec<String> = vec!["/sbin/a8".into(), "blockget".into(), max.to_string()];
            a.extend(urls);
            self.spawn(a, "blockget", 500);
        }
        // Native mini-cron: checks scheduled tasks once per minute when clock is synced (UTC)
        if self.ready() && self.clock.synced {
            let cur_min = now() as u64 / 60;
            if cur_min != self.last_cron_min {
                self.last_cron_min = cur_min;
                let (hh, mm) = ((cur_min % 1440) / 60, cur_min % 60);
                let mut acts = Vec::new();
                for (_, r) in self.c.recs("cron") {
                    if r.len() >= 4
                        && r[0] == "1"
                        && r[1].parse::<u64>().ok() == Some(hh)
                        && r[2].parse::<u64>().ok() == Some(mm)
                    {
                        acts.push(r[3].to_string());
                    }
                }
                for act in acts {
                    self.logs(&format!("cron: running {act} at {hh:02}:{mm:02} UTC"));
                    match act.as_str() {
                        "reboot" => self.later = Some((Later::Reboot, Instant::now())),
                        "wifi_restart" => {
                            for r in &self.run {
                                if matches!(r.spec.name, "wifi2" | "wifi5" | "uplink")
                                    && let Some(pid) = r.pid()
                                {
                                    sys::sig(pid as i32, 15);
                                }
                            }
                        }
                        "blockget" => self.lists = None,
                        "ddns" => {
                            self.ddns_at = None;
                            self.ddns_ip = None;
                        }
                        _ => {}
                    }
                }
            }
        }
        // Automated DDNS update: runs on WAN IP change, every ddns.int minutes, or retries after 5m on error
        let ddns_url = self.c.get("ddns.url").to_string();
        let cur_ip = self.v4.ip.map(|a| a.0);
        let ip_changed = cur_ip.is_some() && cur_ip != self.ddns_ip;
        let ddns_wait = if self.ddns_ok {
            self.c.num("ddns.int").clamp(5, 1440) as u64 * 60
        } else {
            300
        };
        let ddns_due = self.ddns_at.is_none_or(|t| t.elapsed() > Duration::from_secs(ddns_wait));
        if self.ready()
            && !self.ap_mode()
            && self.c.on("ddns.on")
            && !ddns_url.is_empty()
            && self.clock.synced
            && let Some(wip) = cur_ip
            && (ip_changed || ddns_due)
            && !self.once.iter().any(|o| o.1 == "ddnsget")
        {
            self.ddns_at = Some(Instant::now());
            self.ddns_sent_ip = Some(wip);
            // Pass secret URL via unlinked 0600 file on stdin so it never appears in /proc/*/cmdline
            let tmp = "/run/a8/ddns.url";
            let ok_file = {
                use std::io::{Seek, SeekFrom};
                use std::os::unix::fs::OpenOptionsExt;
                fs::OpenOptions::new()
                    .create(true)
                    .write(true)
                    .truncate(true)
                    .read(true)
                    .mode(0o600)
                    .open(tmp)
                    .and_then(|mut f| {
                        f.write_all(ddns_url.as_bytes())?;
                        f.seek(SeekFrom::Start(0))?;
                        let _ = fs::remove_file(tmp);
                        Ok(f)
                    })
            };
            if let Ok(f) = ok_file {
                let a = vec!["/sbin/a8".into(), "ddnsget".into(), wip.to_string()];
                let e = self
                    .pipe
                    .as_ref()
                    .and_then(|p| p.try_clone().ok())
                    .map(Stdio::from);
                let mut cmd = svc::command(&a, None, e);
                cmd.stdin(Stdio::from(f));
                match cmd.spawn() {
                    Ok(c) => {
                        let _ = fs::write(format!("/proc/{}/oom_score_adj", c.id()), "500");
                        self.once.push((c, "ddnsget"));
                    }
                    Err(e) => self.logs(&format!("ddnsget: {e}")),
                }
            }
        }
        // VPN server name: look it up, and again when the tunnel has gone quiet
        if self.c.on("vpn.on")
            && self.ready()
            && self.v4.ip.is_some()
            && self.vpn_try.is_none_or(|t| {
                t.elapsed() > Duration::from_secs(if self.vpn_ep.is_some() { 60 } else { 10 })
            })
        {
            self.vpn_try = Some(Instant::now());
            let t = now() as u64;
            let quiet = Wg::new()
                .map(|mut w| w.stats("wgvpn"))
                .unwrap_or_default()
                .iter()
                .all(|s| s.seen == 0 || t.saturating_sub(s.seen) > 180);
            if quiet {
                let s = svc::upstreams(
                    &self.c,
                    &Wan {
                        dns: &self.isp_dns(),
                    },
                    false,
                );
                self.spawn(
                    vec![
                        "/sbin/a8".into(),
                        "resolve".into(),
                        self.c.get("vpn.host").into(),
                        s,
                    ],
                    "resolve",
                    300,
                )
            }
        }
        self.lights();
    }
    fn spawn(&mut self, argv: Vec<String>, name: &'static str, oom: i32) {
        let e = self
            .pipe
            .as_ref()
            .and_then(|p| p.try_clone().ok())
            .map(Stdio::from);
        match svc::command(&argv, None, e).spawn() {
            Ok(c) => {
                let _ = fs::write(format!("/proc/{}/oom_score_adj", c.id()), oom.to_string());
                self.once.push((c, name))
            }
            Err(e) => self.logs(&format!("{name}: {e}")),
        }
    }
    fn shell(&self, cmd: &str) -> String {
        let f = "/run/a8/sh.out";
        let run = || -> std::io::Result<()> {
            let o = fs::File::create(f)?;
            let mut c = std::process::Command::new("/bin/sh")
                .args(["-c", cmd])
                .stdin(Stdio::null())
                .stderr(o.try_clone()?)
                .stdout(o)
                .spawn()?;
            for _ in 0..800 {
                if c.try_wait()?.is_some() {
                    return Ok(());
                }
                self.feed();
                std::thread::sleep(Duration::from_millis(25));
            }
            c.kill()
        };
        let r = run();
        let b = fs::read(f).unwrap_or_default();
        format!(
            "{}{}",
            String::from_utf8_lossy(&b[..b.len().min(200_000)]),
            r.err().map_or(String::new(), |e| format!("[{e}]"))
        )
    }
    /// The hardware restarts the router when this stops for 31 seconds.
    fn feed(&self) {
        if let Some(d) = &self.dog {
            let _ = (&*d).write_all(b"1");
        }
    }
    /// Test firmware only (a8.test=SECONDS): if no browser has reached the page by then, the wired side does not
    /// work. Go back to the factory's upload page, so that nobody has to find the reset button.
    fn lonely(&mut self) {
        if self.contact
            || self.later.is_some()
            || self.test.is_none_or(|t| self.boot.elapsed().as_secs() < t)
        {
            return;
        }
        self.logs("test firmware: nobody opened the page, going back to the upload page");
        page_next();
        self.later = Some((Later::Reboot, Instant::now()));
    }
    fn finish(&mut self, what: Later) -> ! {
        self.feed();
        // a restart on purpose says nothing against the radio: take the note away, or the next start leaves it off
        let calm = self.prove.is_some() && self.wifi != "starting";
        if calm {
            let _ = self.c.set("radio.state", "");
        }
        let time = self.ready() && what != Later::Factory;
        if time {
            self.keep_time() // the next start goes on from here until a time server answers
        }
        if calm || time {
            let _ = self.save();
        }
        self.lamp(0, 3);
        for i in 1..6 {
            self.lamp(i, 0)
        }
        let say = |s: &str| {
            let _ = fs::OpenOptions::new()
                .write(true)
                .open("/dev/console")
                .and_then(|mut c| c.write_all(format!("a8: {s}\n").as_bytes()));
        };
        if what == Later::Flash
            && let Some(f) = self.image.take()
        {
            say("replacing firmware, do not switch off");
            // From here on nothing may be read from the old firmware: it is about to disappear.
            let r = (|| -> std::result::Result<(), String> {
                let m = sys::Map::seal(&f).map_err(|e| e.to_string())?;
                // Stop everything first: the check and the writing need the memory. Nothing is written before the check.
                let _ = fs::write("/run/a8/noshell", "");
                svc::stop_all(&mut self.run);
                self.feed();
                sys::sig(-1, sys::KILL);
                std::thread::sleep(Duration::from_millis(700));
                let i = crate::image::check(&m).map_err(|e| e.to_string())?;
                self.feed(); // the check above reads and hashes the whole file
                sys::lock_memory().map_err(|e| format!("cannot lock memory: {e}"))?;
                flash::write_firmware(&m[i.start..i.start + i.len], i.sig, |p| {
                    self.feed();
                    if p % 10 < 2 {
                        say("writing")
                    }
                })
                .map_err(|e| e.to_string())
            })();
            say(match &r {
                Ok(()) => "firmware written, restarting",
                Err(e) => e,
            });
        } else {
            svc::stop_all(&mut self.run);
            self.feed();
            if what == Later::Factory {
                let r = self.store.wipe();
                say(if r.is_ok() {
                    "settings erased"
                } else {
                    "settings could not be erased"
                })
            }
        }
        sys::sys_reboot(false)
    }
}
/// Ask the kernel to leave the boot stub's marker in place: the next start is the factory's upload page.
fn page_next() {
    let _ = fs::write("/sys/module/a8_ramlog/parameters/page", "1");
}
/// Seconds without a crash after which this firmware counts as good.
const PROVEN: u64 = 600;
/// The end of the kernel's messages before the last crash, if this start follows one.
fn last_crash() -> Option<String> {
    let t = fs::read("/proc/a8_crash").ok().filter(|t| !t.is_empty())?;
    Some(String::from_utf8_lossy(&t).replace('\0', ""))
}
/// The test shell exists only in images built with A8_SHELL=1.
const SHELL: bool = option_env!("A8_SHELL").is_some();
fn test_limit(cmdline: &str) -> Option<u64> {
    cmdline
        .split_whitespace()
        .find_map(|w| w.strip_prefix("a8.test="))
        .and_then(|s| s.parse().ok())
}
fn no6() -> V6 {
    V6 {
        at: Instant::now(),
        addrs: vec![],
        prefixes: vec![],
        gws: vec![],
        dns: vec![],
    }
}
fn host_in(ip: Ipv4Addr, len: u8, h: u32) -> Ipv4Addr {
    Ipv4Addr::from(u32::from(ip) & conf::mask(len) | h & !conf::mask(len))
}
/// Unix time from an SNTP answer, if it answers our question and is plausible.
pub fn sntp_time(b: &[u8], id: &[u8; 8], build: i64) -> Option<i64> {
    if b.len() < 48
        || b[0] & 7 != 4
        || b[0] >> 6 == 3
        || !(1..=15).contains(&b[1])
        || b[24..32] != id[..]
    {
        return None;
    }
    let t = u32::from_be_bytes([b[40], b[41], b[42], b[43]]).wrapping_sub(2_208_988_800) as i64;
    (t >= build && t < build + 20 * 365 * 86400).then_some(t)
}
/// A step of the clock up to this many seconds is taken from one server.
const STEP: i64 = 600;
/// So long a second server is looked for before the only one that answers is believed.
const LONE: u64 = 300;
#[derive(PartialEq, Debug)]
enum Weigh {
    Take,
    Alone,
    Keep,
    New,
}
/// What to do with a time that is far from ours, given the one that is already waiting.
fn weigh(vote: Option<&Vote>, from: IpAddr, t: i64, at: Instant) -> Weigh {
    let Some(v) = vote else { return Weigh::New };
    let age = at.duration_since(v.at).as_secs();
    let same = (t - v.t - age as i64).abs() <= 60;
    if same && v.from != from && (public(v.from) || public(from)) {
        Weigh::Take
    } else if same && age >= LONE {
        Weigh::Alone
    } else if same || public(v.from) && !public(from) {
        Weigh::Keep // the local network does not push out what the internet says
    } else {
        Weigh::New
    }
}
/// Not an address of a private or special range: an answer from there came over the internet.
fn public(a: IpAddr) -> bool {
    match a {
        IpAddr::V4(a) => {
            !(a.is_private()
                || a.is_loopback()
                || a.is_link_local()
                || a.is_unspecified()
                || (a.octets()[0] == 100 && a.octets()[1] & 0xc0 == 64))
        }
        IpAddr::V6(a) => a.segments()[0] & 0xe000 == 0x2000,
    }
}
/// A value from /proc/meminfo in KiB; 0 if it is not there.
fn meminfo(k: &str) -> u64 {
    fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|m| {
            m.lines().find_map(|l| {
                l.strip_prefix(k)?
                    .strip_prefix(':')?
                    .trim()
                    .trim_end_matches(" kB")
                    .parse()
                    .ok()
            })
        })
        .unwrap_or(0)
}
fn hostkey() -> Option<Vec<u8>> {
    let p = "/run/a8/newkey";
    let _ = fs::remove_file(p);
    svc::command(
        &[
            "/sbin/dropbearkey".into(),
            "-t".into(),
            "ed25519".into(),
            "-f".into(),
            p.into(),
        ],
        None,
        None,
    )
    .status()
    .ok()
    .filter(|s| s.success())?;
    let k = fs::read(p).ok();
    let _ = fs::remove_file(p);
    k
}
/// Self-signed certificate for the admin page, tied to the router's name and address.
fn cert(n: &mut Conf) {
    let name = n.get("sys.name").to_string();
    let mut s = der(0x82, name.as_bytes());
    s.extend(der(0x82, format!("{name}.lan").as_bytes()));
    s.extend(der(0x87, &svc::lan(n).0.octets()));
    if let Some((k, c)) = crate::tls::gencert(&name, &der(0x30, &s)) {
        let _ = n.set("tls.key", &conf::b64(&k));
        let _ = n.set("tls.cert", &conf::b64(&c));
    }
}
/// One question to a control socket of wpa_supplicant.
fn ctl(dir: &str, name: &str, q: &str) -> Option<String> {
    let me = format!("{dir}/a8");
    let _ = fs::remove_file(&me);
    let s = UnixDatagram::bind(&me).ok()?;
    let r = (|| {
        s.set_read_timeout(Some(Duration::from_millis(300))).ok()?;
        s.connect(format!("{dir}/{name}")).ok()?;
        s.send(q.as_bytes()).ok()?;
        let mut b = vec![0u8; 4096];
        let n = s.recv(&mut b).ok()?;
        Some(String::from_utf8_lossy(&b[..n]).into_owned())
    })();
    let _ = fs::remove_file(&me);
    r
}
/// (MAC, signal in dBm) of the clients of one access point.
fn stations(bss: &str) -> Vec<(String, String)> {
    let me = "/run/hostapd/a8";
    let _ = fs::remove_file(me);
    let mut v = Vec::new();
    let Ok(s) = UnixDatagram::bind(me) else {
        return v;
    };
    let _ = s.set_read_timeout(Some(Duration::from_millis(300)));
    if s.connect(format!("/run/hostapd/{bss}")).is_err() {
        let _ = fs::remove_file(me);
        return v;
    }
    let mut q = "STA-FIRST".to_string();
    let mut b = [0u8; 4096];
    while v.len() < 64
        && s.send(q.as_bytes()).is_ok()
        && let Ok(n) = s.recv(&mut b)
    {
        let t = String::from_utf8_lossy(&b[..n]);
        let Some(m) = t
            .lines()
            .next()
            .filter(|m| conf::mac(m).is_some())
            .map(str::to_string)
        else {
            break;
        };
        q = format!("STA-NEXT {m}");
        v.push((
            m,
            t.lines()
                .find_map(|l| l.strip_prefix("signal="))
                .unwrap_or("")
                .to_string(),
        ));
    }
    let _ = fs::remove_file(me);
    v
}
/// Short-timeout (300 ms) UDP A-record lookup directly to `dns`, avoiding blocking musl getaddrinfo.
fn resolve_a(host: &str, dns: SocketAddr) -> Option<IpAddr> {
    let id = sys::random::<2>();
    let mut q = vec![id[0], id[1], 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    for l in host.trim_end_matches('.').split('.') {
        if l.is_empty() || l.len() > 63 {
            return None;
        }
        q.push(l.len() as u8);
        q.extend_from_slice(l.as_bytes());
    }
    q.extend_from_slice(&[0, 0, 1, 0, 1]);
    let s = UdpSocket::bind(if dns.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" }).ok()?;
    s.set_read_timeout(Some(Duration::from_millis(300))).ok()?;
    s.send_to(&q, dns).ok()?;
    let mut b = [0u8; 512];
    let n = s.recv(&mut b).ok()?;
    if n < 12 || b[0] != id[0] || b[1] != id[1] {
        return None;
    }
    let qd = u16::from_be_bytes([b[4], b[5]]) as usize;
    let an = u16::from_be_bytes([b[6], b[7]]) as usize;
    let mut i = 12;
    let skip_name = |mut p: usize| -> Option<usize> {
        for _ in 0..64 {
            let len = *b.get(p)? as usize;
            if len == 0 {
                return Some(p + 1);
            }
            if len >= 0xc0 {
                return (p + 2 <= n).then_some(p + 2);
            }
            p = p.checked_add(1 + len)?;
        }
        None
    };
    for _ in 0..qd {
        i = skip_name(i)?.checked_add(4)?;
    }
    for _ in 0..an {
        i = skip_name(i)?;
        if i + 10 > n {
            return None;
        }
        let ty = u16::from_be_bytes([b[i], b[i + 1]]);
        let cl = u16::from_be_bytes([b[i + 2], b[i + 3]]);
        let rd = u16::from_be_bytes([b[i + 8], b[i + 9]]) as usize;
        i += 10;
        if i + rd > n {
            return None;
        }
        if ty == 1 && cl == 1 && rd == 4 {
            return Some(IpAddr::V4(Ipv4Addr::new(b[i], b[i + 1], b[i + 2], b[i + 3])));
        }
        i += rd;
    }
    None
}
/// Read link speed (Mbps) and duplex (full?) from sysfs. Returns (0, false) if unavailable.
fn link_speed(dev: &str) -> (u32, bool) {
    let spd = fs::read_to_string(format!("/sys/class/net/{dev}/speed"))
        .ok()
        .and_then(|s| s.trim().parse::<i32>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(0) as u32;
    let full = fs::read_to_string(format!("/sys/class/net/{dev}/duplex"))
        .is_ok_and(|s| s.trim() == "full");
    (spd, full)
}
/// Read aggregate (total, idle+iowait) CPU jiffies from /proc/stat.
fn read_cpu_stat() -> Option<(u64, u64)> {
    let s = fs::read_to_string("/proc/stat").ok()?;
    let nums: Vec<u64> = s
        .lines()
        .next()?
        .strip_prefix("cpu ")?
        .split_whitespace()
        .filter_map(|x| x.parse().ok())
        .collect();
    if nums.len() < 4 {
        return None;
    }
    let idle = nums[3] + nums.get(4).copied().unwrap_or(0);
    let total: u64 = nums.iter().take(8).sum();
    Some((total, idle))
}
fn serve(core: &mut Core, mut s: UnixStream) -> Result<()> {
    s.set_read_timeout(Some(Duration::from_millis(1000)))?;
    s.set_write_timeout(Some(Duration::from_millis(1000)))?;
    let uid = sys::peer_uid(&s).ok_or(ErrorKind::PermissionDenied)?;
    let mut n = [0; 4];
    s.read_exact(&mut n)?;
    let n = u32::from_le_bytes(n) as usize;
    if n > 128 * 1024 {
        return Err(ErrorKind::InvalidData.into());
    }
    let mut b = vec![0; n];
    s.read_exact(&mut b)?;
    let q = String::from_utf8(b).map_err(|_| ErrorKind::InvalidData)?;
    let ((code, tok, body), fd) = core.call(uid, &q);
    let r = format!("{code} {tok}\n{body}");
    s.write_all(&(r.len() as u32).to_le_bytes())?;
    s.write_all(r.as_bytes())?;
    if let Some(f) = fd {
        sys::send_fd(&s, &f)?
    }
    Ok(())
}

pub fn main() -> Result<()> {
    sys::catch(&[sys::TERM]);
    let _ = fs::write("/proc/self/oom_score_adj", "-900");
    let (rd, wr) = std::io::pipe()?;
    // the usual 10 messages fill up while we wait for a program to stop, and then that program hangs on its own log line
    sysctl("net/unix/max_dgram_qlen", "200");
    let _ = fs::remove_file("/dev/log");
    let syslog = UnixDatagram::bind("/dev/log")?;
    let _ = fs::set_permissions("/dev/log", fs::Permissions::from_mode(0o666));
    syslog.set_nonblocking(true)?;
    let _ = fs::remove_file("/run/ctl/ctl");
    let ctl = UnixListener::bind("/run/ctl/ctl")?;
    let _ = fs::set_permissions("/run/ctl/ctl", fs::Permissions::from_mode(0o666)); // who may do what is decided by the peer's uid
    ctl.set_nonblocking(true)?;

    let (store, text) = Store::open();
    let (c, bad) = Conf::parse(text.as_deref().unwrap_or(""));
    let t0 = Instant::now();
    let mut k = Core {
        c,
        store,
        dirty: false,
        net: Net::new()?,
        run: vec![],
        once: vec![],
        phys: String::new(),
        ports: vec![],
        mac: [0; 6],
        pin: None,
        radios: vec![],
        v4: V4::default(),
        v6: no6(),
        ppp6: false,
        carrier: false,
        since: t0,
        go6: false,
        image_at: t0,
        sess: vec![],
        tries: vec![],
        wrong: (0, t0),
        known: vec![],
        fence: None,
        log: VecDeque::new(),
        cpu: (None, 0),
        cpu_hist: VecDeque::with_capacity(60),
        rate_prev: None,
        rate_hist: VecDeque::with_capacity(60),
        cpu_at: t0,
        log_size: 0,
        pipe: Some(wr),
        clock: Clock {
            at: t0,
            net: false,
            miss: 0,
            synced: false,
            next: t0,
            wait: 4,
            idx: 0,
            sock: None,
            vote: None,
            ntp_ips: Vec::new(),
            ntp_at: None,
        },
        far: None,
        vpn_ep: None,
        vpn_try: None,
        sig: [0; 4],
        proven: false,
        image: None,
        later: None,
        wifi: String::new(),
        wifi_at: t0,
        lists: None,
        lists_ok: false,
        ddns_at: None,
        ddns_ok: false,
        ddns_ip: None,
        ddns_sent_ip: None,
        last_cron_min: u64::MAX,
        boot: t0,
        fw_error: true,
        button: None,
        apply: None,
        dog: fs::OpenOptions::new()
            .write(true)
            .open("/dev/watchdog")
            .ok(),
        usteer: crate::usteer::Usteer::new([0; 6]),
        test: test_limit(&fs::read_to_string("/proc/cmdline").unwrap_or_default()),
        contact: false,
        join: Join::default(),
        deaf: Deaf::default(),
        prove: None,
        lamps: [9; 6],
        lamp_dev: Default::default(),
        boot_done: None,
        air: [false; 2],
        noradio: fs::read_to_string("/proc/cmdline")
            .unwrap_or_default()
            .split_whitespace()
            .any(|w| w == "a8.noradio"),
    };
    let floor = built().max(k.c.get("time.last").parse().unwrap_or(0));
    if now() < floor {
        let _ = sys::set_clock(floor);
    }
    k.logs(&format!(
        "firmware {VERSION} started, settings {}",
        if text.is_some() {
            "loaded"
        } else {
            "at factory defaults"
        }
    ));
    if last_crash().is_some() {
        k.logs("RESTARTED AFTER A CRASH, the last messages before it are in the diagnosis")
    }
    for b in bad {
        k.logs(&format!("settings: {b}"))
    }
    if let Err(e) = k.c.consistent() {
        k.logs(&format!(
            "stored settings do not fit together ({e}); using safe home network settings"
        ));
        for x in [
            "lan.ip",
            "guest.on",
            "wg.on",
            "vpn.on",
            "dhcp.first",
            "dhcp.count",
            "wan.proto",
            "dns.mode",
            "uplink.on",
            "mgmt.on",
            "ssh.on", // the way in from elsewhere goes last
        ] {
            let _ = k.c.set(x, "");
            if k.c.consistent().is_ok() {
                break;
            }
        }
    }
    k.lights();
    k.detect();
    k.lights();
    if let Err(e) = k.base() {
        k.logs(&format!("network ports: {e}"))
    }
    k.lights();
    k.refresh();
    k.lights();
    k.start_wifi(); // after the wired side is up
    k.lights();
    let mut btn = File::open("/dev/input/event0").ok();
    let mut last = Instant::now();
    let mut b = vec![0u8; 4096];
    let mut rd = rd;
    loop {
        let mut p = [
            ctl.as_raw_fd(),
            syslog.as_raw_fd(),
            rd.as_raw_fd(),
            btn.as_ref().map_or(-1, |b| b.as_raw_fd()),
        ]
        .map(|fd| PollFd {
            fd,
            events: IN,
            revents: 0,
        });
        sys::wait(
            &mut p,
            if k.apply.is_some() || k.later.is_some() {
                200
            } else {
                1000
            },
        );
        while let Ok((s, _)) = ctl.accept() {
            let _ = serve(&mut k, s);
            if k.dirty {
                k.dirty = false;
                k.apply = Some(Instant::now())
            }
        }
        // a moment later, so that the answer still reaches the browser before anything restarts
        if k.apply
            .is_some_and(|t| t.elapsed() > Duration::from_millis(500))
        {
            k.apply = None;
            k.refresh()
        }
        for _ in 0..50 {
            let Ok(n) = syslog.recv(&mut b) else { break };
            let t = String::from_utf8_lossy(&b[..n]).into_owned();
            let t = t.split_once('>').map_or(t.as_str(), |x| x.1);
            k.logs(
                t.get(16..)
                    .filter(|_| t.as_bytes().get(3) == Some(&b' '))
                    .unwrap_or(t),
            )
        }
        if p[2].revents != 0
            && let Ok(n) = rd.read(&mut b)
        {
            for l in String::from_utf8_lossy(&b[..n]).into_owned().lines() {
                k.heard(l);
                k.logs(l)
            }
        }
        // reset button (KEY_RESTART): held for 10 s = back to factory settings
        if p[3].revents != 0
            && let Some(f) = &mut btn
        {
            let n = f.read(&mut b).unwrap_or(0);
            for e in b[..n].chunks_exact(16) {
                if e[8..12] == [1, 0, 0x98, 1] {
                    k.button = (e[12] != 0).then(|| k.button.unwrap_or_else(Instant::now))
                }
            }
        }
        if k.button
            .is_some_and(|t| t.elapsed() > Duration::from_secs(10))
        {
            k.finish(Later::Factory)
        }
        if let Some((w, t)) = k.later
            && t.elapsed() > Duration::from_millis(900)
        {
            k.finish(w)
        }
        if sys::caught() != 0 {
            svc::stop_all(&mut k.run);
            return Ok(());
        }
        if last.elapsed() >= Duration::from_secs(1) {
            last = Instant::now();
            k.feed();
            k.tick();
            k.lonely();
            k.sample_cpu();
        }
    }
}
/// Wrong passwords from all addresses: how many still count when one is forgiven each minute, or how long to wait.
fn spare(wrong: u32, sec: u64) -> std::result::Result<u32, u64> {
    let n = wrong.saturating_sub((sec / 60).min(u32::MAX as u64) as u32);
    if n < 20 {
        Ok(n)
    } else {
        Err((n as u64 - 19) * 60 - sec % 60)
    }
}
#[cfg(test)]
pub fn v6_fuzz(s: &str) {
    for a in v6list(Some(s)) {
        for n in 0..3 {
            subnet(&a, n);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn test_mode() {
        assert_eq!(test_limit("console=ttyS0 a8.test=600 ro"), Some(600));
        assert_eq!(test_limit("ro xa8.test=5 a8.test=x"), None)
    }
    #[test]
    fn stuck_wifi() {
        let arp = "IP address       HW type     Flags       HW address            Mask     Device\n\
            192.168.1.1      0x1         0x0         00:00:00:00:00:00     *        uplink\n\
            192.168.1.2      0x1         0x2         02:00:00:00:00:02     *        uplink\n";
        let gw = Ipv4Addr::new(192, 168, 1, 1);
        assert!(silent(arp, gw, "uplink"));
        assert!(!silent(arp, gw, "eth0"));
        assert!(!silent(arp, Ipv4Addr::new(192, 168, 1, 2), "uplink"));
        assert!(!silent(arp, Ipv4Addr::new(192, 168, 1, 3), "uplink"));
        assert!(!silent("", gw, "uplink"));
        let day = |worked| {
            let (mut n, mut o) = (0, vec![]);
            for s in 0..7200 {
                if let Some(c) = cure(s, n, worked) {
                    n += 1;
                    o.push((s, c));
                    if c == Cure::Router {
                        break;
                    }
                }
            }
            o
        };
        assert_eq!(day(true), [(30, Cure::Wifi), (120, Cure::Wifi), (300, Cure::Router)]);
        assert_eq!(
            day(false).iter().map(|x| x.0).collect::<Vec<_>>(),
            [30, 120, 300, 1800, 3600, 5400]
        );
        assert!(day(false).iter().all(|x| x.1 == Cure::Wifi))
    }
    #[test]
    fn time() {
        let id = [7; 8];
        let mut b = [0u8; 48];
        b[0] = 0x24;
        b[1] = 2;
        b[24..32].copy_from_slice(&id);
        b[40..44].copy_from_slice(&(2_208_988_800u32.wrapping_add(1_800_000_000)).to_be_bytes());
        assert_eq!(sntp_time(&b, &id, 1_798_070_400), Some(1_800_000_000));
        assert!(
            sntp_time(&b, &[8; 8], 1_798_070_400).is_none()
                && sntp_time(&b, &id, 1_900_000_000).is_none()
                && sntp_time(&b[..47], &id, 0).is_none()
        );
    }
    #[test]
    fn prefixes() {
        let p = v6list(Some(
            "2001:db8:0:100::/56,3600,7200 junk 10.0.0.0/8,1,1 fd00::/48,0,0",
        ));
        assert_eq!(p.len(), 1);
        assert_eq!(subnet(&p[0], 1).unwrap().to_string(), "2001:db8:0:101::");
        assert!(
            subnet(&p[0], 256).is_none()
                && subnet(&Addr::new("2001:db8::".parse().unwrap(), 64), 1).is_none()
        );
    }
    #[test]
    fn all_together() {
        assert_eq!(
            (
                spare(0, 0),
                spare(19, 59),
                spare(20, 0),
                spare(20, 59),
                spare(20, 60),
                spare(20, 86400)
            ),
            (Ok(0), Ok(19), Err(60), Err(1), Ok(19), Ok(0))
        );
    }
    #[test]
    fn passwords() {
        assert!(
            weak("short", None).is_some()
                && weak("aaaaaaaaaaaa", None).is_some()
                && weak("my12345678pin", Some("99999999")).is_some()
                && weak("x-99999999-yz", Some("99999999")).is_some()
                && weak("blue tractor sings", None).is_none()
        )
    }
}
