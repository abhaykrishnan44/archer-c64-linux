// SPDX-License-Identifier: GPL-2.0-or-later
//! Every system call that std does not offer, wrapped so the rest of the program is safe code.
//! This file and tls.rs are the only places allowed to contain `unsafe`.
#![allow(unsafe_code)]
use std::ffi::{CString, c_char, c_int, c_ulong, c_void};
use std::fs::File;
use std::io::{self, Error, Result};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::process::Command;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct PollFd {
    pub fd: RawFd,
    pub events: i16,
    pub revents: i16,
}
pub const IN: i16 = 1;
pub const OUT: i16 = 4;

#[repr(C)]
struct Timespec {
    sec: i64,
    nsec: i32,
    pad: i32,
}
#[repr(C)]
struct Iovec {
    base: *mut c_void,
    len: usize,
}
#[repr(C)]
struct Msghdr {
    name: *mut c_void,
    namelen: u32,
    iov: *mut Iovec,
    iovlen: IovLen,
    control: *mut c_void,
    controllen: CtlLen,
    flags: c_int,
}
#[cfg(target_pointer_width = "32")]
type IovLen = c_int;
#[cfg(target_pointer_width = "32")]
type CtlLen = u32;
#[cfg(target_pointer_width = "64")]
type IovLen = usize;
#[cfg(target_pointer_width = "64")]
type CtlLen = usize;
#[repr(C)]
struct CmsgFd {
    len: CtlLen,
    level: c_int,
    ty: c_int,
    fd: c_int,
    pad: c_int,
}

unsafe extern "C" {
    fn poll(p: *mut PollFd, n: c_ulong, ms: c_int) -> c_int;
    fn socket(d: c_int, t: c_int, p: c_int) -> c_int;
    fn bind(f: c_int, a: *const c_void, n: u32) -> c_int;
    fn setsockopt(f: c_int, l: c_int, o: c_int, v: *const c_void, n: u32) -> c_int;
    fn getsockopt(f: c_int, l: c_int, o: c_int, v: *mut c_void, n: *mut u32) -> c_int;
    fn sendmsg(f: c_int, m: *const Msghdr, fl: c_int) -> isize;
    fn recvmsg(f: c_int, m: *mut Msghdr, fl: c_int) -> isize;
    fn mount(
        s: *const c_char,
        t: *const c_char,
        f: *const c_char,
        fl: c_ulong,
        d: *const c_void,
    ) -> c_int;
    fn ioctl(f: c_int, r: IoctlReq, a: *mut c_void) -> c_int;
    fn memfd_create(n: *const c_char, fl: u32) -> c_int;
    fn fcntl(f: c_int, c: c_int, a: c_int) -> c_int;
    fn getrandom(p: *mut c_void, n: usize, f: u32) -> isize;
    fn reboot(c: c_int) -> c_int;
    #[cfg_attr(target_pointer_width = "32", link_name = "__clock_settime64")]
    #[allow(dead_code)]
    fn clock_settime(c: c_int, t: *const Timespec) -> c_int;
    fn waitpid(p: c_int, s: *mut c_int, o: c_int) -> c_int;
    fn kill(p: c_int, s: c_int) -> c_int;
    fn setgroups(n: usize, g: *const u32) -> c_int;
    fn setgid(g: u32) -> c_int;
    fn setuid(u: u32) -> c_int;
    fn setsid() -> c_int;
    fn prctl(o: c_int, a: c_ulong, b: c_ulong, c: c_ulong, d: c_ulong) -> c_int;
    fn mlockall(f: c_int) -> c_int;
    fn signal(s: c_int, h: usize) -> usize;
    fn sync();
    fn mmap(a: *mut c_void, n: usize, p: c_int, f: c_int, fd: c_int, o: OffT) -> *mut c_void;
    fn munmap(a: *mut c_void, n: usize) -> c_int;
    fn swapon(p: *const c_char, f: c_int) -> c_int;
}
#[cfg(any(target_env = "musl", target_pointer_width = "64"))]
type OffT = i64;
#[cfg(not(any(target_env = "musl", target_pointer_width = "64")))]
type OffT = i32;
#[cfg(target_env = "musl")]
type IoctlReq = c_int;
#[cfg(not(target_env = "musl"))]
type IoctlReq = c_ulong;

