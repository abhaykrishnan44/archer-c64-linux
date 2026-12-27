#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-only
# In the container: take kernel and /init OUT OF a finished image file, inspect the
# ELF, and start exactly that zImage on a bare QEMU board (no router hardware) with
# and without an FPU. The kernel log is read from the guest's memory.
# usage: packed_init.sh FILE.bin
F=$1; T=/w/build/diag/packed-$(basename $F .bin); mkdir -p $T
python3 -I - $F $T <<'P'
import sys,struct,re,lzma,hashlib
d=open(sys.argv[1],'rb').read(); T=sys.argv[2]
i=d.find(struct.pack('<I',0x016f2818)); z=i-0x24; s,e=struct.unpack('<2I',d[i+4:i+12]); k=d[z:z+e-s]
open(T+'/zImage','wb').write(k); print('packed zImage',len(k),hashlib.sha256(k).hexdigest())
for m in re.finditer(b'\xfd7zXZ\0',k):
    try: raw=lzma.LZMADecompressor(format=lzma.FORMAT_XZ).decompress(k[m.start():])
    except lzma.LZMAError: continue
    if len(raw)>4000000: break
print('IKCONFIG in it:',b'IKCFG_ST' in raw)
p=[m.start() for m in re.finditer(b'070701[0-9a-fA-F]{104}',raw)][0]
while p>=0:                                   # newc archive
    f=[int(raw[p+6+8*j:p+14+8*j],16) for j in range(13)]; n=raw[p+110:p+110+f[11]-1].decode('latin1')
    b=(p+110+f[11]+3)&~3 if False else p+((110+f[11]+3)&~3); c=raw[b:b+f[6]]
    if n in('init','/init'): open(T+'/init','wb').write(c); print('/init mode %o, %d bytes, %s'%(f[1],len(c),hashlib.sha256(c).hexdigest()))
    if n=='TRAILER!!!': break
    p=p+((110+f[11]+3)&~3)+((f[6]+3)&~3)
P
arm-linux-gnueabi-readelf -h $T/init | grep "Class\|Machine\|Type\|Entry\|Flags"; arm-linux-gnueabi-readelf -l $T/init | grep -c INTERP
arm-linux-gnueabi-readelf -A $T/init | grep "FP_arch\|SIMD\|VFP_args\|THUMB"
cat > $T/s.S <<'S'
	.arm
	mov r0, #0
	mvn r1, #0
	ldr r2, =0x40f00000
	ldr pc, =0x41000000
S
arm-linux-gnueabi-gcc -nostdlib -static -Wl,-Ttext=0x40e00000 -Wl,--build-id=none -o $T/s.elf $T/s.S 2>/dev/null; arm-linux-gnueabi-objcopy -O binary -j .text $T/s.elf $T/s.bin
for c in cortex-a7 cortex-a7,neon=off,vfp=off,vfp-d32=off; do
  M="-M virt,gic-version=2 -cpu $c -m 32M -display none -no-reboot -nic none"
  qemu-system-arm $M -M dumpdtb=$T/v.dtb 2>/dev/null
  for n in pcie@10000000 pl011@9000000; do fdtput -r $T/v.dtb /$n; done
  fdtput -d $T/v.dtb /chosen stdout-path 2>/dev/null; fdtput -t s $T/v.dtb /chosen bootargs "console=ttyS9 ignore_loglevel"
  fdtput -t x $T/v.dtb /memory@40000000 reg 0 40200000 0 1e00000
  (sleep 9; echo "pmemsave 0x40000000 0x2000000 \"$T/mem\""; sleep 1; echo quit) | timeout 30 qemu-system-arm $M -monitor stdio -serial none \
    -device loader,file=$T/zImage,addr=0x41000000,force-raw=on -device loader,file=$T/v.dtb,addr=0x40f00000,force-raw=on \
    -device loader,file=$T/s.bin,addr=0x40e00000,force-raw=on,cpu-num=0 > $T/q.log 2>&1
  echo "== this zImage on $c"; strings -n 8 $T/mem | grep "Linux version 6\|VFP support\|Run /init\|Kernel panic - not\|exitcode=\|Failed to exec\|No working\|^backup: \|Rebooting in" | sort -u | cut -c1-120 | head -12; rm -f $T/mem
done
