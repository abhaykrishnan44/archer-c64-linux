#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Unpack the two programs inside TP-Link's own Archer A8 V1 (US) download, build 240812.
usage: unpack-stock.py stock.zip OUTDIR
Writes OUTDIR/fw.bin (the file inside the zip), OUTDIR/ex/00000d4.bin (its second-stage U-Boot) and
OUTDIR/ex/000fdd8.bin (its operating system). The diagnostic image takes the order of the Ethernet
start-up from the first; some tests run code of both. They belong to TP-Link: do not pass them on."""
import hashlib, io, lzma, os, sys, zipfile
SHA = '7ebd660d6f55a5e812d558caafabf0e2d5b85c67c1d8b68d0100aacdb7aa0ff3'
z = zipfile.ZipFile(sys.argv[1]); out = sys.argv[2]
for n in z.infolist():
    if n.filename.lower().endswith('.bin') and n.file_size < 16 << 20:
        b = z.read(n)
        if hashlib.sha256(b).hexdigest() == SHA: break
else: sys.exit('this zip does not hold the US build 240812 (1.13.15) for the Archer A8 V1')
os.makedirs(out + '/ex', exist_ok=True); open(out + '/fw.bin', 'wb').write(b)
for off in (0xd4, 0xfdd8):
    d = lzma.LZMADecompressor(format=lzma.FORMAT_ALONE).decompress(b[off:]); open(f'{out}/ex/{off:07x}.bin', 'wb').write(d); print(f'{off:07x}.bin {len(d)} bytes')