fn ck(r: c_int) -> Result<c_int> {
    if r < 0 {
        Err(Error::last_os_error())
    } else {
        Ok(r)
    }
}
fn cs(s: &str) -> Result<CString> {
    CString::new(s).map_err(|_| Error::from(io::ErrorKind::InvalidInput))
}

/// Wait for events. A signal counts as "nothing happened".
pub fn wait(fds: &mut [PollFd], ms: i32) -> usize {
    // SAFETY: the slice is valid for its length.
    let n = unsafe { poll(fds.as_mut_ptr(), fds.len() as c_ulong, ms) };
    if n < 0 {
        for f in fds {
            f.revents = 0
        }
        0
    } else {
        n as usize
    }
}

/// Netlink socket of the given family, bound to the multicast groups, with a 2 s receive timeout.
pub fn netlink(proto: i32, groups: u32) -> Result<File> {
    // SAFETY: plain socket calls; the address is a 12-byte sockaddr_nl; the fd is owned at once.
    unsafe {
        let f = OwnedFd::from_raw_fd(ck(socket(16, 3 | 0o2000000, proto))?);
        let mut a = [0u8; 12];
        a[..2].copy_from_slice(&16u16.to_ne_bytes());
        a[8..].copy_from_slice(&groups.to_ne_bytes());
        ck(bind(f.as_raw_fd(), a.as_ptr().cast(), 12))?;
        let big = 262144i32;
        setsockopt(f.as_raw_fd(), 1, 8, (&raw const big).cast(), 4); // SO_RCVBUF, best effort
        setsockopt(f.as_raw_fd(), 1, 7, (&raw const big).cast(), 4); // SO_SNDBUF
        let f = File::from(f);
        rcv_timeout(&f, 2)?;
        Ok(f)
    }
}
fn rcv_timeout(f: &impl AsRawFd, sec: i64) -> Result<()> {
    let old = [sec as c_ulong, 0]; // struct timeval with native long; SO_RCVTIMEO_OLD
    // SAFETY: pointer and length match the array.
    ck(unsafe {
        setsockopt(
            f.as_raw_fd(),
            1,
            20,
            old.as_ptr().cast(),
            size_of_val(&old) as u32,
        )
    })
    .map(|_| ())
}
/// uid of the process on the other end of a unix socket.
pub fn peer_uid(s: &UnixStream) -> Option<u32> {
    let (mut c, mut n) = ([0u32; 3], 12u32);
    // SAFETY: struct ucred is three 32-bit words.
    (unsafe { getsockopt(s.as_raw_fd(), 1, 17, c.as_mut_ptr().cast(), &mut n) } == 0)
        .then_some(c[1])
}
/// Send one byte plus an open file over a unix socket.
pub fn send_fd(s: &UnixStream, fd: &impl AsRawFd) -> Result<()> {
    let mut b = [1u8];
    let mut io = Iovec {
        base: b.as_mut_ptr().cast(),
        len: 1,
    };
    let mut c = CmsgFd {
        len: (size_of::<CtlLen>() + 12) as CtlLen,
        level: 1,
        ty: 1,
        fd: fd.as_raw_fd(),
        pad: 0,
    };
    let m = Msghdr {
        name: std::ptr::null_mut(),
        namelen: 0,
        iov: &mut io,
        iovlen: 1,
        control: (&raw mut c).cast(),
        controllen: c.len,
        flags: 0,
    };
    // SAFETY: all pointers in m outlive the call.
    if unsafe { sendmsg(s.as_raw_fd(), &m, 0x4000) } == 1 {
        Ok(())
    } else {
        Err(Error::last_os_error())
    }
}
pub fn recv_fd(s: &UnixStream) -> Result<File> {
    let mut b = [0u8];
    let mut io = Iovec {
        base: b.as_mut_ptr().cast(),
        len: 1,
    };
    let mut c = CmsgFd {
        len: 0,
        level: 0,
        ty: 0,
        fd: -1,
        pad: 0,
    };
    let want = (size_of::<CtlLen>() + 12) as CtlLen;
    let mut m = Msghdr {
        name: std::ptr::null_mut(),
        namelen: 0,
        iov: &mut io,
        iovlen: 1,
        control: (&raw mut c).cast(),
        controllen: want,
        flags: 0,
    };
    // SAFETY: buffers are sized as declared; the fd is taken only if the kernel filled in SCM_RIGHTS.
    unsafe {
        if recvmsg(s.as_raw_fd(), &mut m, 0x40000000) == 1
            && c.len == want
            && c.level == 1
            && c.ty == 1
            && c.fd >= 0
        {
            Ok(File::from_raw_fd(c.fd))
        } else {
            Err(io::ErrorKind::InvalidData.into())
        }
    }
}
pub fn mnt(src: &str, dst: &str, fs: &str, flags: u32, data: &str) -> Result<()> {
    let (s, d, f, o) = (cs(src)?, cs(dst)?, cs(fs)?, cs(data)?);
    // SAFETY: NUL-terminated strings that outlive the call.
    ck(unsafe {
        mount(
            s.as_ptr(),
            d.as_ptr(),
            f.as_ptr(),
            flags as c_ulong,
            o.as_ptr().cast(),
        )
    })
    .map(|_| ())
}
/// Unnamed file in RAM that can be sealed.
pub fn memfd(name: &str) -> Result<File> {
    let n = cs(name)?;
    // SAFETY: valid string; fd owned at once.
    unsafe { Ok(File::from_raw_fd(ck(memfd_create(n.as_ptr(), 3))?)) }
}
/// A sealed memfd mapped read-only. Sealing makes this sound: nobody, including holders of other
/// descriptors, can change or shrink the file any more.
pub struct Map(*mut c_void, usize);
impl Map {
    pub fn seal(f: &File) -> Result<Map> {
        // F_ADD_SEALS once; later calls find all four seals in place (F_GET_SEALS)
        if unsafe { fcntl(f.as_raw_fd(), 1034, 0) } != 15 {
            ck(unsafe { fcntl(f.as_raw_fd(), 1033, 15) })?;
        }
        let n = f.metadata()?.len() as usize;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        // SAFETY: fresh read-only shared mapping of n bytes of a file that can no longer change size.
        let p = unsafe { mmap(std::ptr::null_mut(), n, 1, 1, f.as_raw_fd(), 0) };
        if p as isize == -1 {
            Err(Error::last_os_error())
        } else {
            Ok(Map(p, n))
        }
    }
}
impl std::ops::Deref for Map {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.0.cast(), self.1) }
    }
}
impl Drop for Map {
    fn drop(&mut self) {
        unsafe {
            munmap(self.0, self.1);
        }
    }
}
pub fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    // SAFETY: b is N writable bytes. Blocks only until the kernel pool is ready (once per boot).
    if unsafe { getrandom(b.as_mut_ptr().cast(), N, 0) } != N as isize {
        std::process::abort()
    }
    b
}
pub fn sys_reboot(off: bool) -> ! {
    // SAFETY: no memory involved.
    unsafe {
        sync();
        reboot(if off { 0x4321fedc } else { 0x01234567 });
    }
    loop {
        std::thread::sleep(std::time::Duration::from_secs(60))
    }
}
pub fn set_clock(sec: i64) -> Result<()> {
    let t = Timespec {
        sec,
        nsec: 0,
        pad: 0,
    };
    // SAFETY: layout matches the 64-bit time_t timespec (nsec, then padding, little endian).
    #[cfg(target_pointer_width = "32")]
    {
        ck(unsafe { clock_settime(0, &t) }).map(|_| ())
    }
    #[cfg(not(target_pointer_width = "32"))]
    {
        let _ = (t.sec, t.nsec, t.pad);
        Err(io::ErrorKind::Unsupported.into())
    }
}
/// Reap one finished child, if any.
pub fn reap() -> Option<i32> {
    let mut s = 0;
    let p = unsafe { waitpid(-1, &mut s, 1) };
    (p > 0).then_some(p)
}
pub fn sig(pid: i32, s: i32) -> bool {
    unsafe { kill(pid, s) == 0 }
}
pub const KILL: i32 = 9;
pub const TERM: i32 = 15;

