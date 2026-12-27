// SPDX-License-Identifier: GPL-2.0-or-later
//! Netlink messages as plain bytes. No unsafe: the socket is an ordinary File.
use std::fs::File;
use std::io::{Error, ErrorKind, Read, Result, Write};

pub const ACK: u16 = 4;
pub const DUMP: u16 = 0x300;
pub const CREATE: u16 = 0x400;
pub const EXCL: u16 = 0x200;
pub const REPLACE: u16 = 0x100;

pub struct Msg(pub Vec<u8>);
impl Msg {
    pub fn new(ty: u16, flags: u16) -> Msg {
        let mut v = Vec::with_capacity(256);
        v.extend_from_slice(&[0; 4]);
        v.extend_from_slice(&ty.to_ne_bytes());
        v.extend_from_slice(&(flags | 1).to_ne_bytes());
        v.extend_from_slice(&[0; 8]);
        Msg(v)
    }
    pub fn raw(mut self, b: &[u8]) -> Msg {
        self.push(b);
        self
    }
    fn push(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
        while self.0.len() % 4 != 0 {
            self.0.push(0)
        }
    }
    pub fn attr(&mut self, t: u16, b: &[u8]) -> &mut Msg {
        self.0
            .extend_from_slice(&((b.len() + 4) as u16).to_ne_bytes());
        self.0.extend_from_slice(&t.to_ne_bytes());
        self.push(b);
        self
    }
    pub fn u32(&mut self, t: u16, v: u32) -> &mut Msg {
        self.attr(t, &v.to_ne_bytes())
    }
    pub fn be32(&mut self, t: u16, v: u32) -> &mut Msg {
        self.attr(t, &v.to_be_bytes())
    }
    pub fn str(&mut self, t: u16, s: &str) -> &mut Msg {
        let mut b = s.as_bytes().to_vec();
        b.push(0);
        self.attr(t, &b)
    }
    pub fn nest(&mut self, t: u16, f: impl FnOnce(&mut Msg)) -> &mut Msg {
        let at = self.0.len();
        self.attr(t | 0x8000, &[]);
        f(self);
        let n = (self.0.len() - at) as u16;
        self.0[at..at + 2].copy_from_slice(&n.to_ne_bytes());
        self
    }
    fn finish(&mut self, seq: u32) -> &[u8] {
        let n = self.0.len() as u32;
        self.0[..4].copy_from_slice(&n.to_ne_bytes());
        self.0[8..12].copy_from_slice(&seq.to_ne_bytes());
        &self.0
    }
}

pub fn g16(b: &[u8], o: usize) -> u16 {
    b.get(o..o + 2)
        .map_or(0, |x| u16::from_ne_bytes([x[0], x[1]]))
}
pub fn g32(b: &[u8], o: usize) -> u32 {
    b.get(o..o + 4)
        .map_or(0, |x| u32::from_ne_bytes([x[0], x[1], x[2], x[3]]))
}
pub fn g64(b: &[u8], o: usize) -> u64 {
    g32(b, o) as u64 | (g32(b, o + 4) as u64) << 32
}

/// Iterate over attributes in a buffer: (type without flags, payload).
pub struct Attrs<'a>(pub &'a [u8]);
impl<'a> Iterator for Attrs<'a> {
    type Item = (u16, &'a [u8]);
    fn next(&mut self) -> Option<Self::Item> {
        let n = g16(self.0, 0) as usize;
        if self.0.len() < 4 || n < 4 || n > self.0.len() {
            return None;
        }
        let r = (g16(self.0, 2) & 0x3fff, &self.0[4..n]);
        self.0 = self.0.get((n + 3) & !3..).unwrap_or(&[]);
        Some(r)
    }
}
pub fn cstr(b: &[u8]) -> String {
    String::from_utf8_lossy(b.split(|c| *c == 0).next().unwrap_or(&[])).into_owned()
}

pub struct Sock {
    f: File,
    seq: u32,
    /** which message of the last batch the kernel refused */
    pub bad: usize,
}
impl Sock {
    pub fn new(proto: i32) -> Result<Sock> {
        Ok(Sock {
            f: crate::sys::netlink(proto, 0)?,
            seq: 1,
            bad: 0,
        })
    }
    /// Send the messages in one datagram and collect every reply payload (type, bytes after the header).
    /// Fails with the first error the kernel reports.
    pub fn send(&mut self, msgs: &mut [Msg]) -> Result<Vec<(u16, Vec<u8>)>> {
        let mut out = Vec::new();
        let (mut want, mut dump) = (0, false);
        let first = self.seq;
        for m in msgs.iter_mut() {
            let fl = g16(&m.0, 6);
            if fl & ACK != 0 {
                want += 1
            }
            if fl & DUMP == DUMP {
                dump = true
            }
            out.extend_from_slice(m.finish(self.seq));
            self.seq = self.seq.wrapping_add(1);
        }
        self.f.write_all(&out)?;
        drop(out);
        let (mut got, mut res) = (0, Vec::new());
        let mut buf = vec![0u8; 32768];
        while got < want || dump {
            let n = self.f.read(&mut buf)?;
            let mut b = &buf[..n];
            while b.len() >= 16 {
                let l = g32(b, 0) as usize;
                if l < 16 || l > b.len() {
                    return Err(ErrorKind::InvalidData.into());
                }
                let (ty, seq) = (g16(b, 4), g32(b, 8));
                if seq.wrapping_sub(first) < msgs.len() as u32 {
                    match ty {
                        2 => {
                            let e = g32(b, 16) as i32;
                            if e != 0 {
                                self.bad = seq.wrapping_sub(first) as usize;
                                return Err(Error::from_raw_os_error(-e));
                            }
                            got += 1
                        }
                        3 => dump = false,
                        _ => res.push((ty, b[16..l].to_vec())),
                    }
                }
                b = b.get((l + 3) & !3..).unwrap_or(&[]);
            }
        }
        Ok(res)
    }
    pub fn one(&mut self, m: Msg) -> Result<Vec<(u16, Vec<u8>)>> {
        self.send(&mut [m])
    }
}
