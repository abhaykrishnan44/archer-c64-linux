// SPDX-License-Identifier: GPL-2.0-or-later
//! Process 1: mount, prepare memory, start the core process, keep it running, reap orphans. Nothing else.
use crate::sys;
use std::fs::{self, OpenOptions};
use std::os::unix::fs::{MetadataExt, PermissionsExt, chown, symlink};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

fn dir(p: &str, uid: u32, mode: u32) {
    let _ = fs::create_dir_all(p);
    let _ = chown(p, Some(uid), Some(uid));
    let _ = fs::set_permissions(p, fs::Permissions::from_mode(mode));
}
/// Compressed swap in RAM, if the kernel has it: buys roughly 8 MB of headroom.
fn zram() -> std::io::Result<()> {
    const MB: u64 = 12;
    fs::write("/sys/block/zram0/disksize", (MB << 20).to_string())?;
    let mut p = vec![0u8; 4096];
    p[1024..1028].copy_from_slice(&1u32.to_ne_bytes());
    p[1028..1032].copy_from_slice(&((MB << 20) as u32 / 4096 - 1).to_ne_bytes());
    p[4086..].copy_from_slice(b"SWAPSPACE2");
    fs::write("/dev/zram0", p)?;
    sys::swap_on("/dev/zram0")
}
fn shell() -> Option<Child> {
    let tty = || {
        OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/console")
            .ok()
    };
    let mut c = Command::new("/bin/sh");
    c.arg("-l")
        .env_clear()
        .env("PATH", "/sbin:/bin")
        .env("HOME", "/root")
        .env("TERM", "vt100")
        .stdin(tty()?)
        .stdout(tty()?)
        .stderr(tty()?)
        .current_dir("/");
    sys::child_tty(&mut c);
    c.spawn().ok()
}
pub fn main() -> ! {
    const NOSUID: u32 = 2;
    const NODEV: u32 = 4;
    const NOEXEC: u32 = 8;
    let _ = sys::mnt("proc", "/proc", "proc", NOSUID | NODEV | NOEXEC, "");
    let _ = sys::mnt("sysfs", "/sys", "sysfs", NOSUID | NODEV | NOEXEC, "");
    // Boot LED loading bar step 1/5: light Power immediately, clear the rest (core::lights() advances stages 2–5).
    for (led, val) in [
        ("green:power", "1"),
        ("green:wlan2g", "0"),
        ("green:wlan5g", "0"),
        ("green:lan", "0"),
        ("green:wan", "0"),
        ("orange:wan", "0"),
    ] {
        let _ = fs::write(format!("/sys/class/leds/{led}/trigger"), "none");
        let _ = fs::write(format!("/sys/class/leds/{led}/brightness"), val);
    }
    let on = |p: &str| fs::metadata(p).map(|m| m.dev()).unwrap_or(0);
    if on("/dev") == on("/") {
        let _ = sys::mnt("dev", "/dev", "devtmpfs", NOSUID, "mode=755");
    }
    let _ = fs::create_dir("/dev/pts");
    let _ = sys::mnt(
        "devpts",
        "/dev/pts",
        "devpts",
        NOSUID | NOEXEC,
        "mode=600,ptmxmode=666",
    );
    let _ = sys::mnt(
        "run",
        "/run",
        "tmpfs",
        NOSUID | NODEV | NOEXEC,
        "size=8m,nr_inodes=512,mode=755",
    );
    for (p, u, m) in [
        ("/run/a8", 0, 0o711),
        ("/run/ctl", 0, 0o755),
        ("/run/dns", 101, 0o755),
        ("/run/dnsmasq", 102, 0o755),
        ("/run/hostapd", 0, 0o700),
        ("/run/uplink", 0, 0o700),
        ("/run/ppp", 0, 0o700),
        ("/run/ssh", 0, 0o700),
        ("/run/root", 0, 0o700),
        ("/run/tmp", 0, 0o1777),
        ("/run/lock", 0, 0o700),
    ] {
        dir(p, u, m)
    }
    let _ = symlink("/proc/self/fd", "/dev/fd");
    let _ = zram();
    sys::catch(&[1, 10, 12, 15]);
    let (mut core, mut last): (Option<Child>, Instant) = (None, Instant::now());
    let (mut sh, mut quick) = (None, 0u64);
    let console = !fs::read_to_string("/proc/cmdline")
        .unwrap_or_default()
        .split_whitespace()
        .any(|w| w == "a8.noshell");
    loop {
        if core.is_none() && (last.elapsed() >= Duration::from_secs(quick.min(10)) || quick == 0) {
            last = Instant::now();
            core = Command::new("/sbin/a8")
                .arg("core")
                .env_clear()
                .env("PATH", "/sbin:/bin")
                .spawn()
                .ok();
            if core.is_none() {
                quick += 1
            }
        }
        // no new shell while the firmware is being replaced
        if console
            && sh.is_none()
            && fs::metadata("/run/a8/noshell").is_err()
            && last.elapsed() > Duration::from_secs(2)
        {
            sh = shell()
        }
        while let Some(p) = sys::reap() {
            if core.as_ref().is_some_and(|c| c.id() as i32 == p) {
                core = None;
                quick = if last.elapsed() > Duration::from_secs(30) {
                    1
                } else {
                    quick + 1
                };
                last = Instant::now()
            }
            if sh.as_ref().is_some_and(|c| c.id() as i32 == p) {
                sh = None
            }
        }
        let s = sys::caught();
        if s & (1 << 15 | 1 << 12 | 1 << 10) != 0 {
            if let Some(c) = &core {
                sys::sig(c.id() as i32, sys::TERM);
                for _ in 0..40 {
                    if sys::reap() == Some(c.id() as i32) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(100))
                }
            }
            sys::sys_reboot(s & (1 << 15) == 0)
        }
        sys::wait(&mut [], 500);
    }
}
