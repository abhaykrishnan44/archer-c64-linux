#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-only
# In the container: boot the A8 drivers on the register model, keep the write log.
set -e
D=/w/build/regmodel; X=/w/build/out/kernel/regmodel
mkdir -p $D/root/dev $D/root/proc $D/root/sys
arm-linux-gnueabi-gcc -march=armv7-a -mfloat-abi=soft -Os -static -o $D/root/init ${INIT:-/w/src/kernel/test/ethinit.c}
(cd $D/root && find . | cpio -o -H newc --quiet) > $D/init.cpio
timeout ${T:-90} qemu-system-arm -M virt,gic-version=2 -cpu cortex-a7 -m 64M -nographic -no-reboot -nic none \
  -kernel $X/zImage -dtb $X/${DTB:-mt7626-a8-qemu.dtb} -initrd $D/init.cpio \
  -append "console=ttyAMA0 rdinit=/init loglevel=7" > $D/linux.raw 2>&1 || true
grep -a "@" $D/linux.raw | sed 's/\r//; s/^.*@//' > $D/linux.log
grep -a -v "@" $D/linux.raw | tail -${N:-60}
