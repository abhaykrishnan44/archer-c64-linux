#!/usr/bin/env python3
# SPDX-License-Identifier: ISC
"""Run more of the vendor's own command builders, for the parts the C80 port
never used: band 1 (5 GHz), DBDC, SKU power limit switch, register mapper.

stock-extra.py RESEARCH_DIR OUT.json
RESEARCH_DIR is a copy of the C80 port's research folder with its stock trace
scripts laid out as docs/wifi.md describes. The vendor binary stays local.
"""
import json, pathlib, re, struct, sys

R = pathlib.Path(sys.argv[1])
p = R / 'wifi-bringup/radio-init/trace-stock-radio.py'
n = {'__file__': str(p), '__name__': 'library'}
exec(compile(p.read_text().split('\ncases=[];packets=[]')[0], str(p), 'exec'), n)
A, H, MSG, SKB, DATA, STACK = (n[x] for x in ('A', 'H', 'MSG', 'SKB', 'DATA', 'STACK'))

def packet(m, name):
    c = m.calls[0]
    attrs = bytes(m.cpu.mem_read(MSG, 24))
    m.cpu.mem_write(MSG + 22, b'\x05')
    m.invoke(0x4026249c, MSG, SKB)
    b = bytes(m.cpu.mem_read(m.get(SKB + 12), m.get(SKB + 8)))
    return dict(name=name, packet_hex=b.hex(), attributes_hex=attrs.hex())

def model():
    m = n['RadioModel']()
    m.cpu.mem_write(A + 0x1e2324, b'\x64')
    m.put(H + 0x810 + 0x14, 0x101ff)    # capability word that mt7626_init() stores
    return m

def channel(cfg, entry=0x40310114):
    m = model()
    r = n['invoke_cfg'](m, entry, cfg)
    assert r == 0, r
    return packet(m, 'x')

base = bytearray(n['cfg'](channel=6))
ref = bytes.fromhex(channel(bytes(base))['packet_hex'])[64:]
print('channel command, which input byte reaches which body byte:')
for i in range(16):
    c = bytearray(base)
    c[i] ^= 2
    try:
        b = bytes.fromhex(channel(bytes(c))['packet_hex'])[64:]
    except Exception as e:
        print(f'  in[{i}] refused {e!r}')
        continue
    print(f'  in[{i}]', [(j, ref[j], b[j]) for j in range(len(ref)) if ref[j] != b[j]])
out = []
if len(sys.argv) > 2:
    # control 36, centre 42, 80 MHz, 3 streams, band 1
    cfg = bytes([36, 0, 42, 2, 3, 3, 0, 1, 1, 0, 0, 0]) + bytes(4)
    for name, entry in (('channel36-80-band1', 0x40310114), ('path36-80-band1', 0x403103d0)):
        x = channel(cfg, entry); x['name'] = name; out.append(x)
    for band in (0, 1):
        m = model(); m.invoke(0x4031479c, A, band, 1); out.append(packet(m, f'mac-on-band{band}'))
        for en in (0, 1):
            m = model(); m.invoke(0x40315298, A, en, band); out.append(packet(m, f'sku-{en}-band{band}'))
    m = model()
    entries = [(1, 0, 0), (1, 1, 1), (4, 3, 1)]
    b = bytearray(0x140)
    b[0] = 1; struct.pack_into('<I', b, 4, len(entries))
    for i, e in enumerate(entries):
        b[8 + 3 * i:11 + 3 * i] = bytes(e)
    m.cpu.mem_write(DATA + 0x800, bytes(b))
    m.invoke(0x40314448, A, DATA + 0x800)
    out.append(dict(packet(m, 'dbdc'), entries=entries))
    # register mapper: vendor function against our table
    src = (pathlib.Path(__file__).resolve().parents[3] / 'build/wifi-a8/linux/drivers/net/wireless/mediatek/mt76/mt7615/mt7626_map.h').read_text()
    win = [tuple(int(v, 16) for v in w) for w in re.findall(r'\{ (0x[0-9a-f]+), (0x[0-9a-f]+), (0x[0-9a-f]+) \}', src)]
    def ours(a):
        if a < 0x100000: return a
        for g, h, s in win:
            if g <= a < g + s: return a - g + h
        return None
    bad = checked = 0
    probe = sorted({a for g, h, s in win for a in (g, g + 4, g + s - 5 & ~3, g + s - 1 & ~3, g + s, g + s + 0x100)} | {0x2000, 0x3fffc, 0x82090000, 0x10000220})
    for a in probe:
        m = model(); m.put(DATA, a); m.invoke(0x4031bb30, A, DATA)
        v = m.get(DATA)
        v = v if (v != a or a < 0x100000) else None     # vendor leaves unknown ones alone
        checked += 1
        if v != ours(a):
            bad += 1; print(f'  mapper {a:08x}: vendor {v if v is None else hex(v)} ours {ours(a) if ours(a) is None else hex(ours(a))}')
    print(f'mapper: {len(win)} windows, {checked} addresses run through the vendor function, {bad} differ')
    json.dump(dict(packets=out, windows=win), open(sys.argv[2], 'w'), indent=1)
    for x in out:
        print(x['name'], x['packet_hex'][64:88], x['packet_hex'][128:128 + 170], 'attr', x['attributes_hex'])
