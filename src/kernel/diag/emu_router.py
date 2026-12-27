#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""A finished router image (stub built with ROUTER) on the virtual router. BOOT=a8 uses the factory loader from your own backup.
usage (container): emu_router.py CASE FILE.bin   CASE = start | crash | again | restart | damaged | recover"""
import struct, sys
import emu
from emu import *
from unicorn.arm_const import *
KLOG = 0x4000
what, name = sys.argv[1:3]; img = open(name, 'rb').read(); flash = flash_with(img)
who = 'the A8\'s own factory loader' if vrouter.A8 else 'the C6 v4 loader'
state = lambda r: r.regs[0x10212024] >> 16 & 15
def keep(r, text=b''):
    m = bytearray(r.u.mem_read(KEEP, 0x20000)); m[KLOG:KLOG + len(text)] = text; return m
def linux(why, want=2, **k):
    r, txt, end = boot(flash, **k); assert end == 'kernel', (why, end, txt[-600:]); assert not r.flash_ops and not r.invalid, r.invalid
    t.check_cpu(r, img); assert r.switch_reset() == 0, 'switch not in reset when Linux starts'; assert state(r) == want, (why, state(r))
    m, l = r.regs[0x10212000], r.regs[0x10212004]; assert m & 0x4d == 5 and l == (31 * 64) << 5 | 8, (hex(m), hex(l)); return r
def page(why, **k):
    r, txt, end = boot(flash, **k); assert end == 'web', (why, end, txt[-600:]); assert not r.flash_ops and not r.invalid; assert state(r) == 0
    assert not r.regs[0x10212000] & 1, 'watchdog still on under the page'; assert r.switch_reset() == 1; return r
if what == 'start':
    r = linux('cold start'); up = [s for s in r.sw if s[2] == 1]
    print('PASS cold start on', who, '-> our kernel, CPU state and copies right, watchdog 31 s, flash untouched'); print('     switch reset pin (ms, level):', [(round(a / 10400), l) for a, _, l in r.sw], '- released before Linux:', 'never' if not up else 'YES')
    if vrouter.A8: assert not up
if what == 'crash':
    r = linux('cold start'); nr = r.regs[0x10212024] | 0x123; k = keep(r, b'[    9.876543] Kernel panic - not syncing: TEST')
    p = page('after a crash', ram=bytes(k), nonrst2=nr); print('PASS after a crash: the page, without the button, on', who)
    log = fetch_all(p, flash, False); assert 'Kernel panic - not syncing: TEST' in log and 'state' not in log.split('Kernel panic')[0][-20:]; print('PASS the page shows the crash text')
    linux('after the page', ram=bytes(keep(p)), nonrst2=p.regs[0x10212024]); print('PASS the start after the page is Linux again')
if what == 'again':
    def after(r, s, text=b'[    9.876543] Kernel panic - not syncing: TEST'): # state s in both places, as a8_ramlog.c leaves it, and a crash
        k = keep(r, text); k[4:12] = struct.pack('<II', s, ~s & 0xffffffff); return dict(ram=bytes(k), nonrst2=0xa8d00000 | s << 16 | 0x123)
    r = linux('cold start')
    for n, s in enumerate((8, 6, 5)):	# 8 = proven, 4 + n = tries left
        r = linux(f'crash {n + 1}', want=6 - n, **after(r, s)); assert r.regs[0x10212024] & 0xffff == 0x123, 'end of the old text lost'
        assert b'Kernel panic - not syncing: TEST' in bytes(r.u.mem_read(KEEP + KLOG, 64))
        print(f'PASS proven firmware, crash {n + 1} in a row -> Linux again, crash text kept, {2 - n} tries left')
    for name, text in (('short', b'x' * 5000 + b'the end'), ('full', b'o' * 0x1bff0)):	# a hang: the watchdog clears the register, only the copy in RAM is left
        if name == 'full': text = text[:60000] + b'the end\n<<<< newest\n\n' + text[60022:]
        q = after(r, 8, text); q['nonrst2'] = 0; e = text.index(b'the end') + 7
        h = linux(f'hang, {name} log', want=6, **q); n = (h.regs[0x10212024] & 0xffff) * 16; assert 0 <= e + (name == 'full') - n < 16, (n, e)
        assert bytes(h.u.mem_read(KEEP + KLOG, len(text))) == text; print(f'PASS hang, register empty, {name} log: end of the text found at {n}')
    page('crash 4', **after(r, 4)); print('PASS crash 4 in a row -> the page')
    r = linux('cold start'); linux('proven again', want=6, **after(r, 8)); print('PASS proven in between -> all tries are back')
    page('asked for', **after(r, 2)); print('PASS page asked for on proven firmware -> the page')
if what == 'restart':
    r = linux('cold start'); k = keep(r, b'old text'); k[:4] = bytes(4)
    linux('restart on purpose', ram=bytes(k), nonrst2=0xa8d00000 | 0x55); print('PASS restart on purpose (marker cleared as a8_ramlog.c does it) -> Linux')
    k = keep(r); page('only the register was lost', ram=bytes(k), nonrst2=0); print('PASS crash, reset unit lost its register -> still the page (marker in RAM)')
    page('only RAM was lost', ram=None, nonrst2=r.regs[0x10212024]); print('PASS crash, RAM lost -> still the page (marker in the register)')
    linux('power was off', ram=None, nonrst2=0); print('PASS power was off -> Linux')
if what == 'damaged':
    ko, kn = t.a8img.table(img[20:])[t.a8img.VXIMG]; mo = t.a8img.table(img[20:])[t.a8img.MD5][0]
    d = bytearray(img[20:]); d[ko + 5000] ^= 1; d[mo:mo + 16] = t.a8img.flash_md5(bytes(d), mo); flash[0x25000:0x25000 + len(d)] = d
    r = page('damaged kernel'); print('PASS damaged kernel copy -> the page at once')
if what == 'recover':
    t.fixture = lambda *a, **k: img
    for f in (t.t_install_and_boot, t.t_way_back): print('PASS', f.__doc__, '\n    ', f(), flush=True)
