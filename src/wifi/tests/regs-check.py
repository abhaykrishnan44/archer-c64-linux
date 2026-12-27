#!/usr/bin/env python3
# SPDX-License-Identifier: ISC
"""Which radio registers does our driver touch that the vendor code never names?

regs-check.py TRACE DISASSEMBLY
TRACE is a trace.bin of the radio stand-in; DISASSEMBLY the annotated listing
of the vendor binary. A register the vendor names is not proof that we use it
correctly. One it never names is a reason to look twice.
"""
import re, struct, sys, importlib.util, pathlib
sp = importlib.util.spec_from_file_location('c', pathlib.Path(__file__).with_name('compare.py'))
c = importlib.util.module_from_spec(sp); sp.loader.exec_module(c)
touched = next(d for t, a, b, d in c.records(sys.argv[1]) if t == 7)
t = struct.unpack(f'<{len(touched) // 4}I', touched)
named = set()
WIN = [(0x82060000, 0x8000), (0x82068000, 0xc000), (0x8206c000, 0xe000), (0x82070000, 0x10000), (0x82080000, 0x40000),
       (0x820f0000, 0x20000), (0x820e0000, 0x30000), (0x81020000, 0xc0000), (0x80000000, 0x2000), (0x50000000, 0x4000), (0x5000a000, 0x6000)]
last = {}
for line in open(sys.argv[2]):
    vals = [int(v, 16) for v in re.findall(r'(?:=|#)0x([0-9a-f]+)\b', line)]
    m = re.match(r'\S+ (movw|movt) (\w+), #(?:0x)?([0-9a-f]+)', line)
    if m and m[1] == 'movw': last[m[2]] = int(m[3], 16)
    if m and m[1] == 'movt' and m[2] in last: vals.append(int(m[3], 16) << 16 | last[m[2]])
    m = re.match(r'\S+ add (\w+), \1, #0x([0-9a-f]+)', line)
    for v in vals:
        if v < 0x100000: named.add(v)
        for g, h in WIN:
            if g <= v < g + 0x10000: named.add(v - g + h)
wr = [i * 4 for i, v in enumerate(t) if v & 2]; rd = [i * 4 for i, v in enumerate(t) if v and not v & 2]
def block(l):
    out, n = [], 0
    for a in l:
        out.append(f'{a:05x}')
    return ' '.join(out)
wt = lambda a: 0x30000 <= a < 0x40000
print(f'written {len(wr)}, of these in the station table {sum(map(wt, wr))}; read only {len(rd)}')
print('written, not named by the vendor:', block(a for a in wr if a not in named and not wt(a)))
print('read, not named by the vendor:   ', block(a for a in rd if a not in named and not wt(a)))
