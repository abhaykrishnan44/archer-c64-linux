#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Find the GPIO_INIT table (board/mediatek/leopard_evb/ARCHER*.c) in a decompressed stock U-Boot.
struct GPIO_INIT { int gpioNum, gpioDir, gpioLevel, isLed, isButton; }"""
import struct, sys
d = open(sys.argv[1], 'rb').read()
best = []
for off in range(0, len(d) - 100, 4):
    n, seen = 0, set()
    while off + 20 * (n + 1) <= len(d):
        g, dr, lv, led, btn = struct.unpack_from('<5i', d, off + 20 * n)
        if not (0 < g <= 78 and dr in (0, 1) and lv in (0, 1) and led in (0, 1) and btn in (0, 1)
                and not (led and btn) and g not in seen):
            break
        seen.add(g); n += 1
    if n >= 5:
        best.append((n, off))
best.sort(reverse=True)
for n, off in best[:1]:
    print(f'table at file offset 0x{off:x}, {n} entries')
    for i in range(n):
        g, dr, lv, led, btn = struct.unpack_from('<5i', d, off + 20 * i)
        print(f'  GPIO{g:<3} {"out" if dr else "in ":3} on-level={lv} {"LED" if led else ""}{"BUTTON" if btn else ""}')
if not best:
    print('no table found')
