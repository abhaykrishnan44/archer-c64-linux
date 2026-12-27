#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""End to end boot-path tests on the virtual router (see vrouter.py).
Run in the a8-build container:  python3 tests/emu/test_chain.py [name...]"""
import argparse, os, random, struct, subprocess, sys, time, zlib
H = os.path.dirname(os.path.abspath(__file__))
sys.path[:0] = [H, H + "/../../tools"]
import a8img, vrouter
from vrouter import LINK, Router
from unicorn.arm_const import *
O = os.environ.get("OUT", "/w/build/boot")
STOCK = open("/w/stock/fw.bin", "rb").read()
HTTP_CHECK, HTTP_UPGRADE = (0x41E15804, 0x41E15890) if vrouter.A8 else (0x41E21974, 0x41E21A0C)   # do_http_check, do_http_upgrade
UPLOAD = 0x40200000
KADDR, DADDR = a8img.KERNEL_ADDR, a8img.DTB_ADDR


STUB = os.environ.get("STUB", "stub.bin")               # also run with STUB=stub-router.bin
IN_STUB = lambda pc: 0x41C00000 <= pc < 0x41C01000
TICKS_MS = 10400                                        # as U-Boot's own mdelay() counts


def fixture(name, watchdog=0, attempts=0, rootfs=700_000, stub=None):
    rnd = random.Random(1)
    k = bytearray(rnd.randbytes(1_500_000))
    k[0:4] = struct.pack("<I", 0xEAFFFFFE)              # "kernel" that hangs at once: b .
    k[0x24:0x28] = struct.pack("<I", 0x016F2818)
    open(O + "/t-kernel", "wb").write(k); open(O + "/t-rootfs", "wb").write(b"hsqs" + rnd.randbytes(rootfs))
    subprocess.run(["dtc", "-q", "-I", "dts", "-O", "dtb", "-o", O + "/t.dtb", H + "/../data/test.dts"], check=True)
    out, sys.stdout = sys.stdout, open(os.devnull, "w")
    try:
        a8img.build(argparse.Namespace(stub=f"{O}/{stub or STUB}", kernel=O + "/t-kernel", dtb=O + "/t.dtb", rootfs=O + "/t-rootfs",
                    any_rootfs=False, version=0x5A010D0F, watchdog=watchdog, attempts=attempts, output=f"{O}/t-{name}.bin"))
    finally:
        sys.stdout = out
    return open(f"{O}/t-{name}.bin", "rb").read()


def stock_flash():
    """4 MiB as on a stock unit; the unit-specific sectors hold a recognisable pattern."""
    f = bytearray(b"\xff" * 0x400000)
    f[:0x25000] = open(vrouter.DUMP, "rb").read()[:0x25000]
    img = a8img.check(STOCK)["flashed"]; f[0x25000:0x25000 + len(img)] = img
    f[0x3e8000:0x400000] = random.Random(2).randbytes(0x18000)
    f[0x3fe000 + 0x44:0x3fe000 + 0x48] = b"US\0\0"; f[0x3fe000 + 0x50:0x3fe000 + 0x52] = b"US"
    return f


def reseal(d):
    d = bytearray(d); d[4:20] = a8img.upload_md5(d); return bytes(d)


def power_on(flash, button=False, nonrst2=0, seconds=60, enforce=False, switch_held=False):
    """Returns (router, console text, where it ended)."""
    r, end = Router(flash, button=button, nonrst2=nonrst2, enforce=enforce, switch_held=switch_held), {}
    def kernel(): end["at"] = "kernel"; r.stop("kernel")
    def tx(u, off, size, val, base, orig=r.wr):
        orig(u, off, size, val, base)
        if r.uart.endswith(b"start infinite loop! --debug by HouXB\r\n"): end["at"] = "web recovery"; r.stop("web")
        if r.uart.endswith(b"MT7626> "): end["at"] = "console"; r.stop("console")
    r.wr = tx; r.cold_start(); r.hook(KADDR, kernel)
    why = r.run(LINK, seconds, until=0x40205000)
    if why is None: end["at"] = "stock OS"
    if why == "RESET": end["at"] = "reset"
    return r, r.text(), end.get("at", why)


def upload(r, data):
    r.u.mem_write(UPLOAD, data); r.flash_ops.clear()
    rc = r.call(HTTP_CHECK, len(data))
    if rc == 0: rc = r.call(HTTP_UPGRADE, len(data)); return ("written" if rc == 0 else f"write failed {rc}"), r.text()
    return "refused", r.text()


def outside(before, after):
    """Changed 4 KiB sectors outside FIRMWARE and CONFIG."""
    return [hex(a) for a in range(0, 0x400000, 4096) if before[a:a + 4096] != after[a:a + 4096]
            and not 0x25000 <= a < 0x3e8000 and not 0x3f6000 <= a < 0x3fc000]


def check_cpu(r, data):
    img = data[20:]; t = a8img.table(img); ko, kn = t[a8img.VXIMG]
    sctlr = r.u.reg_read(UC_ARM_REG_CP_REG, (15, 0, 0, 1, 0, 0, 0, False))
    cpsr = r.u.reg_read(UC_ARM_REG_CPSR)
    assert sctlr & 0x1005 == 0, f"SCTLR {sctlr:#x}: MMU/caches still on"
    assert cpsr & 0xDF == 0xD3, f"CPSR {cpsr:#x}"
    assert (r.reg(0), r.reg(1), r.reg(2)) == (0, 0xffffffff, DADDR)
    assert bytes(r.u.mem_read(KADDR, kn)) == img[ko:ko + kn], "kernel differs in RAM"
    d = bytes(r.u.mem_read(DADDR, 8)); assert d[:4] == b"\xd0\x0d\xfe\xed"
    assert not r.invalid, r.invalid
    return f"SCTLR={sctlr:#x} CPSR={cpsr:#x} r0-r2={r.reg(0):#x},{r.reg(1):#x},{r.reg(2):#x} WDT_MODE={r.regs[0x10212000]:#x}"


# ------------------------------------------------------------------ tests
def t_stock_control():
    "control: stock A8 image boots through to the stock OS entry point"
    r, t, at = power_on(stock_flash()); assert at == "stock OS", at; return at


def t_install_and_boot():
    "hold reset -> upload our file -> flash -> power on -> Linux entry"
    data = fixture("plain"); before = stock_flash()
    r, t, at = power_on(before, button=True)
    assert at == "web recovery" and "Forced to enter recovery mode" in t, at
    res, t = upload(r, data); assert res == "written", (res, t)
    after = bytes(r.flash[:0x400000]); assert not outside(before, after), outside(before, after)
    n = len(data) - 20; assert after[0x25000:0x25000 + n] == data[20:], "flash differs from file"
    r2, t2, at = power_on(after); assert at == "kernel", (at, t2[-400:])
    assert not r2.flash_ops
    return check_cpu(r2, data) + f"; in the 4 MiB only firmware/config changed (the C6 code also filled its second slot above 4 MiB)"


def t_way_back():
    "from our hanging firmware: hold reset -> upload official file -> stock OS"
    data = fixture("plain"); f = stock_flash(); f[0x25000:0x25000 + len(data) - 20] = data[20:]
    r, t, at = power_on(f); assert at == "kernel"        # hangs (b .)
    r, t, at = power_on(f, button=True); assert at == "web recovery", at
    res, t = upload(r, STOCK); assert res == "written" and "RSA SIGN is error" not in t, t
    r, t, at = power_on(r.flash[:0x400000]); assert at == "stock OS", at
    return "official file accepted with a valid signature; stock OS entered"


def t_probe():
    "harmless test file: accepted, and flash ends up identical to an official install"
    p = O + "/probe.bin"; a8img.cmd_probe(argparse.Namespace(file="/w/stock/fw.bin", output=p))
    out = []
    for d in (STOCK, open(p, "rb").read()):
        r, t, at = power_on(stock_flash(), button=True); res, t = upload(r, d); assert res == "written", t
        out.append(bytes(r.flash[:0x400000])); last = t
    assert out[0] == out[1]; assert "RSA SIGN is error" in last and "permitted" in last
    return "both flash results identical"


def t_rejects():
    "damaged, oversized, truncated and wrong-product files are refused, nothing is written"
    good = fixture("plain"); cases = {}
    b = bytearray(good); b[900_000] ^= 1; cases["damaged"] = bytes(b)
    cases["truncated"] = good[:-4096]
    b = bytearray(good); so = a8img.table(good[20:])[a8img.SUPPORT][0]
    struct.pack_into(">I", b, 20 + so, 0x0C800002); struct.pack_into(">I", b, 28, 0x0C800002); cases["wrong product"] = reseal(b)
    big = 0x3D9000 if vrouter.A8 else 0x3C4000          # the A8's own loader takes up to 0x3D5000, still short of PROFILE
    b = bytearray(good) + b"\xff" * (big - len(good) + 20); struct.pack_into(">I", b, 24, big); cases["oversized"] = reseal(b)
    r, t, at = power_on(stock_flash(), button=True); before = bytes(r.flash); msgs = []
    for n, d in cases.items():
        res, t = upload(r, d); assert res == "refused", n; assert bytes(r.flash) == before and not r.flash_ops, n
        open(f"{O}/bad-{n.replace(' ', '-')}.bin", "wb").write(d)
        try: a8img.check(d); raise AssertionError("our checker accepted " + n)
        except a8img.Bad as e: msgs.append(f"{n}: {t.strip().splitlines()[0]!r}")
    return "; ".join(msgs)


def t_power_cut():
    "power fails at four points during flashing -> next power-on opens recovery by itself"
    data = fixture("plain"); res = []
    r, t, at = power_on(stock_flash(), button=True)
    r.u.mem_write(UPLOAD, data); assert r.call(HTTP_CHECK, len(data)) == 0
    full = bytes(r.flash); r.flash_ops.clear(); assert r.call(HTTP_UPGRADE, len(data)) == 0
    # Only the A8's own 4 MiB: the C6 code also fills its second slot, which the A8 does not have.
    ops, final = [o for o in r.flash_ops if o[1] < 0x400000 and o[1] < 0x3e8000], bytes(r.flash)
    for frac in (0.004, 0.3, 0.6, 0.999):                      # replay the recorded operations up to the cut
        f = bytearray(full)
        for kind, a, n in ops[:int(len(ops) * frac)]:
            f[a:a + n] = b"\xff" * n if kind == "erase" else final[a:a + n]
        r2, t, at = power_on(f[:0x400000]); assert at == "web recovery" and "Firmware check failed" in t, (frac, at)
        res.append(f"{frac:.1%}")
    return "cut after " + ", ".join(res) + " of the operations"


def t_bad_kernel_rescue():
    "image passes the factory MD5 but the kernel copy is bad -> stub opens web recovery"
    data = bytearray(fixture("plain")); ko, kn = a8img.table(data[20:])[a8img.VXIMG]
    data[20 + ko + 5000] ^= 1; mo = a8img.table(data[20:])[a8img.MD5][0]
    img = data[20:]; f = stock_flash(); f[0x25000:0x25000 + len(img)] = img
    f[0x25000 + mo:0x25000 + mo + 16] = a8img.flash_md5(bytes(img), mo)
    r, t, at = power_on(f); assert at == "web recovery" and t.count("copy error") == 3, (at, t[-300:])
    return "3 tries, then the factory U-Boot's own web page"


def t_attempts():
    "start counter and watchdog: 1st start counts and arms; after 3 failures web recovery"
    data = fixture("wdt", watchdog=30, attempts=3); f = stock_flash(); f[0x25000:0x25000 + len(data) - 20] = data[20:]
    n, seen = 0, []
    for i in range(5):
        r, t, at = power_on(f, nonrst2=n); n = r.regs[0x10212024]; seen.append(at)
        if at == "kernel":
            assert r.regs[0x10212000] & 0x4D == 5, hex(r.regs[0x10212000])
            assert r.regs[0x10212004] == (30 * 64) << 5 | 8 and r.regs[0x10212008] == 0x1971
    assert seen == ["kernel"] * 3 + ["web recovery", "kernel"], seen
    return " -> ".join(seen)


def t_software_recovery():
    "Linux can ask for recovery by clearing the 16 MD5 bytes (no erase needed)"
    data = fixture("plain"); mo = a8img.table(data[20:])[a8img.MD5][0]
    f = stock_flash(); f[0x25000:0x25000 + len(data) - 20] = data[20:]; f[0x25000 + mo:0x25000 + mo + 16] = bytes(16)
    r, t, at = power_on(f); assert at == "web recovery", at; return at


def t_enforcing_unit():
    "HYPOTHETICAL unit that refuses unsigned files (two instructions patched): nothing is written"
    r, t, at = power_on(stock_flash(), button=True, enforce=True); assert at == "web recovery"
    before = bytes(r.flash)
    for d in (fixture("plain"), open(O + "/probe.bin", "rb").read()):
        res, t = upload(r, d); assert res == "refused" and "RSA SIGN is error" in t, t
        assert bytes(r.flash) == before and not r.flash_ops
    res, t = upload(r, STOCK); assert res == "written", t
    return "our file and the probe refused with flash unchanged; official file still accepted"


def flashed(data):
    f = stock_flash(); f[0x25000:0x25000 + len(data) - 20] = data[20:]; return f


def pulse(r):
    """(low ms, ms from release to the end, by whom) of the last reset pulse outside our stub."""
    lows = [(a, b) for a, b in zip(r.sw, r.sw[1:]) if a[2] == 0 and b[2] == 1 and not IN_STUB(a[1])]
    assert lows, r.sw; a, b = lows[-1]
    return (b[0] - a[0]) / TICKS_MS, (r.ticks - b[0]) / TICKS_MS


def t_switch_order():
    "router stub: pulls GPIO 60 low as its very first writes, never high, and Linux gets it low"
    r, end = Router(flashed(fixture("hold", stub="stub-router.bin"))), {}
    log, orig = [], r.wr
    def tx(u, off, size, val, base):
        pc = u.reg_read(UC_ARM_REG_PC)
        if IN_STUB(pc): log.append((base + off, val, r.regs.get(0x10217370, 0)))
        orig(u, off, size, val, base)
    r.wr = tx; r.cold_start(); r.hook(KADDR, lambda: r.stop("kernel"))
    # Leave neighbours' settings and pin 60 in another mode, to see that only pin 60 changes.
    def before():
        r.regs[0x10217370] = 0x76566666; r.regs[0x10217010] = 0x0FF00000; r.regs[0x10217110] = 0x1AA00000; r.sw.clear()
        r.sw.append((r.ticks, 0, r.switch_reset()))
    r.hook(0x41C00000, before)
    assert r.run(LINK, 60) == "kernel"
    w = [(a, v) for a, v, _ in log][:4]
    assert w[:3] == [(0x10217118, 1 << 28), (0x10217014, 1 << 28), (0x10217370, 0x76506666)], [(hex(a), hex(v)) for a, v in w]
    assert w[3][0] == 0x10212000, "watchdog write should come next"
    assert [s[2] for s in r.sw] == ["z", 0], r.sw
    assert r.regs[0x10217010] == 0x1FF00000 and r.regs[0x10217110] == 0x0AA00000, "other pins changed"
    assert sum(0x10217000 <= a < 0x10218000 for a, _, _ in log) == 3
    return "level, direction, mode, then watchdog; pin goes undriven -> low and stays; other pins unchanged"


def t_switch_plain_stub():
    "plain stub (backup image): does not touch any pin"
    r, t, at = power_on(flashed(fixture("nohold", stub="stub.bin"))); assert at == "kernel"
    assert not [g for g in r.gpio_log if IN_STUB(g[0])]; assert r.switch_reset() == (0 if vrouter.A8 else 1)   # the A8's own loader holds it for us
    return "no GPIO write from the stub; switch as the factory stage left it"


def t_switch_warm_recovery():
    "warm restart with GPIO 60 still held low -> recovery page gets a freshly reset switch"
    out = []
    img = fixture("hold", stub="stub-router.bin"); bad = flashed(img); bad[0x25000 + 5000] ^= 1
    for name, f, button in (("reset button", flashed(img), True), ("bad checksum", bad, False)):
        r, t, at = power_on(f, button=button, switch_held=True); assert at == "web recovery", (name, at)
        assert not [g for g in r.gpio_log if IN_STUB(g[0])], "our stub ran"
        assert r.switch_reset() == 1; low, up = pulse(r); assert low >= 10 and up >= 1000, (low, up)
        first = next(s for s in r.sw if s[2] == 1)
        out.append(f"{name}: first released after {first[0] / TICKS_MS:.0f} ms, last pulse {low:.0f} ms low, page served {up:.0f} ms later")
    r, t, at = power_on(stock_flash(), switch_held=True); assert at == "stock OS" and r.switch_reset() == (0 if vrouter.A8 else 1), r.sw
    return "; ".join(out) + "; stock image also starts" + (", with the switch still held, as at a cold start" if vrouter.A8 else " with the switch released")


def t_switch_rescue():
    "stub holds the switch, finds a bad kernel, opens the page itself -> switch is released and reset properly"
    data = bytearray(fixture("hold", stub="stub-router.bin")); ko, kn = a8img.table(data[20:])[a8img.VXIMG]
    data[20 + ko + 5000] ^= 1; mo = a8img.table(data[20:])[a8img.MD5][0]
    data[20 + mo:20 + mo + 16] = a8img.flash_md5(bytes(data[20:]), mo)
    r, t, at = power_on(flashed(data)); assert at == "web recovery", (at, t[-300:])
    ours = [s[2] for s in r.sw if IN_STUB(s[1])]; assert ours == ([1] if vrouter.A8 else [0, 1]), r.sw
    assert r.switch_reset() == 1; low, up = pulse(r); assert low >= 10 and up >= 1000, (low, up)
    return f"stub low then released; then the factory code's own pulse: {low:.0f} ms low, page served {up:.0f} ms later"


TESTS = {k[2:]: v for k, v in list(globals().items()) if k.startswith("t_")}
if __name__ == "__main__":
    bad = 0
    for n in sys.argv[1:] or TESTS:
        t0 = time.time()
        try: msg = "PASS " + TESTS[n]()
        except Exception as e: bad += 1; msg = f"FAIL {type(e).__name__}: {e}"
        print(f"[{n}] {TESTS[n].__doc__}\n    {msg}  ({time.time() - t0:.0f} s)", flush=True)
    sys.exit(bad > 0)
