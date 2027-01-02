// SPDX-License-Identifier: GPL-2.0-or-later
//! Wi-Fi start-up. The driver is built into the kernel and tries to start before the root file system
//! (and with it the radio firmware) is there, so it has to be started again from here.
//! This runs as its own process: if the driver hangs or fails, the wired router is not affected.
use crate::nl::*;
use std::fs;
use std::io::{Error, ErrorKind, Read, Result};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const DRIVER: &str = "bus/platform/drivers/mt7626-wmac";
/// One access point interface and the channels it may start on (DFS/radar allowed after CAC; passive-only channels excluded).
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Phy {
    pub dev: String,
    /** number of the radio it belongs to */
    pub phy: u32,
    pub two: Vec<u32>,
    pub five: Vec<u32>,
    /** 5 GHz channels allowed for client/uplink mode (includes DFS/passive) */
    pub sta_five: Vec<u32>,
}

struct Nl {
    s: Sock,
    id: u16,
}
impl Nl {
    fn new() -> Result<Nl> {
        let mut s = Sock::new(16)?;
        let mut m = Msg::new(16, ACK).raw(&[3, 1, 0, 0]);
        m.str(2, "nl80211");
        let id = s
            .one(m)?
            .iter()
            .find_map(|(_, b)| Attrs(b.get(4..)?).find(|a| a.0 == 1).map(|a| g16(a.1, 0)))
            .ok_or(ErrorKind::NotFound)?;
        Ok(Nl { s, id })
    }
    fn msg(&self, cmd: u8, flags: u16) -> Msg {
        Msg::new(self.id, flags).raw(&[cmd, 0, 0, 0])
    }
    /// Load /lib/firmware/regulatory.db again and choose the country.
    fn country(&mut self, cc: &str) -> Result<()> {
        let m = self.msg(126, ACK);
        self.s.one(m)?;
        let mut m = self.msg(27, ACK);
        m.str(33, cc);
        self.s.one(m).map(|_| ())
    }
}
fn chan(mhz: u32) -> Option<u32> {
    match mhz {
        2412..=2472 => Some((mhz - 2407) / 5),
        5180..=5885 => Some((mhz - 5000) / 5),
        _ => None,
    }
}
/// Load /lib/firmware/regulatory.db and apply the selected country immediately.
pub fn set_country(cc: &str) -> Result<()> {
    Nl::new()?.country(cc)
}
/// Set per-radio TX power limit in dBm (0 = automatic regulatory maximum).
/// Uses NL80211_TX_POWER_LIMITED so hardware/regulatory caps are still respected.
pub fn set_txpower(phy: u32, dbm: u32) -> Result<()> {
    let mut n = Nl::new()?;
    let mut m = n.msg(2, ACK); // NL80211_CMD_SET_WIPHY
    m.u32(1, phy); // NL80211_ATTR_WIPHY
    if dbm == 0 {
        m.u32(97, 0); // NL80211_TX_POWER_AUTOMATIC
    } else {
        m.u32(97, 1) // NL80211_TX_POWER_LIMITED
            .u32(98, dbm.min(30) * 100); // NL80211_ATTR_WIPHY_TX_POWER_LEVEL (mBm)
    }
    n.s.one(m).map(|_| ())
}
/// (wiphy, channel) for every channel allowed by the regulatory db.
/// When `sta` is true, passive/DFS channels are kept so client uplink can join them.
/// For AP mode, radar/DFS channels are kept (CAC runs before beaconing); passive-only
/// channels marked NO-IR are excluded.
fn usable_mode(b: &[u8], sta: bool) -> Vec<(u32, u32)> {
    let a = |t: u16| Attrs(b).find(|x| x.0 == t).map(|x| x.1);
    let Some(w) = a(1).map(|w| g32(w, 0)) else {
        return vec![];
    };
    let mut v = Vec::new();
    for (_, band) in Attrs(a(22).unwrap_or(&[])) {
        for (_, fs) in Attrs(band).filter(|x| x.0 == 1) {
            for (_, f) in Attrs(fs) {
                let has = |t: u16| Attrs(f).any(|x| x.0 == t);
                if let Some(c) = Attrs(f).find(|x| x.0 == 1).and_then(|x| chan(g32(x.1, 0)))
                    && !has(2)
                    && (sta || !has(3))
                {
                    v.push((w, c))
                }
            }
        }
    }
    v
}
/// (wiphy, channel) for every channel an access point may use, from one GET_WIPHY answer.
fn usable(b: &[u8]) -> Vec<(u32, u32)> {
    usable_mode(b, false)
}
/// All wireless interfaces that exist now.
pub fn list() -> Vec<Phy> {
    let Ok(mut n) = Nl::new() else { return vec![] };
    let m = n.msg(5, DUMP);
    let mut ifs: Vec<(String, u32)> =
        n.s.one(m)
            .unwrap_or_default()
            .iter()
            .filter_map(|(_, b)| {
                let b = b.get(4..)?;
                let g = |t| Attrs(b).find(|x| x.0 == t).map(|x| x.1);
                Some((cstr(g(4)?), g32(g(1)?, 0)))
            })
            .filter(|i| i.0.starts_with("wlan") && !i.0.contains('-'))
            .collect();
    ifs.sort();
    let mut m = n.msg(1, DUMP);
    m.attr(174, &[]);
    let raw_wiphy = n.s.one(m).unwrap_or_default();
    let ch: Vec<(u32, u32)> = raw_wiphy
        .iter()
        .flat_map(|(_, b)| usable(b.get(4..).unwrap_or(&[])))
        .collect();
    let sta_ch: Vec<(u32, u32)> = raw_wiphy
        .iter()
        .flat_map(|(_, b)| usable_mode(b.get(4..).unwrap_or(&[]), true))
        .collect();
    ifs.into_iter()
        .map(|(dev, w)| {
            let of = |src: &[(u32, u32)], r: std::ops::Range<u32>| {
                src.iter()
                    .filter(|c| c.0 == w && r.contains(&c.1))
                    .map(|c| c.1)
                    .collect()
            };
            Phy {
                dev,
                phy: w,
                two: of(&ch, 1..14),
                five: of(&ch, 36..178),
                sta_five: of(&sta_ch, 36..178),
            }
        })
        .collect()
}
/// Create a managed STA virtual interface; when `wds` is true, enables 4-address mode
/// (`NL80211_ATTR_4ADDR = 83`) so it can be bridged directly into `br-lan` for L2 extension.
pub fn station_wds(phy: u32, name: &str, mac: &[u8; 6], wds: bool) -> Result<()> {
    let mut n = Nl::new()?;
    let mut m = n.msg(7, ACK);
    m.u32(1, phy).str(4, name).u32(5, 2).attr(6, mac);
    if wds {
        m.attr(83, &[1]); // NL80211_ATTR_4ADDR
    }
    n.s.one(m)?;
    let i = crate::net::Net::new()?
        .link(name)
        .ok_or(ErrorKind::NotFound)?
        .idx;
    let mut m = n.msg(61, ACK);
    m.u32(3, i).u32(93, 0);
    let _ = n.s.one(m);
    Ok(())
}
pub fn remove(idx: u32) {
    if let Ok(mut n) = Nl::new() {
        let mut m = n.msg(8, ACK);
        m.u32(3, idx);
        let _ = n.s.one(m);
    }
}
/// Everybody at the other end of one interface, as (MAC, signal in dBm, readable line for tuning).
pub fn peers(idx: u32) -> Vec<([u8; 6], i32, String)> {
    let Ok(mut n) = Nl::new() else { return vec![] };
    let mut m = n.msg(17, DUMP);
    m.u32(3, idx);
    n.s.one(m)
        .unwrap_or_default()
        .iter()
        .filter_map(|(_, b)| peer(b.get(4..)?))
        .collect()
}
fn rate(b: &[u8]) -> String {
    let g = |t: u16| Attrs(b).find(|x| x.0 == t).map(|x| x.1);
    let n = |t: u16| g(t).and_then(|v| v.first()).copied();
    let k = g(5)
        .map(|v| g32(v, 0))
        .or(g(1).map(|v| g16(v, 0) as u32))
        .unwrap_or(0);
    let mut s = format!("{}.{} Mbit/s", k / 10, k % 10);
    if let Some(m) = n(6) {
        s += &format!(" VHT{m} x{}", n(7).unwrap_or(1))
    } else if let Some(m) = n(2) {
        s += &format!(" HT{m}")
    }
    s += if g(8).is_some() {
        " 80 MHz"
    } else if g(3).is_some() {
        " 40 MHz"
    } else {
        " 20 MHz"
    };
    if g(4).is_some() {
        s += " short gap"
    }
    s
}
fn peer(b: &[u8]) -> Option<([u8; 6], i32, String)> {
    let a = |t: u16| Attrs(b).find(|x| x.0 == t).map(|x| x.1);
    let (mac, i) = (a(6)?.try_into().ok()?, a(21)?);
    let g = |t: u16| Attrs(i).find(|x| x.0 == t).map(|x| x.1);
    let n = |t: u16| {
        g(t).map_or(0, |v| {
            if v.len() >= 8 {
                g64(v, 0)
            } else {
                g32(v, 0) as u64
            }
        })
    };
    let dbm = |t: u16| g(t).and_then(|v| v.first()).map_or(0, |v| *v as i8 as i32);
    let chains = g(25)
        .map(|c| {
            Attrs(c)
                .filter_map(|x| x.1.first().map(|v| (*v as i8).to_string()))
                .collect::<Vec<_>>()
                .join("/")
        })
        .unwrap_or_default();
    Some((
        mac,
        dbm(7),
        format!(
            "signal {} dBm (chains {chains}), average {} dBm, tx {}, rx {}, tx packets {} retries {} failed {} bytes {}, rx packets {} dropped {} bytes {}, connected {} s, idle {} ms",
            dbm(7),
            dbm(13),
            g(8).map_or("?".into(), rate),
            g(14).map_or("?".into(), rate),
            n(10),
            n(11),
            n(12),
            n(24),
            n(9),
            n(28),
            n(23),
            n(16),
            n(1)
        ),
    ))
}
// --- automatic channel --------------------------------------------------------------------------
/// What was heard: how busy each channel is (in thousandths of the time) and the networks around (channel, dBm).
#[derive(Default)]
struct Heard {
    busy: Vec<(u32, u32)>,
    nets: Vec<(u32, i32)>,
}
/// The channels a network of this width covers, `ch` being its main one.
fn covers(ch: u32, width: u32) -> Vec<u32> {
    match (ch > 14, width) {
        (true, 80) if ch < 165 => {
            let b = if ch >= 149 { 149 } else { 36 };
            (0..4).map(|i| b + i * 4).collect()
        }
        (true, 40) if ch < 165 => {
            let b = if ch >= 149 { 149 } else { 36 };
            let lo = ch - (ch - b) % 8;
            vec![lo, lo + 4]
        }
        (false, 40) => vec![ch, if ch <= 7 { ch + 4 } else { ch - 4 }],
        _ => vec![ch],
    }
}
/// The networks on one channel: how many, and the strongest.
fn there(h: &Heard, c: u32) -> (usize, i32) {
    let n = h.nets.iter().filter(|n| n.0 == c);
    (n.clone().count(), n.map(|n| n.1).max().unwrap_or(-100))
}
/// Points against a channel: the time it is in use now (0 to 1000), plus something for the strongest network on it and
/// around it (up to 100 each), which may become busy later. On 2.4 GHz neighbours up to four channels away still disturb.
fn points(h: &Heard, ch: u32, width: u32) -> u32 {
    let usual = h.busy.iter().map(|b| b.1).sum::<u32>() / h.busy.len().max(1) as u32; // for a channel without a figure
    let busy = |c: u32| h.busy.iter().find(|b| b.0 == c).map_or(usual, |b| b.1);
    let all = covers(ch, width);
    let near = |c: u32| {
        if ch > 14 {
            c..=c
        } else {
            c.saturating_sub(4)..=c + 4
        }
        .map(|n| {
            (there(h, n).1 + 92).clamp(0, 40) as u32
                * [100, 110, 90, 50, 20][n.abs_diff(c) as usize]
                / 40
        })
        .sum::<u32>()
    };
    let n = all.len() as u32;
    all.iter().map(|c| busy(*c) + near(*c)).sum::<u32>() / n + if n > 1 { busy(ch) / 4 } else { 0 }
}
/// The best of `c`; the first one wins a draw.
fn best(h: &Heard, c: &[u32], width: u32) -> Option<u32> {
    c.iter().copied().min_by_key(|c| points(h, *c, width))
}
impl Nl {
    /// Milliseconds listened and in use, per channel, since the driver started.
    fn survey(&mut self, idx: u32) -> Vec<(u32, u64, u64)> {
        let mut m = self.msg(50, DUMP);
        m.u32(3, idx);
        self.s
            .one(m)
            .unwrap_or_default()
            .iter()
            .filter_map(|(_, b)| survey(b.get(4..)?))
            .collect()
    }
    /// Listen on these channels for a tenth of a second each, without sending. Waits for the scan before.
    fn listen(&mut self, idx: u32, c: &[u32], fresh: bool) -> Result<()> {
        let t = Instant::now();
        loop {
            let mut m = self.msg(33, ACK);
            m.u32(3, idx).nest(44, |m| {
                for (i, c) in c.iter().enumerate() {
                    m.u32(i as u16, mhz(*c));
                }
            });
            if fresh {
                m.u32(158, 2);
            }
            match self.s.one(m) {
                Err(e) if e.raw_os_error() == Some(16) && t.elapsed() < Duration::from_secs(8) => {
                    std::thread::sleep(Duration::from_millis(40))
                }
                r => return r.map(|_| ()),
            }
        }
    }
}
fn mhz(c: u32) -> u32 {
    (if c > 14 { 5000 } else { 2407 }) + c * 5
}
fn survey(b: &[u8]) -> Option<(u32, u64, u64)> {
    let s = Attrs(b).find(|x| x.0 == 84)?.1;
    let g = |t: u16| Attrs(s).find(|x| x.0 == t).map(|x| x.1);
    Some((chan(g32(g(1)?, 0))?, g64(g(4)?, 0), g64(g(5)?, 0)))
}
/// Parsed scan result returned to the LuCI-style Wi-Fi scan UI.
#[derive(Clone, Debug, PartialEq)]
pub struct ScannedAp {
    pub ssid: String,
    pub bssid: String,
    pub band: &'static str,
    pub chan: u32,
    pub freq: u32,
    pub signal: i32,
    pub sec: String,
    pub enc: bool,
}

