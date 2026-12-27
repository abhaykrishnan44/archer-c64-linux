#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Build and check firmware files for the TP-Link Archer A8 v1.x (4 MiB, MT7626).

  a8img.py build   --stub S --kernel zImage --dtb D [--rootfs R] -o OUT.bin
  a8img.py check   FILE            all checks of the factory U-Boot, plus ours
  a8img.py info    FILE
  a8img.py probe   STOCK.bin -o OUT.bin   (see docs/boot.md, "harmless test")

File layout (all header fields big endian):
  0x00 magic 0x00142fc0, 16 byte keyed MD5      <- 20 byte upload header
  0x14 "IMG0" header, 0x80 bytes                <- goes to flash 0x25000
  0x94 uImage/LZMA with the boot stub           <- factory U-Boot jumps here
  ...  support list, signature area, inner MD5, dtb, zImage, rootfs

Nothing here produces a TP-Link signature. The signature area is always zero.
"""
import argparse, hashlib, json, lzma, struct, sys, zlib

UPLOAD_MAGIC = 0x00142FC0
MD5_KEY = bytes.fromhex("cc9628ee8dfb21bb3def6cb59f774c7c")   # from GPL http_upgrade.c
IMG0 = 0x494D4730
SKIP_ALL_CHECKS_MAGIC = 0x1BEC493F      # makes the factory code skip product checks: refuse
PRODUCT = 0x0C800001                    # Archer A8 v1 (4 MiB)
FLASH_BASE = 0x30000000
FW_OFFSET = 0x25000
FW_MAX = 0x3C3000                       # 0x25000..0x3e8000, table in the A8's own TPOS
UPLOAD_HDR, HDR = 20, 0x80
MINIFS, CONFIG, VXIMG, SUPPORT, SIGN, BOOT, MD5 = range(7)
NAMES = ["minifs", "config", "vximg", "supportlist", "sign", "boot", "md5", "unused"]
SIGN_LEN = 0x80
STUB_ADDR, STUB_MAX = 0x41C00000, 0x30000       # stock unpacks 0x2fd80 bytes here
KERNEL_ADDR, DTB_ADDR = 0x41000000, 0x40F00000
DESC_OFF, DESC_MAGIC = 8, 0x54423841
SECTOR = 0x1000


class Bad(Exception):
    pass


def need(ok, msg):
    if not ok:
        raise Bad(msg)


def align(n, a):
    return (n + a - 1) & ~(a - 1)


def upload_md5(data):
    return hashlib.md5(data[:4] + MD5_KEY + data[20:]).digest()


def flash_md5(img, md5_off):
    """What the factory U-Boot computes at every power-on (over flash contents)."""
    return hashlib.md5(img[:md5_off] + bytes(16) + img[md5_off + 16:]).digest()


def table(img):
    return [struct.unpack_from(">II", img, 0x40 + 8 * i) for i in range(8)]


# ---------------------------------------------------------------- device tree
def fdt_set_partition(dtb, label, off, size):
    """Overwrite reg = <off size> of the node whose label property matches."""
    dtb = bytearray(dtb)
    magic, total, so, sto = struct.unpack_from(">4I", dtb, 0)
    need(magic == 0xD00DFEED and total <= len(dtb), "not a device tree blob")
    p, stack = so, []
    while True:
        tok, = struct.unpack_from(">I", dtb, p); p += 4
        if tok == 1:                                    # begin node
            e = dtb.index(0, p); p = align(e + 1, 4); stack.append({})
        elif tok == 3:                                  # property
            n, name = struct.unpack_from(">II", dtb, p); p += 8
            key = bytes(dtb[sto + name:dtb.index(0, sto + name)]).decode()
            stack[-1][key] = (p, n); p = align(p + n, 4)
        elif tok == 2:                                  # end node
            node = stack.pop()
            if "label" in node and "reg" in node:
                a, n = node["label"]
                if bytes(dtb[a:a + n]) == label.encode() + b"\0":
                    a, n = node["reg"]
                    need(n == 8, f"partition {label}: reg is not <offset size>")
                    struct.pack_into(">II", dtb, a, off, size)
                    return bytes(dtb), True
        elif tok == 9:
            return bytes(dtb), False
        else:
            need(tok == 4, "damaged device tree")


# ---------------------------------------------------------------------- build
def uimage(payload, load, name):
    lz = lzma.compress(payload, format=lzma.FORMAT_ALONE,
                       filters=[{"id": lzma.FILTER_LZMA1, "preset": 9, "dict_size": 1 << 16}])
    h = struct.pack(">7I4B32s", 0x27051956, 0, 0, len(lz), load, load,
                    zlib.crc32(lz), 17, 2, 1, 3, name.encode())
    return h[:4] + struct.pack(">I", zlib.crc32(h)) + h[8:] + lz


def build(a):
    stub = bytearray(open(a.stub, "rb").read())
    kernel = open(a.kernel, "rb").read()
    dtb = open(a.dtb, "rb").read()
    rootfs = open(a.rootfs, "rb").read() if a.rootfs else b""
    need(struct.unpack_from("<I", stub, DESC_OFF)[0] == DESC_MAGIC, "stub has no descriptor")
    need(struct.unpack_from("<I", kernel, 0x24)[0] == 0x016F2818, "kernel is not an ARM zImage")
    need(dtb[:4] == b"\xd0\x0d\xfe\xed", "dtb is not a device tree blob")
    need(not rootfs or rootfs[:4] == b"hsqs" or a.any_rootfs, "rootfs is not squashfs (use --any-rootfs)")
    dtb = dtb[:struct.unpack_from(">I", dtb, 4)[0]]
    dtb += bytes(-len(dtb) % 4)
    kernel += bytes(-len(kernel) % 4)

    # The stub's size does not depend on the descriptor, but its compressed size
    # does, so give the boot slot a fixed, padded size.
    boot_room = align(HDR + 64 + len(stub) + 256, 16)
    sup_off = boot_room
    support = struct.pack(">10I", PRODUCT, *[0] * 9)    # product must match; any region
    sign_off = sup_off + len(support)
    sign_off = align(sign_off, 16)
    md5_off = sign_off + SIGN_LEN
    dtb_off = md5_off + 16
    ker_off = align(dtb_off + len(dtb), 16)
    root_off = align(ker_off + len(kernel), SECTOR) if rootfs else 0
    end = align((root_off + len(rootfs)) if rootfs else ker_off + len(kernel), SECTOR)
    need(end <= FW_MAX, f"too big by {end - FW_MAX} bytes (limit {FW_MAX})")

    found = False
    if rootfs:
        dtb, found = fdt_set_partition(dtb, "rootfs", FW_OFFSET + root_off, end - root_off)
        if not found:
            print("note: device tree has no partition labelled \"rootfs\"; nothing to patch",
                  file=sys.stderr)
    need(DTB_ADDR + len(dtb) <= KERNEL_ADDR, "device tree too big")
    need(KERNEL_ADDR + len(kernel) <= STUB_ADDR, "kernel too big for its RAM slot")

    flags = (1 if a.watchdog else 0) | (2 if a.attempts else 0)
    need(not a.watchdog or 1 <= a.watchdog <= 31, "--watchdog must be 1..31 seconds")
    need(not a.attempts or 1 <= a.attempts <= 15, "--attempts must be 1..15")
    flash = FLASH_BASE + FW_OFFSET
    struct.pack_into("<13I", stub, DESC_OFF, DESC_MAGIC, 1, flags, a.watchdog, a.attempts,
                     flash + ker_off, len(kernel), KERNEL_ADDR, zlib.crc32(kernel),
                     flash + dtb_off, len(dtb), DTB_ADDR, zlib.crc32(dtb))
    boot = uimage(bytes(stub), STUB_ADDR, "Archer A8 open boot stub")
    need(HDR + len(boot) <= boot_room, "stub does not fit its slot")

    img = bytearray(b"\xff" * end)
    img[:HDR] = bytes(HDR)
    struct.pack_into(">5I", img, 0, IMG0, end, PRODUCT, 1, a.version)
    # byte 0x14 (includeBoot) stays 0: 1 would make U-Boot overwrite itself
    struct.pack_into(">I", img, 0x20, 1)                # oemId, as in the stock file
    for i, (o, n) in {VXIMG: (ker_off, len(kernel)), SUPPORT: (sup_off, len(support)),
                      SIGN: (sign_off, SIGN_LEN), BOOT: (HDR, len(boot)), MD5: (md5_off, 16),
                      MINIFS: (root_off, len(rootfs))}.items():
        struct.pack_into(">II", img, 0x40 + 8 * i, o, n)
    for o, b in ((HDR, boot), (sup_off, support), (sign_off, bytes(SIGN_LEN)),
                 (dtb_off, dtb), (ker_off, kernel), (root_off, rootfs)):
        if b:
            img[o:o + len(b)] = b
    img[md5_off:md5_off + 16] = flash_md5(img, md5_off)
    out = bytearray(struct.pack(">I", UPLOAD_MAGIC) + bytes(16) + img)
    out[4:20] = upload_md5(out)
    r = check(bytes(out))
    need(r["class"] == "ours", "self-check failed")
    open(a.output, "wb").write(out)
    print(json.dumps({"file": a.output, "bytes": len(out), "flash_used": end, "flash_limit": FW_MAX,
                      "flash_free": FW_MAX - end, "boot_slot": sup_off - HDR,
                      "kernel_flash_offset": hex(FW_OFFSET + ker_off),
                      "rootfs_flash_offset": hex(FW_OFFSET + root_off) if rootfs else None,
                      "rootfs_partition_patched": found}, indent=1))


# ---------------------------------------------------------------------- check
def check(data):
    """Raise Bad unless a factory U-Boot (unsigned uploads permitted) takes the file
    AND the result boots AND cannot touch the boot loader."""
    need(len(data) >= 10240, "file too small")
    magic, = struct.unpack_from(">I", data, 0)
    need(magic == UPLOAD_MAGIC, "wrong upload magic")
    img = data[UPLOAD_HDR:]
    need(len(img) >= HDR and struct.unpack_from(">I", img, 0)[0] == IMG0, "no IMG0 header")
    length, prod = struct.unpack_from(">II", img, 4)
    need(length == len(img), f"length field {length} does not match the file ({len(img)})")
    need(img[0x14] == 0, "includeBoot is set: this file would overwrite the boot loader")
    need(align(length, SECTOR) <= FW_MAX, "image larger than the firmware area")
    need(upload_md5(data) == data[4:20], "upload MD5 wrong (damaged file)")
    t = table(img)
    for i, (o, n) in enumerate(t[:7]):
        need(o + n <= length and (n == 0 or i == CONFIG or o >= HDR), f"{NAMES[i]}: outside the image")
    o, n = t[SUPPORT]
    need(prod == PRODUCT, f"product id {prod:#x} is not the Archer A8")
    need(n and n % 40 == 0 and any(struct.unpack_from(">I", img, o + k)[0] == PRODUCT
                                   for k in range(0, n, 40)), "Archer A8 not in support list")
    so, sn = t[SIGN]
    need(sn == SIGN_LEN and so >= HDR, "no separate 128 byte signature area")
    mo, mn = t[MD5]
    need(mn == 16 and mo >= HDR, "no inner MD5")
    need(so + sn <= mo or mo + 16 <= so, "signature area overlaps the MD5")
    # The web recovery zeroes the signature area before it writes to flash.
    flashed = img[:so] + bytes(sn) + img[so + sn:]
    need(flash_md5(flashed, mo) == img[mo:mo + 16], "inner MD5 wrong: would not boot")
    bo, bn = t[BOOT]
    need(bo == HDR and struct.unpack_from(">I", img, bo)[0] == 0x27051956, "no uImage at 0x80")
    size, load = struct.unpack_from(">II", img, bo + 12)
    need(img[bo + 31] == 3 and 64 + size <= bn, "boot part is not an LZMA uImage")
    raw = lzma.LZMADecompressor(format=lzma.FORMAT_ALONE).decompress(img[bo + 64:bo + 64 + size])
    need(load == STUB_ADDR and len(raw) <= STUB_MAX, "boot part unpacks to an unproven address")
    r = {"product": hex(prod), "length": length, "signature": "present" if any(img[so:so + sn]) else "none",
         "boot_unpacked": len(raw), "class": "stock", "flashed": flashed}
    if struct.unpack_from("<I", raw, DESC_OFF)[0] == DESC_MAGIC:
        v = struct.unpack_from("<13I", raw, DESC_OFF)
        for name, (src, ln, dst, crc), room in (("kernel", v[5:9], STUB_ADDR), ("dtb", v[9:13], KERNEL_ADDR)):
            off = src - FLASH_BASE - FW_OFFSET
            need(HDR <= off and off + ln <= length, f"{name}: outside the image")
            need(zlib.crc32(img[off:off + ln]) == crc, f"{name}: CRC wrong")
            need(dst >= 0x40200000 and dst + ln <= room, f"{name}: bad RAM address")
        r["class"] = "ours"
        r["watchdog_s"], r["attempts"] = (v[3] if v[2] & 1 else 0), (v[4] if v[2] & 2 else 0)
    return r


def cmd_check(a):
    r = check(open(a.file, "rb").read())
    r.pop("flashed")
    print("OK", json.dumps(r))
    if r["class"] == "stock" and r["signature"] == "none":
        print("This is a TP-Link image without its signature (harmless test file).")


def cmd_info(a):
    d = open(a.file, "rb").read()
    img = d[UPLOAD_HDR:]
    m, ln, prod, sub, ver = struct.unpack_from(">5I", img, 0)
    print(f"magic {m:#x} len {ln:#x} product {prod:#x} sub {sub} version {ver:#x} includeBoot {img[0x14]}")
    print("upload md5", "ok" if upload_md5(d) == d[4:20] else "BAD")
    for n, (o, s) in zip(NAMES, table(img)):
        print(f"  {n:12} off {o:#08x} size {s:#08x}")


def cmd_probe(a):
    """Official firmware with its signature blanked. Whether the unit takes it tells
    whether it takes unsigned files; what lands in flash is the official firmware."""
    d = bytearray(open(a.file, "rb").read())
    r = check(bytes(d))
    need(r["class"] == "stock" and r["signature"] == "present", "need an untouched official file")
    so, sn = table(d[UPLOAD_HDR:])[SIGN]
    d[UPLOAD_HDR + so:UPLOAD_HDR + so + sn] = bytes(sn)
    d[4:20] = upload_md5(d)
    need(check(bytes(d))["flashed"] == r["flashed"], "internal error")
    open(a.output, "wb").write(d)
    print(f"{a.output}: flash contents would be identical to the official file "
          f"(sha256 {hashlib.sha256(r['flashed']).hexdigest()[:16]}...)")


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    s = p.add_subparsers(dest="cmd", required=True)
    b = s.add_parser("build")
    b.add_argument("--stub", required=True); b.add_argument("--kernel", required=True)
    b.add_argument("--dtb", required=True); b.add_argument("--rootfs")
    b.add_argument("--any-rootfs", action="store_true")
    b.add_argument("--version", type=lambda x: int(x, 0), default=0x5A010D0F)
    b.add_argument("--watchdog", type=int, default=0, help="seconds; only if Linux has mtk_wdt")
    b.add_argument("--attempts", type=int, default=0, help="open web recovery after N failed starts")
    b.add_argument("-o", "--output", required=True); b.set_defaults(f=build)
    for n, f in (("check", cmd_check), ("info", cmd_info), ("probe", cmd_probe)):
        c = s.add_parser(n); c.add_argument("file"); c.set_defaults(f=f)
        if n == "probe":
            c.add_argument("-o", "--output", required=True)
    a = p.parse_args()
    try:
        a.f(a)
    except (Bad, lzma.LZMAError, struct.error) as e:
        sys.exit(f"REFUSED: {e}")


if __name__ == "__main__":
    main()
