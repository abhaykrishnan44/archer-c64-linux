#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""List call sites in a raw ARM image where r0/r1 are small constants, grouped by callee.
Used to read the board GPIO numbers out of TP-Link's stock U-Boot."""
import sys, collections, struct
from capstone import *
from capstone.arm import *
d = open(sys.argv[1], 'rb').read()
code = d[:int(sys.argv[2], 0)] if len(sys.argv) > 2 else d
want = {21, 53, 54, 55, 56, 57, 58, 59, 60, 61, 11, 12, 13, 14, 15, 16, 17, 18, 22, 23, 24}
calls = collections.defaultdict(list)
regs = {}
for off in range(0, len(code) & ~3, 4):
    w = struct.unpack_from('<I', code, off)[0]
    if (w & 0xfff00000) == 0xe3a00000:            # mov rd,#imm
        rd = (w >> 12) & 15; imm = w & 0xff; rot = ((w >> 8) & 15) * 2
        regs[rd] = ((imm >> rot) | (imm << (32 - rot))) & 0xffffffff if rot else imm
    elif (w & 0x0f000000) == 0x0b000000:          # bl
        t = w & 0xffffff
        t = t - (1 << 24) if t & 0x800000 else t
        calls[off + 8 + t * 4].append((off, regs.get(0), regs.get(1), w >> 28))
        for r in (0, 1, 2, 3): regs.pop(r, None)
    elif (w & 0x0fffffff) in (0x012fff1e,) or (w & 0x0e108000) == 0x08108000:
        regs = {}
    else:
        rd = (w >> 12) & 15
        if (w >> 26) & 3 in (0, 1) : regs.pop(rd, None)
rank = []
for tgt, c in calls.items():
    g = {r0 for _, r0, _, _ in c if r0 in want}
    if len(g) >= 3: rank.append((len(g), tgt))
for n, tgt in sorted(rank, reverse=True)[:6]:
    print(f'callee 0x{tgt:x}: {n} distinct gpio-like r0')
    for off, r0, r1, cond in calls[tgt]:
        print(f'   at 0x{off:x} r0={r0} r1={r1}')