/// Trigger a non-blocking nl80211 scan on an existing interface without taking it down.
pub fn trigger_scan(dev: &str) -> Result<()> {
    let mut net = crate::net::Net::new()?;
    let idx = net.link(dev).ok_or(ErrorKind::NotFound)?.idx;
    let mut n = Nl::new()?;
    let mut m = n.msg(33, ACK); // NL80211_CMD_TRIGGER_SCAN
    m.u32(3, idx);
    n.s.one(m).map(|_| ())
}

fn parse_scan_ies(ies: &[u8], cap: u16) -> (String, String, bool) {
    let mut ssid = String::new();
    let mut wpa1 = false;
    let mut wpa2 = false;
    let mut wpa3 = false;
    let mut i = 0usize;
    while i + 2 <= ies.len() {
        let id = ies[i];
        let len = ies[i + 1] as usize;
        if i + 2 + len > ies.len() {
            break;
        }
        let body = &ies[i + 2..i + 2 + len];
        match id {
            0 if ssid.is_empty() && !body.is_empty() => {
                // Skip all-zero hidden SSID payloads
                if body.iter().any(|&b| b != 0) {
                    ssid = String::from_utf8_lossy(body).into_owned();
                }
            }
            48 if body.len() >= 2 => {
                // RSN IE: check AKM suites for SAE (00:0f:ac:08 or :09) vs PSK (:02 / :06)
                wpa2 = true;
                if let Some(pos) = body.windows(4).position(|w| w == [0x00, 0x0f, 0xac, 0x08] || w == [0x00, 0x0f, 0xac, 0x09]) {
                    let _ = pos;
                    wpa3 = true;
                }
            }
            221 if body.len() >= 4 && &body[..4] == [0x00, 0x50, 0xf2, 0x01] => {
                wpa1 = true;
            }
            _ => {}
        }
        i += 2 + len;
    }
    let privacy = (cap & 0x0010) != 0;
    let (sec, enc) = if wpa3 && wpa2 && ies.windows(4).any(|w| w == [0x00, 0x0f, 0xac, 0x02] || w == [0x00, 0x0f, 0xac, 0x06]) {
        ("WPA2/WPA3", true)
    } else if wpa3 {
        ("WPA3", true)
    } else if wpa2 {
        ("WPA2", true)
    } else if wpa1 {
        ("WPA", true)
    } else if privacy {
        ("WEP/Secured", true)
    } else {
        ("Open", false)
    };
    (ssid, sec.into(), enc)
}

