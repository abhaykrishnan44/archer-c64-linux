// SPDX-License-Identifier: GPL-2.0-or-later
//! Flash access. Partitions are found by their exact position on the chip, never by name, and only
//! two of them can ever be opened for writing: the firmware area and the settings area.
use crate::sys;
use std::fs::{self, File, OpenOptions};
use std::io::{Error, Result};
use std::os::unix::fs::FileExt;

pub const FW_OFF: u32 = 0x025000;
pub const FW_LEN: u32 = 0x3c3000;
pub const CFG_OFF: u32 = 0x3e8000;
pub const CFG_LEN: u32 = 0x016000;
const PROFILE_OFF: u32 = 0x3fe000;
const SECT: u32 = 0x1000;
const SLOT: u32 = 0xa000;
const MAGIC: &[u8; 8] = b"A8CONF1\n";

fn find(off: u32, len: u32) -> Option<String> {
    for e in fs::read_dir("/sys/class/mtd").ok()?.flatten() {
        let n = e.file_name().into_string().ok()?;
        if n.ends_with("ro") {
            continue;
        }
        let g = |f: &str| {
            fs::read_to_string(e.path().join(f))
                .ok()
                .and_then(|s| s.trim().parse::<u32>().ok())
        };
        // 4 KiB erase blocks are required: 64 KiB ones would take PROFILE and RADIO with them
        if g("offset") == Some(off) && g("size") == Some(len) && g("erasesize") == Some(SECT) {
            return Some(format!("/dev/{n}"));
        }
    }
    None
}
fn open(off: u32, len: u32) -> Result<File> {
    debug_assert!((off, len) == (FW_OFF, FW_LEN) || (off, len) == (CFG_OFF, CFG_LEN));
    OpenOptions::new().read(true).write(true).open(
        find(off, len).ok_or_else(|| Error::other("flash area not found at its expected place"))?,
    )
}
/// Erase, write and read back one stretch that starts on a sector boundary.
fn put(f: &File, off: u32, data: &[u8]) -> Result<()> {
    let mut err = Error::other("flash verify failed");
    'again: for _ in 0..3 {
        let len = (data.len() as u32).next_multiple_of(SECT);
        if let Err(e) = sys::mtd_erase(f, off, len) {
            err = e;
            continue;
        }
        if let Err(e) = f.write_all_at(data, off as u64) {
            err = e;
            continue;
        }
        let mut b = [0u8; 256];
        for (i, c) in data.chunks(256).enumerate() {
            if f.read_exact_at(&mut b[..c.len()], off as u64 + i as u64 * 256)
                .is_err()
                || b[..c.len()] != *c
            {
                continue 'again;
            }
        }
        return Ok(());
    }
    Err(err)
}