/// Become an unprivileged user for good.
pub fn drop_to(uid: u32) -> Result<()> {
    // SAFETY: no memory involved. Order matters: groups, gid, uid, then no way back.
    unsafe {
        ck(setgroups(0, std::ptr::null()))?;
        ck(setgid(uid))?;
        ck(setuid(uid))?;
        ck(prctl(38, 1, 0, 0, 0))?;
    }
    Ok(())
}
/// Child dies with its parent, has its own session, and default signal handling.
pub fn child_setup(c: &mut Command) {
    // SAFETY: only async-signal-safe calls between fork and exec.
    unsafe {
        c.pre_exec(|| {
            setsid();
            prctl(1, TERM as c_ulong, 0, 0, 0);
            signal(13, 0);
            Ok(())
        });
    }
}
/// Console shell: own session with the console as controlling terminal.
pub fn child_tty(c: &mut Command) {
    unsafe {
        c.pre_exec(|| {
            setsid();
            ioctl(0, 0x540E, std::ptr::null_mut());
            Ok(())
        });
    }
}
pub fn lock_memory() -> Result<()> {
    ck(unsafe { mlockall(3) }).map(|_| ())
}
pub fn swap_on(dev: &str) -> Result<()> {
    let d = cs(dev)?;
    ck(unsafe { swapon(d.as_ptr(), 0) }).map(|_| ())
}

