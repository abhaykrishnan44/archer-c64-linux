#!/usr/bin/env python3
# SPDX-License-Identifier: ISC
"""Extract the MT7626 radio firmware from your own TP-Link download.

usage: extract-wifi-blobs.py <stock.zip | stock.bin> <output-dir>

Input is the untouched download for Archer A8 v1.x or Archer C80 v1 (zip or the
.bin inside it).  Nothing is downloaded and nothing is executed.  The blobs are
TP-Link/MediaTek property: keep them on your own machine and in your own image,
do not commit or redistribute them.

Written from observation of the image, stdlib only.  Container ("MINIFS"):
  0x00 magic "MINIFS" padded to 16   0x10 be32 version (3)
  0x14 be32 file count               0x18 be32 unknown
  0x1c be32 size of the name table   0x20 name table (NUL separated)
  then file count * 5 be32 {dir name offset, file name offset, chunk, offset, size}
  then a table of 3 be32 per chunk {offset, compressed size, raw size}
  then the LZMA ("alone" format) chunks, offsets relative to the first one.
"""
import hashlib
import io
import json
import lzma
import pathlib
import struct
import sys
import zipfile

# Names used by the driver -> path in the stock file system, size, sha256.
# These are the exact files the Archer C80 port ran on real hardware.
WANTED = {
    "mt7626_mcu_emi.bin": ("fw/mtk/test_mcu.bin", 72096,
        "2ce6788836de35335d5f9cbb6fb86cc8676b788020141b414a25539a18aa429e"),
    "mt7626_wifi_emi.bin": ("fw/mtk/test_wifi.bin", 169240,
        "b1dd35a7c544c162181222bf7770cba3cd225a406eba002181f72b1462b03141"),
    "mt7626_iemi.bin": ("fw/mtk/WIFI_RAM_CODE_iemi.bin", 395008,
        "ecd3e7f678118016c5ca75aa767629fa98314d4602e40e88b7b9a7b79e75500d"),
    "mt7626_demi.bin": ("fw/mtk/WIFI_RAM_CODE_demi.bin", 119036,
        "3845b7b77ce1fe4b3e0f1bb821c29a27c734e45b05ed902286aa52cce888fa34"),
    "mt7626_rom_patch.bin": ("fw/mtk/mt7626_patch_e1_hdr.bin", 1838,
        "5268595cb91a4d9d8c0ce420409b60e125f192401a90119f4357c7231a6fa0b8"),
    "mt7626_n9.bin": ("fw/mtk/WIFI_RAM_CODE_7626.bin", 25808,
        "76a9a4fb62be68725fba016d0814911255cf62b819d41760198dc7e3911322b5"),
}
MAX_IMAGE = 16 << 20


def die(msg):
    sys.exit(f"extract-wifi-blobs: {msg}")


def load(path):
    if path.stat().st_size > MAX_IMAGE:
        die("input is far larger than any Archer A8 image")
    data = path.read_bytes()
    if data[:4] != b"PK\x03\x04":
        return data
    with zipfile.ZipFile(io.BytesIO(data)) as z:
        bins = [i for i in z.infolist() if i.filename.lower().endswith(".bin")]
        if len(bins) != 1:
            die(f"expected exactly one .bin in the zip, found {len(bins)}")
        if bins[0].file_size > MAX_IMAGE:
            die("image inside the zip is too large")
        return z.read(bins[0])


def cstr(blob, off):
    end = blob.index(b"\0", off)
    return blob[off:end].decode("latin-1")


def minifs(image):
    base = image.find(b"MINIFS\0\0\0\0\0\0\0\0\0\0")
    if base < 0:
        die("no MINIFS file system in this image")
    _, count, _, names_len = struct.unpack_from(">4I", image, base + 16)
    if not 0 < count < 4096 or not 0 < names_len < 0x20000:
        die("implausible MINIFS header")
    names = image[base + 32:base + 32 + names_len]
    pos = base + 32 + names_len
    files = []
    for i in range(count):
        d, n, chunk, off, size = struct.unpack_from(">5I", image, pos + 20 * i)
        files.append((f"{cstr(names, d)}/{cstr(names, n)}", chunk, off, size))
    chunks_at = pos + 20 * count
    n_chunks = max(f[1] for f in files) + 1
    chunks = [struct.unpack_from(">3I", image, chunks_at + 12 * i)
              for i in range(n_chunks)]
    return files, chunks, chunks_at + 12 * n_chunks


def main():
    if len(sys.argv) != 3:
        die(__doc__.split("\n\n")[1])
    image = load(pathlib.Path(sys.argv[1]))
    out = pathlib.Path(sys.argv[2])
    files, chunks, data_at = minifs(image)
    index = {f[0]: f for f in files}
    cache, result = {}, {}
    for name, (src, size, sha) in WANTED.items():
        if src not in index:
            die(f"{src} is missing from this image")
        _, chunk, off, fsize = index[src]
        if chunk not in cache:
            c_off, c_len, raw = chunks[chunk]
            comp = image[data_at + c_off:data_at + c_off + c_len]
            if raw > MAX_IMAGE:
                die("implausible chunk size")
            dec = lzma.LZMADecompressor(lzma.FORMAT_ALONE)
            cache[chunk] = dec.decompress(comp, raw)
            if len(cache[chunk]) != raw:
                die(f"chunk {chunk} is truncated")
        blob = cache[chunk][off:off + fsize]
        if len(blob) != size or hashlib.sha256(blob).hexdigest() != sha:
            die(f"{src} is a version nobody has tested (got {len(blob)} bytes, "
                f"sha256 {hashlib.sha256(blob).hexdigest()}); refusing")
        result[name] = blob
    out.mkdir(parents=True, exist_ok=True)
    for name, blob in result.items():
        (out / name).write_bytes(blob)
    print(json.dumps({n: len(b) for n, b in result.items()}, indent=1))


main()