/// Two copies of the settings text, each with a sequence number and a checksum.
pub struct Store {
    ok: bool,
    seq: u32,
    slot: u32,
}
fn header(seq: u32, text: &[u8]) -> [u8; 64] {
    let mut h = [0u8; 64];
    h[..8].copy_from_slice(MAGIC);
    h[8..12].copy_from_slice(&seq.to_le_bytes());
    h[12..16].copy_from_slice(&(text.len() as u32).to_le_bytes());
    let mut m = h[..16].to_vec();
    m.extend_from_slice(text);
    h[32..].copy_from_slice(&sys::blake(&m));
    h
}
fn le(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}
fn read_slot(f: &File, slot: u32) -> Option<(u32, String)> {
    let mut h = [0u8; 64];
    f.read_exact_at(&mut h, (slot * SLOT) as u64).ok()?;
    let (seq, len) = (le(&h[8..]), le(&h[12..]));
    if h[..8] != *MAGIC || len > SLOT - 64 {
        return None;
    }
    let mut t = vec![0u8; len as usize];
    f.read_exact_at(&mut t, (slot * SLOT + 64) as u64).ok()?;
    if header(seq, &t) != h {
        return None;
    }
    Some((seq, String::from_utf8(t).ok()?))
}
impl Store {
    /// Open the store and return the newest intact copy.
    pub fn open() -> (Store, Option<String>) {
        let f = match open(CFG_OFF, CFG_LEN) {
            Ok(f) => Some(f),
            Err(e) => {
                crate::log(&format!("settings cannot be saved: {e}"));
                None
            }
        };
        let Some(g) = &f else {
            return (
                Store {
                    ok: false,
                    seq: 0,
                    slot: 1,
                },
                None,
            );
        };
        let (a, b) = (read_slot(g, 0), read_slot(g, 1));
        let newer_b = match (&a, &b) {
            (Some(a), Some(b)) => (b.0.wrapping_sub(a.0) as i32) > 0,
            (None, Some(_)) => true,
            _ => false,
        };
        match if newer_b { b } else { a } {
            Some((seq, t)) => (
                Store {
                    ok: true,
                    seq,
                    slot: newer_b as u32,
                },
                Some(t),
            ),
            None => (
                Store {
                    ok: true,
                    seq: 0,
                    slot: 1,
                },
                None,
            ),
        }
    }
    pub fn persistent(&self) -> bool {
        self.ok
    }
    /// Write to the older copy. The newer one stays intact until the write has been verified,
    /// so power loss at any moment leaves a complete set of settings.
    pub fn save(&mut self, text: &str) -> Result<()> {
        if !self.ok {
            return Ok(());
        }
        if text.len() > (SLOT - 64) as usize {
            return Err(Error::other("settings too large"));
        }
        let (slot, seq) = (self.slot ^ 1, self.seq.wrapping_add(1));
        let mut b = header(seq, text.as_bytes()).to_vec();
        b.extend_from_slice(text.as_bytes());
        // later sectors first, the one with the header last; closing the device after each one commits it
        for (i, c) in b.chunks(SECT as usize).enumerate().rev() {
            put(&open(CFG_OFF, CFG_LEN)?, slot * SLOT + i as u32 * SECT, c)?
        }
        (self.slot, self.seq) = (slot, seq);
        Ok(())
    }
    /// Forget everything (factory reset).
    pub fn wipe(&mut self) -> Result<()> {
        if self.ok {
            sys::mtd_erase(&open(CFG_OFF, CFG_LEN)?, 0, CFG_LEN)?
        }
        (self.seq, self.slot) = (0, 1);
        Ok(())
    }
}

/// Factory data written by the manufacturer: base MAC address and the PIN printed on the label. Read only.
pub fn profile() -> (Option<[u8; 6]>, Option<String>) {
    let mut b = [0u8; 24];
    let Some(f) = find(PROFILE_OFF, SECT).and_then(|p| File::open(p).ok()) else {
        return (None, None);
    };
    if f.read_exact_at(&mut b, 0).is_err() {
        return (None, None);
    }
    let mac: [u8; 6] = [b[0], b[1], b[2], b[3], b[4], b[5]];
    let pin = &b[16..24];
    (
        (mac[0] & 1 == 0 && mac != [0; 6]).then_some(mac),
        pin.iter()
            .all(u8::is_ascii_digit)
            .then(|| String::from_utf8_lossy(pin).into_owned()),
    )
}

/// Replace the firmware. Call only when nothing else runs any more: this overwrites the running system.
/// The first sector (magic and lengths) goes last. If power fails in between, the factory boot loader
/// sees an invalid image and starts its own recovery page.
/// `sig` (offset, length) is stored as zeros, see `image::piece`. Works in small pieces: there is no room for a second copy.
pub fn write_firmware(img: &[u8], sig: (usize, usize), progress: impl Fn(usize)) -> Result<()> {
    if img.len() > FW_LEN as usize || img.len() < 4096 {
        return Err(Error::other("image does not fit"));
    }
    let f = open(FW_OFF, FW_LEN)?;
    sys::mtd_erase(&f, 0, SECT)?;
    let mut at = SECT as usize;
    while at < img.len() {
        let c = crate::image::piece(img, sig, at, 0x8000);
        put(&f, at as u32, &c)?;
        at += c.len();
        progress(at * 100 / img.len())
    }
    put(&f, 0, &crate::image::piece(img, sig, 0, SECT as usize))
}
