// SPDX-License-Identifier: GPL-2.0-or-later
//! Safe wrapper around the wolfSSL glue in c/tls_shim.c. Second and last place with `unsafe`.
#![allow(unsafe_code)]
use std::ffi::{CString, c_char, c_int, c_void};
use std::io::{Error, ErrorKind, Read, Result, Write};
use std::net::TcpStream;
use std::os::fd::AsRawFd;

#[cfg(feature = "tls")]
unsafe extern "C" {
    fn a8_ctx_client(r: *const u8, n: u32) -> *mut c_void;
    #[allow(dead_code)]
    fn a8_ctx_server(c: *const u8, cn: u32, k: *const u8, kn: u32) -> *mut c_void;
    fn a8_tls_new(c: *mut c_void, fd: c_int, name: *const c_char, pin: *const u8) -> *mut c_void;
    fn a8_tls_shake(t: *mut c_void, e: *mut c_int) -> c_int;
    fn a8_tls_read(t: *mut c_void, b: *mut c_void, n: c_int) -> c_int;
    fn a8_tls_write(t: *mut c_void, b: *const c_void, n: c_int) -> c_int;
    fn a8_tls_free(t: *mut c_void);
    fn a8_gencert(
        cn: *const c_char,
        san: *const u8,
        sn: c_int,
        k: *mut u8,
        kn: *mut c_int,
        c: *mut u8,
        cn2: *mut c_int,
    ) -> c_int;
}
/// Host builds (unit tests, fuzzing) have no TLS library: every call reports failure.
#[cfg(not(feature = "tls"))]
mod stub {
    use super::*;
    pub unsafe fn a8_ctx_client(_: *const u8, _: u32) -> *mut c_void {
        std::ptr::null_mut()
    }
    pub unsafe fn a8_ctx_server(_: *const u8, _: u32, _: *const u8, _: u32) -> *mut c_void {
        std::ptr::null_mut()
    }
    pub unsafe fn a8_tls_new(
        _: *mut c_void,
        _: c_int,
        _: *const c_char,
        _: *const u8,
    ) -> *mut c_void {
        std::ptr::null_mut()
    }
    pub unsafe fn a8_tls_shake(_: *mut c_void, _: *mut c_int) -> c_int {
        -3
    }
    pub unsafe fn a8_tls_read(_: *mut c_void, _: *mut c_void, _: c_int) -> c_int {
        -3
    }
    pub unsafe fn a8_tls_write(_: *mut c_void, _: *const c_void, _: c_int) -> c_int {
        -3
    }
    pub unsafe fn a8_tls_free(_: *mut c_void) {}
    pub unsafe fn a8_gencert(
        _: *const c_char,
        _: *const u8,
        _: c_int,
        _: *mut u8,
        _: *mut c_int,
        _: *mut u8,
        _: *mut c_int,
    ) -> c_int {
        -1
    }
}
#[cfg(not(feature = "tls"))]
use stub::*;

/// Trusted root certificates for DNS-over-TLS and list downloads (DER, length-prefixed).
#[cfg(feature = "tls")]
static ROOTS: &[u8] = include_bytes!(env!("A8_ROOTS"));
#[cfg(not(feature = "tls"))]
static ROOTS: &[u8] = &[];

/// Lives as long as the process (one per process), so it is never freed.
pub struct Ctx(*mut c_void);
pub struct Tls {
    t: *mut c_void,
    pub sock: TcpStream,
    up: bool,
}
fn want(r: c_int, e: c_int) -> Error {
    match r {
        -1 | -2 => ErrorKind::WouldBlock.into(),
        _ => Error::other(format!("TLS error {e}")),
    }
}

impl Ctx {
    pub fn client() -> Option<Ctx> {
        let p = unsafe { a8_ctx_client(ROOTS.as_ptr(), ROOTS.len() as u32) };
        (!p.is_null()).then_some(Ctx(p))
    }
    #[allow(dead_code)]
    pub fn server(cert: &[u8], key: &[u8]) -> Option<Ctx> {
        let p = unsafe {
            a8_ctx_server(
                cert.as_ptr(),
                cert.len() as u32,
                key.as_ptr(),
                key.len() as u32,
            )
        };
        (!p.is_null()).then_some(Ctx(p))
    }
    /// Client side: the server must prove `name` with a trusted certificate, or match `pin`.
    pub fn connect(&self, sock: TcpStream, name: &str, pin: Option<[u8; 32]>) -> Option<Tls> {
        let n = CString::new(name).ok()?;
        self.make(
            sock,
            n.as_ptr(),
            pin.as_ref().map_or(std::ptr::null(), |p| p.as_ptr()),
        )
    }
    #[allow(dead_code)]
    pub fn accept(&self, sock: TcpStream) -> Option<Tls> {
        self.make(sock, std::ptr::null(), std::ptr::null())
    }
    fn make(&self, sock: TcpStream, name: *const c_char, pin: *const u8) -> Option<Tls> {
        // SAFETY: the context outlives the process's connections; name and pin are copied by the callee;
        // the socket stays open as long as the Tls value that owns it.
        let t = unsafe { a8_tls_new(self.0, sock.as_raw_fd(), name, pin) };
        (!t.is_null()).then_some(Tls { t, sock, up: false })
    }
}
impl Tls {
    /// Drive the handshake. WouldBlock = call again when the socket is ready.
    pub fn shake(&mut self) -> Result<()> {
        if self.up {
            return Ok(());
        }
        let mut e = 0;
        match unsafe { a8_tls_shake(self.t, &mut e) } {
            0 => {
                self.up = true;
                Ok(())
            }
            r => Err(want(r, e)),
        }
    }
    pub fn ready(&self) -> bool {
        self.up
    }
}
impl Read for Tls {
    fn read(&mut self, b: &mut [u8]) -> Result<usize> {
        self.shake()?;
        // SAFETY: b is valid for the length given.
        match unsafe { a8_tls_read(self.t, b.as_mut_ptr().cast(), b.len().min(1 << 20) as c_int) } {
            r if r >= 0 => Ok(r as usize),
            -3 => Ok(0),
            r => Err(want(r, 0)),
        }
    }
}
impl Write for Tls {
    fn write(&mut self, b: &[u8]) -> Result<usize> {
        self.shake()?;
        match unsafe { a8_tls_write(self.t, b.as_ptr().cast(), b.len().min(1 << 20) as c_int) } {
            r if r >= 0 => Ok(r as usize),
            r => Err(want(r, 0)),
        }
    }
    fn flush(&mut self) -> Result<()> {
        Ok(())
    }
}
impl Drop for Tls {
    fn drop(&mut self) {
        unsafe { a8_tls_free(self.t) }
    }
}

/// (private key, certificate), both DER.
pub fn gencert(name: &str, san: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    let n = CString::new(name).ok()?;
    let (mut k, mut c) = (vec![0u8; 256], vec![0u8; 1024]);
    let (mut kn, mut cn) = (256, 1024);
    // SAFETY: buffer sizes are passed in and out.
    if unsafe {
        a8_gencert(
            n.as_ptr(),
            san.as_ptr(),
            san.len() as c_int,
            k.as_mut_ptr(),
            &mut kn,
            c.as_mut_ptr(),
            &mut cn,
        )
    } != 0
    {
        return None;
    }
    k.truncate(kn as usize);
    c.truncate(cn as usize);
    Some((k, c))
}
