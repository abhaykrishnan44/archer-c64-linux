#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-only
# In the container: pack the backup image, prove what is (not) in it, run the
# checks of src/boot on the packed file. Output: build/out/a8-backup-only.bin
# DIAG=0 or 1: the diagnostic image with stub build/diag/diag$DIAG.bin instead.
set -e
R=/w/build/out/kernel/backup; B=/w/build/boot; O=/w/build/out/a8-backup-only.bin; T=/w/src/boot
S=$B/stub.bin; V=backup
if [ -n "$DIAG" ]; then
  R=/w/build/out/kernel/diag; S=/w/build/diag/diag$DIAG.bin; V=diag
  [ $DIAG = 0 ] && O=/w/build/out/a8-diag-page-first.bin || O=/w/build/out/a8-diag-linux-first.bin
fi
python3 $T/tools/a8img.py build --stub $S --kernel $R/zImage \
  --dtb $R/mt7626-tplink-archer-a8-v1-$V.dtb -o $O
echo "== a8img check"; python3 $T/tools/a8img.py check $O
echo "== flash writers in the packed kernel (unpacked again from $O)"
python3 -I - $O <<'P'
import sys,lzma,struct,re
d=open(sys.argv[1],'rb').read()
raw=b''
for m in re.finditer(b'\xfd7zXZ\0',d):
    try: raw=lzma.LZMADecompressor(format=lzma.FORMAT_XZ).decompress(d[m.start():])
    except lzma.LZMAError: continue
    if len(raw)>4000000: break
if len(raw)<4000000: sys.exit('kernel not found in the file')
print('kernel unpacked:',len(raw),'bytes, version',re.search(rb'Linux version [^\n]*',raw).group()[:60].decode())
bad=0
for s in (b'spi-nor',b'mt8173-nor',b'mt7626-nor',b'jedec,',b'cfi_probe\0\0',b'cfi_cmdset',b'Primary Vendor Command Set',b'Unlock Bypass',b'mtdblock',b'spidev',b'mtk-spi',b'mtk_nor',b'gd25q',b'/dev/mem'):
    n=raw.count(s); bad+=n>0; print('  %-12s %s'%(s.decode().strip(chr(0)),'FOUND' if n else 'absent'))
lit=struct.pack('<I',0x11014000); print('  ("cfi-flash", %d times, is only a name in the generic map driver; no CFI code is built)'%raw.count(b'cfi-flash'))
print('  controller address 0x11014000 as a word:',raw.count(lit)); bad+=raw.count(lit)>0
j=d.find(b'\xd0\x0d\xfe\xed'); n=struct.unpack('>I',d[j+4:j+8])[0]; dt=d[j:j+n]
print('  device tree: 0x11014000 %d times, spi@ %d, "nor" node %d, mtd-rom %d'%(dt.count(struct.pack('>I',0x11014000)),dt.count(b'spi@'),dt.count(b'-nor'),dt.count(b'mtd-rom')))
bad+=dt.count(struct.pack('>I',0x11014000))+dt.count(b'-nor')
print('RESULT:','PROBLEM' if bad else 'no flash driver, no controller address'); sys.exit(bool(bad))
P
echo "write and erase functions in the kernel (map_rom returns EROFS for both):"; grep -E "maprom_(write|erase)|physmap_.*prob|mtd_(write|erase)$" $R/System.map || true
[ ! -x $B/gplcheck-permit ] || for v in permit enforce; do echo "gpl-$v: $(timeout 15 qemu-arm-static $B/gplcheck-$v $O 2>/dev/null | tail -1)"; done
echo "stock web page: $(timeout 40 python3 $T/tests/emu/tpos_check.py $O | cut -d: -f2-)"
# (the diagnostic image opens the page instead of starting Linux: its test is ../diag/emu.py)
[ -n "$DIAG" ] || [ ! -f /w/refs/git/c6-re/dumped_flash/flash.bin ] || { echo "== virtual router"; python3 /w/src/kernel/test/chain_image.py $O; }
sha256sum $O
