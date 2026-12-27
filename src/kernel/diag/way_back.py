#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Page-first image on the virtual router: install with the button; then, from its own
page WITHOUT the button, load TP-Link's official file. usage: way_back.py FILE.bin"""
import sys
f = sys.argv[1]; sys.argv = ['x', 'none', f]; sys.path.insert(0, '/w/src/kernel/diag')
import emu; t = emu.t
data = open(f, 'rb').read(); before = t.stock_flash()
r, txt, at = t.power_on(before, button=True); assert at == 'web recovery'
res, txt = t.upload(r, data); after = bytes(r.flash[:0x400000])
assert res == 'written' and not t.outside(before, after) and after[0x25000:0x25000 + len(data) - 20] == data[20:]
print('PASS installed through recovery; only firmware/config sectors changed', flush=True)
r, txt, at = t.power_on(after); assert at == 'web recovery' and 'Forced' not in txt and 'pages added' in txt and not r.flash_ops
res, txt = t.upload(r, t.STOCK); assert res == 'written', (res, txt)
r, txt, at = t.power_on(r.flash[:0x400000]); assert at == 'stock OS', at
print('PASS from our page, no button: official file written, stock OS starts')
