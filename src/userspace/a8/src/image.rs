// SPDX-License-Identifier: GPL-2.0-or-later
//! Checks a firmware file before it may be written. Works on hostile input; no unsafe, no panics.
use crate::flash::FW_LEN;

pub const PRODUCT: u32 = 0x0c80_0001;
pub const TRAILER: usize = 128;
/// Public half of the update key (hex), baked in at build time.
const KEY: Option<&str> = option_env!("A8_UPDATE_KEY");

#[derive(Debug, PartialEq)]
pub struct Info {
    pub start: usize,
    pub len: usize,
    pub version: String,
    pub signed: bool,
    /** manufacturer's signature area, see `for_flash` */
    pub sig: (usize, usize),
}
fn be(b: &[u8], o: usize) -> Option<u32> {
    b.get(o..o + 4)
        .map(|x| u32::from_be_bytes([x[0], x[1], x[2], x[3]]))
}

/// Layout: optional 20-byte download header, then IMG0 (header, file table, data, MD5), then our
/// optional 128-byte trailer: "A8FWSIG1", version[24], zeros[32], Ed25519 signature[64] over everything
/// from IMG0 up to the signature.
pub fn check(b: &[u8]) -> Result<Info, &'static str> {
    let start = if b.get(..4) == Some(b"IMG0") {
        0
    } else if b.get(20..24) == Some(b"IMG0") {
        20
    } else {
        return Err("this is not a firmware file for this router");
    };
    let i = &b[start..];
    let len = be(i, 4).ok_or("file is cut off")? as usize;
    if len > FW_LEN as usize {
        return Err("the image is larger than the firmware area");
    }
    if len < 0x2000 || i.len() < len {
        return Err("file is cut off");
    }
    if be(i, 8) != Some(PRODUCT) {
        return Err("this firmware is for a different model");
    }
    // An image that carries its own boot loader could be meant to replace the factory one.
    if i[20] != 0 {
        return Err("the image wants to replace the boot loader; refused");
    }
    let (mut md5at, mut sig) = (0, (0, 0));
    for n in 0..8 {
        let (o, l) = (
            be(i, 64 + n * 8).unwrap_or(0) as usize,
            be(i, 68 + n * 8).unwrap_or(0) as usize,
        );
        if (o != 0 || l != 0) && (o < 128 || o.checked_add(l).is_none_or(|e| e > len)) {
            return Err("the file table is damaged");
        }
        if n == 4 {
            sig = (o, l)
        }
        if n == 5 && o != 128 {
            return Err("the start code is not where the factory boot loader expects it");
        }
        if n == 6 {
            if l != 16 {
                return Err("the checksum is missing");
            }
            md5at = o
        }
    }
    // The checksum was made with both the checksum field and the signature area set to zero.
    let mut h = Md5::new();
    let mut at = 0;
    let mut holes = [(md5at, 16), sig];
    holes.sort_unstable();
    for (o, l) in holes {
        if o < at {
            if l > 0 {
                return Err("the file table is damaged");
            }
            continue;
        }
        h.update(&i[at..o]);
        for _ in 0..l {
            h.update(&[0])
        }
        at = o + l
    }
    h.update(&i[at..len]);
    if h.end()[..] != i[md5at..md5at + 16] {
        return Err("the checksum does not match; the file is damaged");
    }
    let (mut version, mut signed) = (String::from("unknown"), false);
    if let Some(t) = i.get(len..len + TRAILER)
        && t.starts_with(b"A8FWSIG1")
        && i.len() == len + TRAILER
    {
        version = t[8..32]
            .iter()
            .take_while(|c| c.is_ascii_graphic())
            .map(|c| *c as char)
            .collect();
        // a build without an update key cannot tell; it then asks for the explicit "I trust this file"
        if let (Some(k), Ok(s)) = (KEY.and_then(unhex), <&[u8; 64]>::try_from(&t[64..])) {
            signed = crate::sys::ed25519_ok(s, &k, &i[..len + 64])
        }
        if !signed && KEY.is_some() {
            return Err("the signature is wrong; the file was changed or signed with another key");
        }
    } else if i.len() != len && start == 0 {
        return Err("unexpected data after the image");
    }
    Ok(Info {
        start,
        len,
        version,
        signed,
        sig,
    })
}
/// The bytes that belong in flash. The factory boot loader's start-up check zeroes only the checksum
/// field, so the signature area has to be stored as zeros (the manufacturer's updater does the same).
/// Writing the file as it is would make the router fall into recovery mode.
pub fn piece(img: &[u8], sig: (usize, usize), at: usize, n: usize) -> Vec<u8> {
    let mut v = img[at.min(img.len())..(at + n).min(img.len())].to_vec();
    for (i, b) in v.iter_mut().enumerate() {
        if (sig.0..sig.0 + sig.1).contains(&(at + i)) {
            *b = 0
        }
    }
    v
}
#[cfg(test)]
pub fn for_flash(b: &[u8], i: &Info) -> Vec<u8> {
    let (img, mut v, mut at) = (
        &b[i.start..i.start + i.len],
        piece(&b[i.start..i.start + i.len], i.sig, 0, 4096),
        4096,
    );
    while at < img.len() {
        let p = piece(img, i.sig, at, 0x8000);
        at += p.len();
        v.extend(p)
    }
    v
}
#[cfg(test)]
/// The factory boot loader's own check (_validateLocalFirmware in the published source).
pub fn factory_check(b: &[u8]) -> bool {
    let (len, o) = (be(b, 4).unwrap() as usize, be(b, 112).unwrap() as usize);
    let mut c = b[..len].to_vec();
    let want: Vec<u8> = c[o..o + 16].to_vec();
    c[o..o + 16].fill(0);
    let mut h = Md5::new();
    h.update(&c);
    h.end()[..] == want[..]
}
pub fn unhex(s: &str) -> Option<[u8; 32]> {
    let b = s.as_bytes();
    if b.len() != 64 {
        return None;
    }
    let mut o = [0; 32];
    for (o, c) in o.iter_mut().zip(b.chunks_exact(2)) {
        *o = ((c[0] as char).to_digit(16)? << 4 | (c[1] as char).to_digit(16)?) as u8
    }
    Some(o)
}

