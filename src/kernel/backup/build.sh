#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-only
# In the container: build the backup-only image parts (zImage + DTB).
# DIAG=1 builds the diagnostic variant (console in RAM, short run), see ../diag.
# TEST=1 K=/w/build/kernel-a8-test builds the variant for test/backup.sh.
set -e
sh /w/src/kernel/regmodel/replay.sh > /w/build/backup/replay.txt || { cat /w/build/backup/replay.txt; exit 1; }
D=/w/build/backup; N=backup; [ -z "$DIAG" ] || N=diag; N=$N${TEST:+-test}; R=/w/build/out/kernel/$N
# soft float: the chip has no FPU. The hardware-float compiler killed the first image.
arm-linux-gnueabi-gcc -march=armv7-a -mfloat-abi=soft -Os -Wall -static -s ${DIAG:+-DDIAG} -o $D/init /w/src/kernel/backup/init.c
# (static glibc keeps a few FPU instructions in setjmp/fenv, behind a check of the CPU)
n=$(arm-linux-gnueabi-objdump -d $D/init | grep -cE "	v(push|pop|ldr|str|ldm|stm|mov|mrs|msr|add|mul|cvt)[a-z0-9.]*	" || true)
[ "$n" -le 12 ] && ! arm-linux-gnueabi-readelf -A $D/init | grep -q Tag_ABI_VFP_args || { echo "REFUSED: /init uses the FPU ($n)"; exit 1; }
echo "/init: soft float, $n guarded FPU instructions of glibc"
# gen_init_cpio makes the console device node without needing root
cc -o $D/gen /w/build/kernel-a8/usr/gen_init_cpio.c
cat > $D/list <<L
dir /dev 755 0 0
nod /dev/console 600 0 0 c 5 1
dir /proc 755 0 0
dir /sys 755 0 0
file /init $D/init 755 0 0
dir /lib 755 0 0
dir /lib/firmware 755 0 0
file /lib/firmware/a8-replay-1.bin $D/a8-replay-1.bin 644 0 0
file /lib/firmware/a8-replay-0.bin $D/a8-replay-0.bin 644 0 0
L
$D/gen -t 0 $D/list > $D/initramfs.cpio
sh /w/src/kernel/build.sh $N base backup ${DIAG:+diag} ${TEST:+regmodel backup-test}
bad=
for s in SPI SPI_MEM SPI_MTK_NOR SPI_MTK_SNFI MTD_SPI_NOR MTD_BLOCK MTD_BLOCK_RO MTD_CFI MTD_JEDECPROBE \
  MTD_RAM MTD_RAW_NAND MTD_UBI BLOCK DEVMEM DEVPORT MODULES KEXEC DEBUG_FS; do
  ! grep -q "^CONFIG_$s=" $R/config || bad="$bad $s"; done
! grep -E ' (spi_|mtk_nor_|cfi_|jedec_|mtdblock_|nand_|do_write_|do_erase_|mtdram_)' $R/System.map || bad="$bad symbols"
[ -z "$bad" ] || { mv $R/zImage $R/zImage.REFUSED; echo "REFUSED: flash write paths present:$bad"; exit 1; }
echo "checked: no SPI, NOR, CFI, block, /dev/mem or module support in this kernel"
