#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""The packed diagnostic images on the virtual router of src/boot: the REAL
factory U-Boot of a sibling (C6 v4) starts our file from flash, and its own web
server answers TCP/HTTP frames that go through a small model of the Ethernet DMA.
Not hardware. usage (container): emu.py page|state|linux FILE.bin"""
import ctypes, re, struct, sys
sys.path[:0] = ['/w/src/boot/tests/emu', '/w/src/boot/tools']
import test_chain as t, vrouter
from vrouter import LINK, Router
FE = 0x1B100000
KEEP = 0x41A00000
DEBUG = 0


class R(Router):
    """+ register model of switch/power, Ethernet DMA, optional kept RAM."""
    def __init__(self, flash, ram=None, nonrst2=0, model=True):
        self.m = None
        if model:
            self.m = ctypes.CDLL('/w/build/regmodel/libmodel.so'); self.m.a8_read.restype = ctypes.c_uint32; self.m.a8_init(); self.m.a8_write(0x100062e0, 0xd, 0xffffffff)     # ETHSYS on, as the factory stage leaves it
            self.cb = ctypes.CFUNCTYPE(None, ctypes.c_char_p)(lambda s: None); self.m.a8_set_log(self.cb)
        self.inq, self.outq, self.txi, self.rxi, self.end = [], [], 0, 0, None
        super().__init__(flash, nonrst2=nonrst2)
        if ram: self.u.mem_write(KEEP, ram)

    def stub(self): return self.m and 0x41C00000 <= self.u.reg_read(vrouter.UC_ARM_REG_PC) < 0x41C04000

    def rd(self, u, off, size, base):
        a = base + off
        if 0x10004000 <= a < 0x10005000: self.pump()
        if a in (0x1000660C, 0x10006610): return 1 << 24
        if self.stub() and a == 0x1B110004: return self.m.a8_read(a)    # only our stub sees a switch; the factory code runs as in vrouter
        return super().rd(u, off, size, base)

    def wr(self, u, off, size, val, base):
        a = base + off
        if a == FE + 0x808: self.tx(val)
        if a == FE + 0x900: self.rxi = 0
        if a == 0x10212008: self.fed = self.ticks
        super().wr(u, off, size, val, base)
        if size == 4 and self.stub() and (a == 0x1B110004 or 0x10217000 <= a < 0x10217400): self.m.a8_write(a, val, 0xffffffff)
        if self.uart.endswith(b"start infinite loop! --debug by HouXB\r\n") and not self.end: self.end = 'web'; self.stop('web')
        if self.uart.endswith(b"MT7626> "): self.end = 'console'; self.stop('console')

    def tx(self, idx):
        base = self.regs.get(FE + 0x800, 0)
        while self.txi != idx:
            d = base + 16 * self.txi; p, i2 = struct.unpack('<2I', self.u.mem_read(d, 8))
            self.outq.append(bytes(self.u.mem_read(p, i2 >> 16 & 0x3fff)))
            self.u.mem_write(d + 4, struct.pack('<I', i2 | 1 << 31)); self.txi = (self.txi + 1) % 8
        self.regs[FE + 0x80C] = self.txi

    def pump(self):
        base = self.regs.get(FE + 0x900, 0); n = self.regs.get(FE + 0x904, 0)
        if not self.inq or not base or not n: return
        d = base + 16 * self.rxi; p, i2 = struct.unpack('<2I', self.u.mem_read(d, 8))
        if i2 >> 31: return
        f = self.inq.pop(0); self.u.mem_write(p, f)
        self.u.mem_write(d + 4, struct.pack('<I', 1 << 31 | len(f) << 16)); self.rxi = (self.rxi + 1) % n


def boot(flash, seconds=100, **k):
    r = R(flash, **k)
    def kernel(): r.end = 'kernel'; r.stop('kernel')
    r.hook(t.KADDR, kernel)
    why = r.run(LINK, seconds, until=0x40205000)
    return r, r.text(), r.end or ('stock' if why is None else why)


def csum(b):
    if len(b) & 1: b += b'\0'
    s = sum(struct.unpack('>%dH' % (len(b) // 2), b))
    while s >> 16: s = (s & 0xffff) + (s >> 16)
    return ~s & 0xffff


class Http:
    ME, MYIP, IP = bytes.fromhex('020000000002'), bytes([192, 168, 0, 100]), bytes([192, 168, 0, 1])
    port = 40000

    def __init__(self, r): self.r = r
    def step(self, want=1, seconds=20):
        """run the router until it has sent something"""
        r = self.r
        left = 3000
        while not r.outq and left:                                         # exact instruction counts keep the CPU state clean
            r.u.emu_start(r.reg(15), 0x50000000, count=20000); left -= 1
        out = r.outq[:]; r.outq.clear(); return out
    def arp(self):
        self.r.inq.append(b'\xff' * 6 + self.ME + b'\x08\x06' + struct.pack('>HHBBH', 1, 0x800, 6, 4, 1) + self.ME + self.MYIP + b'\0' * 6 + self.IP + b'\0' * 18)
        for f in self.step():
            if f[12:14] == b'\x08\x06': self.mac = f[6:12]; return self.mac.hex(':')
    def seg(self, flags, seq, ack, data=b''):
        opt = b'\x02\x04\x05\xb4' if flags & 2 else b''
        h = struct.pack('>HHIIBBHHH', self.port, 80, seq & 0xffffffff, ack & 0xffffffff, (20 + len(opt)) // 4 << 4, flags, 60000, 0, 0) + opt + data
        c = csum(self.MYIP + self.IP + struct.pack('>HH', 6, len(h)) + h); h = h[:16] + struct.pack('>H', c) + h[18:]
        ip = struct.pack('>BBHHHBBH', 0x45, 0, 20 + len(h), 1, 0, 64, 6, 0) + self.MYIP + self.IP
        ip = ip[:10] + struct.pack('>H', csum(ip)) + ip[12:]
        self.r.inq.append((self.mac + self.ME + b'\x08\x00' + ip + h).ljust(60, b'\0'))
    def get(self, path):
        self.port += 1; seq = 1000; got = b''
        self.seg(2, seq, 0); ack = None
        while ack is None:
            for f in self.step():
                if f[12:14] == b'\x08\x00' and f[23] == 6 and f[47] & 0x12 == 0x12: ack = struct.unpack('>I', f[38:42])[0] + 1
        seq += 1; q = b'GET ' + path.encode() + b' HTTP/1.1\r\nHost: 192.168.0.1\r\n\r\n'
        self.seg(0x10, seq, ack); self.seg(0x18, seq, ack, q); seq += len(q); self.segs = 0
        while True:
            for f in self.step():
                if f[12:14] != b'\x08\x00' or f[23] != 6 or struct.unpack('>H', f[36:38])[0] != self.port: continue
                n, = struct.unpack('>H', f[16:18]); off = (f[46] >> 4) * 4; d = f[34 + off:14 + n]; s, = struct.unpack('>I', f[38:42])
                if DEBUG: print('   <', hex(f[47]), s, len(d), d[:60])
                if s == ack & 0xffffffff: got += d; ack += len(d); self.segs += bool(d)
                if f[47] & 5: self.seg(0x11, seq, ack + 1); self.step(); return got
                if d: self.seg(0x10, seq, ack)


def flash_with(img):
    f = t.stock_flash(); f[0x25000:0x25000 + len(img) - 20] = img[20:]; return f


def names(r):
    """the page list, read from RAM in list order"""
    ram = bytes(r.u.mem_read(0x40000000, 0x2000000)); out = []
    return [m for m in (b'/log.txt', b'/unit.bin', b'/boot.bin', b'/flash.bin') if ram.find(m + b'\0', 0x700000, 0x710000) >= 0]


def fetch_all(r, flash, big):
    h = Http(r); print('  router MAC answered by ARP:', h.arp())
    for p, want in (('/unit.bin', flash[0x3fe000:]), ('/boot.bin', flash[:0x25000])) + ((('/flash.bin', bytes(flash)),) if big else ()):
        head, _, body = h.get(p).partition(b'\r\n\r\n')
        assert body == bytes(want), (p, len(body), len(want)); assert b'Content-Length: %d' % len(want) in head
        print(f'  GET {p}: {len(body)} bytes, identical, {h.segs} segments')
    b = h.get('/'); assert b'<form' in b.lower() or b'<html' in b.lower(), b[:300]; print('  GET /: the factory upload page,', len(b), 'bytes')
    b = h.get('/nothing'); print('  GET /nothing:', b.split(b'\r\n')[0].decode())
    log = h.get('/log.txt').partition(b'\r\n\r\n')[2].decode(errors='replace'); print('  GET /log.txt:', len(log), 'bytes')
    return log


def main():
    what, name = sys.argv[1:3]
    flash = flash_with(open(name, 'rb').read()); first = 'linux-first' in name
    if what in ('page', 'state'):
        ram, nr = None, 0
        if first:                                            # get past the Linux run
            r, txt, end = boot(flash); assert end == 'kernel', (end, txt[-800:])
            ram, nr = bytearray(r.u.mem_read(KEEP, 0x100000)), r.regs[0x10212024]
            ram[0x10000:0x10000 + 31] = b'[    0.000000] TEST KERNEL TEXT'
        r, txt, end = boot(flash, ram=bytes(ram) if ram else None, nonrst2=nr)
        assert end == 'web', (end, txt[-1500:]); assert not r.flash_ops, r.flash_ops; assert not r.invalid, r.invalid
        print('PASS page mode reached without the button; flash operations: 0; watchdog mode %#x' % r.regs[0x10212000])
        log = fetch_all(r, flash, what == 'page'); assert not r.flash_ops
        if first: assert 'TEST KERNEL TEXT' in log
        print(log if what == 'state' else log[:200])
    if what == 'linux':
        ram, nr = None, 0
        seq = []
        for i in range(5):
            r, txt, end = boot(flash, ram=ram, nonrst2=nr); seq.append(end)
            nr, ram = r.regs[0x10212024], bytes(r.u.mem_read(KEEP, 0x100000))
            if end == 'kernel': kern = r, txt
        print('restarts with marker kept:', seq); assert seq == (['kernel', 'web'] * 3 if first else ['web', 'kernel'] * 3)[:5]
        for lost, a in (('register', dict(ram=ram, nonrst2=0)), ('RAM', dict(ram=None, nonrst2=nr)), ('both', {})):
            print('marker lost in', lost + ':', boot(flash, **a)[2])
        r, txt = kern
        print('watchdog when Linux starts: mode %#x length %#x' % (r.regs[0x10212000], r.regs[0x10212004]))
        img = open(name, 'rb').read(); t.check_cpu(r, img); print('CPU state and kernel copy at entry: ok')
        print('switch reset pin (seconds):', [(round(x[0] / vrouter_ms / 1000, 1), x[2]) for x in r.sw] if (vrouter_ms := 10400) else 0)
        print(txt[txt.index('== test of Linux'):])


if __name__ == '__main__': main()