/// MD5, only because the factory boot loader uses it as its checksum.
pub struct Md5 {
    s: [u32; 4],
    n: u64,
    b: [u8; 64],
}
impl Md5 {
    pub fn new() -> Md5 {
        Md5 {
            s: [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476],
            n: 0,
            b: [0; 64],
        }
    }
    fn block(&mut self) {
        const R: [u32; 16] = [7, 12, 17, 22, 5, 9, 14, 20, 4, 11, 16, 23, 6, 10, 15, 21];
        let [mut a, mut b, mut c, mut d] = self.s;
        for i in 0..64usize {
            let (f, g) = match i / 16 {
                0 => (b & c | !b & d, i),
                1 => (d & b | !d & c, 5 * i + 1),
                2 => (b ^ c ^ d, 3 * i + 5),
                _ => (c ^ (b | !d), 7 * i),
            };
            let g = g % 16 * 4;
            let m = u32::from_le_bytes([self.b[g], self.b[g + 1], self.b[g + 2], self.b[g + 3]]);
            let x = f.wrapping_add(a).wrapping_add(K[i]).wrapping_add(m);
            (a, d, c, b) = (
                d,
                c,
                b,
                b.wrapping_add(x.rotate_left(R[i / 16 * 4 + i % 4])),
            );
        }
        for (s, v) in self.s.iter_mut().zip([a, b, c, d]) {
            *s = s.wrapping_add(v)
        }
    }
    pub fn update(&mut self, mut p: &[u8]) {
        while !p.is_empty() {
            let o = (self.n % 64) as usize;
            let k = p.len().min(64 - o);
            self.b[o..o + k].copy_from_slice(&p[..k]);
            self.n += k as u64;
            p = &p[k..];
            if o + k == 64 {
                self.block()
            }
        }
    }
    pub fn end(mut self) -> [u8; 16] {
        let bits = self.n * 8;
        self.update(&[0x80]);
        while self.n % 64 != 56 {
            self.update(&[0])
        }
        self.update(&bits.to_le_bytes());
        let mut o = [0; 16];
        for (o, s) in o.chunks_exact_mut(4).zip(self.s) {
            o.copy_from_slice(&s.to_le_bytes())
        }
        o
    }
}
const K: [u32; 64] = [
    0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501,
    0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
    0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8,
    0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
    0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
    0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
    0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
    0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
];

#[cfg(test)]
pub mod tests {
    use super::*;
    pub fn sample(n: usize) -> Vec<u8> {
        let mut b = vec![0u8; n];
        b[..4].copy_from_slice(b"IMG0");
        b[4..8].copy_from_slice(&(n as u32).to_be_bytes());
        b[8..12].copy_from_slice(&PRODUCT.to_be_bytes());
        for (i, o, l) in [(5, 128u32, 64u32), (6, 256, 16)] {
            b[64 + i * 8..68 + i * 8].copy_from_slice(&o.to_be_bytes());
            b[68 + i * 8..72 + i * 8].copy_from_slice(&l.to_be_bytes())
        }
        seal(&mut b);
        b
    }
    fn seal(b: &mut [u8]) {
        b[256..272].fill(0);
        let mut h = Md5::new();
        h.update(b);
        let d = h.end();
        b[256..272].copy_from_slice(&d)
    }
    #[test]
    fn md5_vectors() {
        for (s, x) in [
            ("", 0xd41d8cd98f00b204e9800998ecf8427eu128),
            ("abc", 0x900150983cd24fb0d6963f7d28e17f72),
            (
                "12345678901234567890123456789012345678901234567890123456789012345678901234567890",
                0x57edf4a22be3c955ac49da2e2107b67a,
            ),
        ] {
            let mut h = Md5::new();
            h.update(s.as_bytes());
            assert_eq!(u128::from_be_bytes(h.end()), x)
        }
    }
    #[test]
    fn images() {
        let g = sample(0x3000);
        assert_eq!(check(&g).unwrap().len, 0x3000);
        assert!(check(&g[..0x2fff]).is_err() && factory_check(&for_flash(&g, &check(&g).unwrap())));
        let bad = |f: &dyn Fn(&mut Vec<u8>)| {
            let mut b = g.clone();
            f(&mut b);
            seal(&mut b);
            check(&b).unwrap_err()
        };
        bad(&|b| b[11] = 2);
        bad(&|b| b[20] = 1);
        bad(&|b| b[64 + 43] = 0x81);
        bad(&|b| b[4] = 1);
        bad(&|b| b.push(0));
        let mut b = g.clone();
        b[0x2000] ^= 1;
        assert!(check(&b).is_err());
    }
    /// The manufacturer's own file must pass (kept outside the repository).
    #[test]
    fn stock_image() {
        if let Ok(b) = std::fs::read("/w/stock/fw.bin") {
            let i = check(&b).unwrap();
            assert_eq!((i.start, i.len, i.signed), (20, b.len() - 20, false));
            assert!(!factory_check(&b[20..]) && factory_check(&for_flash(&b, &i)))
        } else {
            eprintln!("stock file not present: skipped")
        }
    }
}
