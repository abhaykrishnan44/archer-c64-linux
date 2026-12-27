#!/usr/bin/env python3
# SPDX-License-Identifier: ISC
"""Compare what our driver sends with what the vendor code builds.

compare.py TRACE EVIDENCE_DIR STOCK_EXTRA_JSON [-e]   (-e: run used the EEPROM of the vendor trace)
compare.py TRACE EVIDENCE_DIR -l                      (list our commands)
TRACE     simout/<run>/trace.bin, written by the radio stand-in
EVIDENCE  directory with the stock-*-traces.json files, which hold the frames
          the vendor's own ARM code built under unicorn (see docs/wifi.md)
Every differing byte is listed. Differences are only accepted when they are in
the table EXPECTED below, with the reason.
"""
import json, pathlib, struct, sys

EXPECTED = {
    # offset in frame: reason
    39: 'sequence number',
}

def records(path):
    b = pathlib.Path(path).read_bytes()
    o = 0
    while o + 16 <= len(b):
        t, a, c, n = struct.unpack_from('<4I', b, o)
        yield t, a, c, b[o + 16:o + 16 + n]
        o += 16 + (n + 3 & ~3)

def diff(ours, theirs):
    n = max(len(ours), len(theirs))
    a, b = ours.ljust(n, b'\0'), theirs.ljust(n, b'\0')
    return [(i, b[i], a[i]) for i in range(n) if a[i] != b[i]]

def names(cid, ext):
    return f'cmd {cid:02x}' + (f'/{ext:02x}' if cid == 0xed else '')

if __name__ == '__main__':
    recs = list(records(sys.argv[1]))
    ev = pathlib.Path(sys.argv[2])
    stock = {}
    for f in sorted(ev.glob('stock-*-traces.json')):
        j = json.loads(f.read_text())
        p = j.get('packets')
        if isinstance(p, list):
            for x in p:
                if 'packet_hex' in x:
                    # an older trace has another 'beacon-on'; the port sends the offload one
                    if f.name == 'stock-beacon-traces.json' and x.get('name', '').startswith('beacon-'):
                        continue
                    stock[x.get('name') or f"{f.stem}-{x.get('sequence')}"] = bytes.fromhex(x['packet_hex'])
    mcu = [(a, d) for t, a, c, d in recs if t == 1 and a in (3, 15)]
    if '-l' in sys.argv:
        for a, d in mcu:
            print(f'ring {a:2} len {len(d):4} {names(d[36], d[41])} set {d[38]} ack {d[43]} body {d[64:64+56].hex()}')
        sys.exit()
    failed = 0
    def check(label, ours, name, allow=()):
        global failed
        d = [x for x in diff(ours, stock[name]) if x[0] not in EXPECTED]
        bad = [x for x in d if x[0] not in dict(allow)]
        last = None
        for off, want, got in d:
            why = dict(allow).get(off, 'UNEXPLAINED')
            if why != last or why == 'UNEXPLAINED':
                n = sum(dict(allow).get(o, 'UNEXPLAINED') == why for o, *_ in d)
                print(f'     +{off}: vendor {want:02x} ours {got:02x} ({why}; {n} byte{"s" * (n > 1)})')
            last = why
        failed += bool(bad)
        print('PASS' if not bad else 'FAIL', label, 'vs', name, f'{len(ours)} bytes,', 'identical' if not d else f'{len(d)} differ')
    # ---- firmware download: every frame in order
    end = next(i for i, (a, d) in enumerate(mcu) if d[36] == 2) + 1
    want = ['get', 'patch-address', 'scatter960', 'scatter848', 'patch-finish', 'release']
    want += [x['name'] for x in json.loads((ev / 'stock-main-traces.json').read_text())['packets']]
    print(f'download: we send {end} frames, vendor {len(want)}')
    failed += end != len(want)
    for (a, d), name in zip(mcu[:end], want):
        check(f'ring {a}', d, name)
        if (d[36] == 0xee) != (a == 3):
            print('FAIL wrong ring'); failed += 1
    # ---- commands after start-up
    extra = {x['name']: bytes.fromhex(x['packet_hex'])
             for x in json.loads((pathlib.Path(sys.argv[3])).read_text())['packets']}
    stock.update(extra)
    late = [d for a, d in mcu[end:] if a == 15]
    def first(ext, f=lambda b: True):
        return next(d for d in late if d[36] == 0xed and d[41] == ext and f(d[64:]))
    FLAG = {38: 'set/query flag, ignored by the firmware according to mt76'}
    def power(d):
        """per-rate limits: never above what the vendor sends"""
        global failed
        top = max(d[84:133])
        ok = top <= 0x3f
        failed += not ok
        print('PASS' if ok else 'FAIL', f'     highest power limit {top:02x}, vendor 3f')
        return {**{i: 'lower power limit' for i in range(84, 133) if d[i] < 0x3f}}
    check('device info', first(0x2a), 'devinfo-0-0-1-1-seq14', FLAG)
    check('MAC enable', first(0x46), 'mac-on')
    check('MAC enable 5 GHz', first(0x46, lambda b: b[1] == 1), 'mac-on-band1')
    d = first(0x08, lambda b: b[0] == 6)
    check('channel 6', d, 'channel6', {67: '3 streams, trace used 1', 68: '3 streams, trace used 1', **power(d)})
    d = first(0x08, lambda b: b[0] == 36 and b[2] == 2)
    check('channel 36, 80 MHz', d, 'channel36-80-band1',
          {74: 'channel_band: what the vendor passes is unknown, mt76 sends 0', **power(d)})
    REPLY = {43: 'we allow a reply, the vendor asks for none'}
    for band in (0, 1):
        check(f'power limit switch, band {band}', first(0x58, lambda b: b[1] == 1 and b[2] == band),
              f'sku-1-band{band}', REPLY)
    check('BSS info', first(0x26), 'bss-period-on', {**FLAG, 107: 'DTIM 2, trace used 1',
          108: 'broadcast station entry 127', 109: 'cipher: open network', 110: 'PHY mode, as mt76 sends for this family'})
    ours, vend = first(0x49), stock['beacon-on']
    head = {72: 'length', 74: 'TIM position', 76: 'length', **{i: 'beacon content' for i in range(108 + 24, 592)}}
    check('beacon template', ours, 'beacon-on', head)
    if '-e' in sys.argv:
        check('calibration upload', first(0x21), 'nvm-set-seq12')
    d = first(0x45)
    n = d[65]
    ok = d[64] == 1 and len(d) == len(stock['dbdc']) and not any(d[68 + 4 * n:]) and all(d[68 + 4 * i + 3] == 0 for i in range(n))
    failed += not ok
    print('PASS' if ok else 'FAIL', f'dual-band command: same length and entry layout as the vendor, {n} entries (contents are ours)')
    print('RESULT', 'all explained' if not failed else f'{failed} frame(s) with unexplained differences')
    sys.exit(bool(failed))