fn scan_entry(b: &[u8]) -> Option<ScannedAp> {
    let s = Attrs(b).find(|x| x.0 == 47)?.1;
    let g = |t: u16| Attrs(s).find(|x| x.0 == t).map(|x| x.1);
    let freq = g32(g(2)?, 0);
    let ch = chan(freq)?;
    let sig_mbm = g32(g(7)?, 0) as i32;
    let signal = sig_mbm / 100;
    let bm = g(1)?;
    if bm.len() < 6 {
        return None;
    }
    let bssid = format!(
        "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
        bm[0], bm[1], bm[2], bm[3], bm[4], bm[5]
    );
    let cap = g(5).map_or(0, |v| g16(v, 0));
    let ies = g(6).or_else(|| g(11)).unwrap_or(&[]);
    let (ssid, sec, enc) = parse_scan_ies(ies, cap);
    if ssid.is_empty() {
        return None;
    }
    Some(ScannedAp {
        ssid,
        bssid,
        band: if ch > 14 { "5" } else { "2" },
        chan: ch,
        freq,
        signal,
        sec,
        enc,
    })
}

/// Read cached nl80211 scan results across `devs`, deduplicated by (ssid, band) keeping strongest signal.
pub fn scan_results(devs: &[&str]) -> Vec<ScannedAp> {
    let (Ok(mut net), Ok(mut n)) = (crate::net::Net::new(), Nl::new()) else {
        return vec![];
    };
    let mut out: Vec<ScannedAp> = Vec::new();
    for dev in devs {
        let Some(l) = net.link(dev) else { continue };
        let mut m = n.msg(32, DUMP); // NL80211_CMD_GET_SCAN
        m.u32(3, l.idx);
        let Ok(rows) = n.s.one(m) else { continue };
        for (_, b) in rows {
            let Some(ap) = b.get(4..).and_then(scan_entry) else {
                continue;
            };
            if let Some(ex) = out
                .iter_mut()
                .find(|x| x.ssid == ap.ssid && x.band == ap.band)
            {
                if ap.signal > ex.signal {
                    *ex = ap;
                }
            } else {
                out.push(ap);
            }
        }
    }
    out.sort_by(|a, b| b.signal.cmp(&a.signal));
    out
}