static GOT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
extern "C" fn on_signal(s: c_int) {
    GOT.fetch_or(1 << s, std::sync::atomic::Ordering::Relaxed);
}
/// Remember these signals instead of dying from them.
pub fn catch(sigs: &[i32]) {
    for s in sigs {
        unsafe {
            signal(*s, on_signal as *const () as usize);
        }
    }
}
pub fn caught() -> u32 {
    GOT.swap(0, std::sync::atomic::Ordering::Relaxed)
}

/// MTD ioctls: lock state and erase. `off`/`len` are relative to the partition, and the kernel
/// refuses ranges outside it.
pub fn mtd_erase(f: &File, off: u32, len: u32) -> Result<()> {
    let mut e = [off, len];
    unsafe {
        ioctl(
            f.as_raw_fd(),
            0x4008_4d06u32 as IoctlReq,
            e.as_mut_ptr().cast(),
        ); // MEMUNLOCK: fails on chips without locks
        ck(ioctl(
            f.as_raw_fd(),
            0x4008_4d02u32 as IoctlReq,
            e.as_mut_ptr().cast(),
        ))
        .map(|_| ())
    }
}

// --- Monocypher -------------------------------------------------------------------------------
#[repr(C)]
struct ArCfg {
    alg: u32,
    blocks: u32,
    passes: u32,
    lanes: u32,
}
#[repr(C)]
struct ArIn {
    pass: *const u8,
    salt: *const u8,
    pl: u32,
    sl: u32,
}
#[repr(C)]
struct ArEx {
    key: *const u8,
    ad: *const u8,
    kl: u32,
    al: u32,
}
unsafe extern "C" {
    fn crypto_argon2(h: *mut u8, n: u32, work: *mut c_void, c: ArCfg, i: ArIn, e: ArEx);
    fn crypto_verify32(a: *const u8, b: *const u8) -> c_int;
    fn crypto_blake2b(h: *mut u8, n: usize, m: *const u8, ml: usize);
    fn crypto_x25519_public_key(p: *mut u8, s: *const u8);
    fn crypto_ed25519_check(sig: *const u8, pk: *const u8, m: *const u8, n: usize) -> c_int;
    fn crypto_aead_lock(
        c: *mut u8,
        mac: *mut u8,
        k: *const u8,
        n: *const u8,
        ad: *const u8,
        al: usize,
        p: *const u8,
        pl: usize,
    );
    fn crypto_aead_unlock(
        p: *mut u8,
        mac: *const u8,
        k: *const u8,
        n: *const u8,
        ad: *const u8,
        al: usize,
        c: *const u8,
        cl: usize,
    ) -> c_int;
}
/// Argon2id, 1 MiB, 3 passes: as strong as a 32 MiB router can afford.
pub fn argon2(pw: &[u8], salt: &[u8; 16]) -> [u8; 32] {
    let mut o = [0u8; 32];
    let mut work = vec![0u64; 128 * 1024];
    // SAFETY: work holds 1024 blocks of 1 KiB, 8-aligned; every pointer outlives the call.
    unsafe {
        crypto_argon2(
            o.as_mut_ptr(),
            32,
            work.as_mut_ptr().cast(),
            ArCfg {
                alg: 2,
                blocks: 1024,
                passes: 3,
                lanes: 1,
            },
            ArIn {
                pass: pw.as_ptr(),
                salt: salt.as_ptr(),
                pl: pw.len() as u32,
                sl: 16,
            },
            ArEx {
                key: std::ptr::null(),
                ad: std::ptr::null(),
                kl: 0,
                al: 0,
            },
        )
    }
    o
}
pub fn same(a: &[u8; 32], b: &[u8; 32]) -> bool {
    unsafe { crypto_verify32(a.as_ptr(), b.as_ptr()) == 0 }
}
pub fn blake(m: &[u8]) -> [u8; 32] {
    let mut h = [0; 32];
    unsafe { crypto_blake2b(h.as_mut_ptr(), 32, m.as_ptr(), m.len()) }
    h
}
pub fn x25519_pub(s: &[u8; 32]) -> [u8; 32] {
    let mut p = [0; 32];
    unsafe { crypto_x25519_public_key(p.as_mut_ptr(), s.as_ptr()) }
    p
}
pub fn ed25519_ok(sig: &[u8; 64], pk: &[u8; 32], m: &[u8]) -> bool {
    unsafe { crypto_ed25519_check(sig.as_ptr(), pk.as_ptr(), m.as_ptr(), m.len()) == 0 }
}
/// XChaCha20-Poly1305: nonce(24) + mac(16) + ciphertext.
pub fn lock(key: &[u8; 32], plain: &[u8]) -> Vec<u8> {
    let n = random::<24>();
    let mut o = vec![0u8; 40 + plain.len()];
    o[..24].copy_from_slice(&n);
    let (h, c) = o.split_at_mut(40);
    unsafe {
        crypto_aead_lock(
            c.as_mut_ptr(),
            h[24..].as_mut_ptr(),
            key.as_ptr(),
            n.as_ptr(),
            std::ptr::null(),
            0,
            plain.as_ptr(),
            plain.len(),
        )
    }
    o
}
pub fn unlock(key: &[u8; 32], b: &[u8]) -> Option<Vec<u8>> {
    if b.len() < 40 {
        return None;
    }
    let mut p = vec![0u8; b.len() - 40];
    let r = unsafe {
        crypto_aead_unlock(
            p.as_mut_ptr(),
            b[24..].as_ptr(),
            key.as_ptr(),
            b.as_ptr(),
            std::ptr::null(),
            0,
            b[40..].as_ptr(),
            p.len(),
        )
    };
    (r == 0).then_some(p)
}