fn network(b: &[u8]) -> Option<(u32, i32)> {
    let s = Attrs(b).find(|x| x.0 == 47)?.1;
    let g = |t: u16| Attrs(s).find(|x| x.0 == t).map(|x| g32(x.1, 0));
    Some((chan(g(2)?)?, g(7)? as i32 / 100))
}
fn hear(dev: &str, all: &[u32], c: &[u32]) -> Result<Heard> {
    let (mut net, mut n) = (crate::net::Net::new()?, Nl::new()?);
    let i = net.link(dev).ok_or(ErrorKind::NotFound)?.idx;
    let _ = net.master(i, 0);
    let t = Instant::now();
    loop {
        // the access point program may still be letting go of it
        net.up(i, false)?;
        let mut m = n.msg(6, ACK);
        m.u32(3, i).u32(5, 2);
        match n.s.one(m) {
            Ok(_) => break,
            Err(e) if t.elapsed() > Duration::from_secs(3) => return Err(e),
            Err(_) => std::thread::sleep(Duration::from_millis(200)),
        }
    }
    net.up(i, true)?;
    let r = (|| {
        let mut old = n.survey(i);
        let mut sum: Vec<(u32, u64, u64)> = Vec::new();
        for round in 0..3 {
            n.listen(i, if round == 0 { all } else { c }, round == 0)?;
            n.listen(i, &c[..1], false)?; // starts when the round is over
            std::thread::sleep(Duration::from_millis(300));
            let new = n.survey(i);
            for &(c, t, b) in &new {
                // The driver starts from zero at each visit, except on the channel the radio was on before.
                let o = old.iter().find(|o| o.0 == c).map_or((0, 0), |o| (o.1, o.2));
                let (t, b) = if t >= o.0 + 50 {
                    (t - o.0, b.saturating_sub(o.1))
                } else {
                    (t, b)
                };
                if t < 50 {
                    continue;
                }
                match sum.iter_mut().find(|s| s.0 == c) {
                    Some(s) => {
                        s.1 += t;
                        s.2 += b
                    }
                    None => sum.push((c, t, b)),
                }
            }
            old = new;
        }
        let busy = sum
            .iter()
            .map(|&(c, t, b)| (c, (b * 1000 / t).min(1000) as u32))
            .collect();
        let mut m = n.msg(32, DUMP);
        m.u32(3, i);
        let nets =
            n.s.one(m)?
                .iter()
                .filter_map(|(_, b)| network(b.get(4..)?))
                .collect();
        Ok(Heard { busy, nets })
    })();
    let _ = net.up(i, false);
    r
}
/// `a8 channel <interface> <width> <channels to choose from> <all channels>`: measure, choose, tell the core.
pub fn channel(a: &[String]) -> Result<()> {
    let l = |i: usize| {
        a.get(i).map_or(vec![], |s| {
            s.split(',')
                .filter_map(|c| c.parse::<u32>().ok())
                .collect::<Vec<_>>()
        })
    };
    let (dev, w, c, all) = (
        a.first().map_or("", String::as_str),
        a.get(1).and_then(|w| w.parse().ok()).unwrap_or(20),
        l(2),
        l(3),
    );
    if c.is_empty() || all.is_empty() {
        return Err(ErrorKind::InvalidInput.into());
    }
    let m = match hear(dev, &all, &c) {
        Ok(h) => {
            let t: Vec<String> = c
                .iter()
                .map(|c| {
                    let (n, dbm) = there(&h, *c);
                    format!(
                        "{c}: {}%{} = {}",
                        h.busy
                            .iter()
                            .find(|b| b.0 == *c)
                            .map_or("?".into(), |b| (b.1 / 10).to_string()),
                        if n > 0 {
                            format!(" {n}x{dbm}")
                        } else {
                            String::new()
                        },
                        points(&h, *c, w)
                    )
                })
                .collect();
            format!(
                "chan={}\nwhy=in use, networks and signal, points: {}\n",
                best(&h, &c, w).unwrap_or(0),
                t.join(", ")
            )
        }
        Err(e) => format!("chan=0\nwhy={e}\n"),
    };
    crate::web::hook("ev", &format!("channel {dev}\n{m}"))
}
fn device(sys: &Path) -> Option<PathBuf> {
    fs::read_dir(sys.join("bus/platform/devices"))
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|e| e == "wifi"))
}
/// The driver's own last complaint, without time stamp and device name.
fn complaint(log: &str) -> Option<String> {
    let l = log.lines().rev().find(|l| {
        (l.contains("wmac") || l.contains("mt7626") || l.contains(".wifi"))
            && !["regulatory", "probe with driver", ": step "]
                .iter()
                .any(|x| l.contains(x))
    })?;
    let l = l.split_once(';').map_or(l, |x| x.1);
    Some(l.chars().filter(|c| !c.is_control()).take(160).collect())
}
fn kernel_log() -> String {
    use std::os::unix::fs::OpenOptionsExt;
    let Ok(mut f) = fs::OpenOptions::new()
        .read(true)
        .custom_flags(0o4000)
        .open("/dev/kmsg")
    else {
        return String::new();
    };
    let (mut s, mut b) = (String::new(), [0u8; 2048]);
    loop {
        match f.read(&mut b) {
            Ok(0) => break,
            Ok(n) => {
                let l = String::from_utf8_lossy(&b[..n]);
                let l = l.lines().next().unwrap_or("").to_string() + "\n";
                if l.contains("wmac") || l.contains(".wifi") || l.contains("mt7626") {
                    s += &l
                }
            }
            Err(e) if e.kind() == ErrorKind::BrokenPipe => {}
            Err(_) => break,
        }
    }
    s
}
/// The newest part of the whole kernel log.
pub fn kernel_text(max: usize) -> String {
    use std::os::unix::fs::OpenOptionsExt;
    let Ok(mut f) = fs::OpenOptions::new()
        .read(true)
        .custom_flags(0o4000)
        .open("/dev/kmsg")
    else {
        return String::new();
    };
    let (mut s, mut b) = (std::collections::VecDeque::new(), [0u8; 2048]);
    let mut len = 0;
    loop {
        match f.read(&mut b) {
            Ok(0) => break,
            Ok(n) => {
                let l = String::from_utf8_lossy(&b[..n]);
                let l = l.lines().next().unwrap_or("");
                let l = match l.split_once(';') {
                    Some((h, t)) => format!(
                        "{:.3} {t}",
                        h.split(',')
                            .nth(2)
                            .and_then(|u| u.parse::<u64>().ok())
                            .unwrap_or(0) as f32
                            / 1e6
                    ),
                    None => l.to_string(),
                };
                len += l.len() + 1;
                s.push_back(l);
                while len > max {
                    match s.pop_front() {
                        Some(x) => len -= x.len() + 1,
                        None => break,
                    }
                }
            }
            Err(e) if e.kind() == ErrorKind::BrokenPipe => {}
            Err(_) => break,
        }
    }
    s.into_iter()
        .fold(String::with_capacity(len), |a, l| a + &l + "\n")
}
/// Ask the kernel to start the driver if it is not running yet.
fn bind(sys: &Path) -> Result<()> {
    let drv = sys.join(DRIVER);
    if !drv.exists() {
        return Err(Error::other("this kernel has no driver for the radio"));
    }
    let dev = device(sys)
        .ok_or_else(|| Error::other("the radio is missing from the hardware description"))?;
    if dev.join("driver").exists() {
        return Ok(());
    }
    fs::write(
        drv.join("bind"),
        dev.file_name().unwrap_or_default().as_encoded_bytes(),
    )
}
/// `a8 radio <country>`: start the driver, load the country rules, tell the core how it went.
pub fn main(cc: &str) -> Result<()> {
    let r = (|| -> std::result::Result<(), String> {
        if list().is_empty() {
            // nothing yet: start the driver and give its firmware time to load
            bind(Path::new("/sys"))
                .map_err(|e| complaint(&kernel_log()).unwrap_or(e.to_string()))?;
            let t = Instant::now();
            while list().is_empty() {
                if t.elapsed() > Duration::from_secs(30) {
                    return Err(
                        complaint(&kernel_log()).unwrap_or("the radio did not start".into())
                    );
                }
                std::thread::sleep(Duration::from_millis(500))
            }
            std::thread::sleep(Duration::from_secs(1)); // second radio
        }
        Nl::new()
            .and_then(|mut n| n.country(cc))
            .map_err(|e| format!("country rules could not be loaded: {e}"))?;
        std::thread::sleep(Duration::from_millis(500));
        Ok(())
    })();
    crate::web::hook(
        "ev",
        &match r {
            Ok(()) => "wifi ok\n".into(),
            Err(e) => format!("wifi fail\nwhy={e}\n"),
        },
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn finds_and_binds() {
        let t = std::env::temp_dir().join(format!("a8radio{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        assert!(bind(&t).unwrap_err().to_string().contains("no driver"));
        fs::create_dir_all(t.join(DRIVER)).unwrap();
        assert!(
            bind(&t)
                .unwrap_err()
                .to_string()
                .contains("missing from the hardware")
        );
        fs::create_dir_all(t.join("bus/platform/devices/18000000.wifi")).unwrap();
        bind(&t).unwrap();
        assert_eq!(
            fs::read(t.join(DRIVER).join("bind")).unwrap(),
            b"18000000.wifi"
        );
        fs::create_dir(t.join("bus/platform/devices/18000000.wifi/driver")).unwrap();
        fs::remove_file(t.join(DRIVER).join("bind")).unwrap();
        bind(&t).unwrap();
        assert!(!t.join(DRIVER).join("bind").exists()); // already running: left alone
        fs::remove_dir_all(&t).unwrap();
    }
    #[test]
    fn reason() {
        assert_eq!(complaint("6,1,10,-;usb 1: x\n3,90,99,-;mt7626-wmac 18000000.wifi: scpsys+60c is 0, need 4 under mask 4\n6,91,99,-;eth0 up\n").unwrap(), "mt7626-wmac 18000000.wifi: scpsys+60c is 0, need 4 under mask 4");
        assert!(complaint("6,1,1,-;hello\n").is_none());
    }
    #[test]
    fn station_line() {
        let mut m = Msg(vec![]);
        m.attr(6, &[2, 0, 0, 0, 0, 9]).nest(21, |m| {
            m.attr(7, &[0xc4]).u32(11, 5).u32(10, 100).nest(8, |m| {
                m.u32(5, 13000).attr(6, &[9]).attr(7, &[3]).attr(8, &[]);
            });
        });
        let p = peer(&m.0).unwrap();
        assert!(
            p.1 == -60
                && p.2.contains("tx 1300.0 Mbit/s VHT9 x3 80 MHz")
                && p.2.contains("retries 5"),
            "{}",
            p.2
        );
        for n in 0..m.0.len() {
            peer(&m.0[..n]);
        }
    }
    #[test]
    fn choosing() {
        let c: Vec<u32> = (4..12).collect();
        let h = |busy: &[(u32, u32)], nets: &[(u32, i32)]| Heard {
            busy: busy.to_vec(),
            nets: nets.to_vec(),
        };
        assert_eq!(best(&h(&[], &[]), &c, 20), Some(4));
        assert_eq!(
            best(&h(&[(4, 300), (5, 300), (6, 0)], &[]), &c, 20),
            Some(6)
        ); // free channel instead of a busy one
        assert_eq!(best(&h(&[], &[(6, -30)]), &c, 20), Some(11)); // away from a strong neighbour
        assert_eq!(best(&h(&[], &[(6, -30), (11, -95)]), &c, 20), Some(11)); // hardly audible ones do not count
        assert_eq!(
            best(
                &h(
                    &[
                        (4, 200),
                        (5, 500),
                        (6, 700),
                        (7, 500),
                        (8, 200),
                        (9, 600),
                        (10, 700),
                        (11, 700)
                    ],
                    &[(6, -21), (11, -42), (1, -70)]
                ),
                &c,
                20
            ),
            Some(4)
        );
        let f = [36, 40, 44, 48, 149, 153, 157, 161];
        assert_eq!(best(&h(&[], &[]), &f, 80), Some(36));
        assert_eq!(best(&h(&[(44, 400), (149, 0)], &[]), &f, 80), Some(149)); // one busy part spoils the whole block
        assert_eq!(
            best(
                &h(&[(157, 100)], &[(36, -40), (157, -40), (149, -80)]),
                &f,
                40
            ),
            Some(44)
        );
        assert_eq!(best(&h(&[], &[(44, -40)]), &f, 20), Some(36));
        assert!(
            covers(157, 80) == [149, 153, 157, 161]
                && covers(40, 40) == [36, 40]
                && covers(165, 80) == [165]
                && covers(9, 40) == [9, 5]
                && covers(4, 40) == [4, 8]
        );
        assert_eq!(best(&h(&[(36, 120)], &[]), &f, 80), Some(36)); // no figures for the others: no reason to leave
        assert_eq!(best(&h(&[], &[]), &[], 20), None);
    }
    #[test]
    fn heard() {
        let mut m = Msg(vec![]);
        m.u32(3, 5).nest(84, |m| {
            m.u32(1, 2427)
                .attr(4, &900u64.to_ne_bytes())
                .attr(5, &90u64.to_ne_bytes());
        });
        assert_eq!(survey(&m.0), Some((4, 900, 90)));
        for n in 0..m.0.len() {
            survey(&m.0[..n]);
        }
        let mut m = Msg(vec![]);
        m.nest(47, |m| {
            m.u32(2, 5785).u32(7, -4300i32 as u32);
        });
        assert_eq!(network(&m.0), Some((157, -43)));
        for n in 0..m.0.len() {
            network(&m.0[..n]);
        }
    }
    #[test]
    fn channels() {
        let f = |m: &mut Msg, i: u16, mhz: u32, flags: &[u16]| {
            m.nest(i, |m| {
                m.u32(1, mhz);
                for t in flags {
                    m.attr(*t, &[]);
                }
            });
        };
        let mut m = Msg(vec![]);
        m.u32(1, 7).nest(22, |m| {
            m.nest(1, |m| {
                m.nest(1, |m| {
                    f(m, 0, 5180, &[]);
                    f(m, 1, 5260, &[5]);
                    f(m, 2, 5300, &[2]);
                    f(m, 3, 5745, &[]);
                    f(m, 4, 5200, &[3]);
                });
            });
        });
        assert_eq!(usable(&m.0), [(7, 36), (7, 52), (7, 149)]);
        assert!(usable(&m.0[..9]).is_empty());
    }
    #[test]
    fn scan_ies() {
        // SSID "HomeNet" + RSN IE with PSK + SAE (WPA2/WPA3)
        let mut ies = vec![0, 7];
        ies.extend_from_slice(b"HomeNet");
        let rsn = [1, 0, 0x00, 0x0f, 0xac, 0x04, 1, 0, 0x00, 0x0f, 0xac, 0x04, 2, 0, 0x00, 0x0f, 0xac, 0x02, 0x00, 0x0f, 0xac, 0x08];
        ies.push(48);
        ies.push(rsn.len() as u8);
        ies.extend_from_slice(&rsn);
        assert_eq!(parse_scan_ies(&ies, 0x0011), ("HomeNet".into(), "WPA2/WPA3".into(), true));
        // Open network
        let mut open = vec![0, 4];
        open.extend_from_slice(b"Cafe");
        assert_eq!(parse_scan_ies(&open, 0x0001), ("Cafe".into(), "Open".into(), false));
        // Hidden network
        let hidden = vec![0, 4, 0, 0, 0, 0];
        assert_eq!(parse_scan_ies(&hidden, 0x0011).0, "");
    }
}
