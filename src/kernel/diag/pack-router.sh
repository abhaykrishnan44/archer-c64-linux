#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-only
# In the container: pack a router image with the crash-safe stub and check the file.
#   pack-router.sh DTB-NAME ROOTFS OUTPUT   (KERNEL=name of the kernel build, default rel)
set -e
R=/w/build/out/kernel/${KERNEL:-rel}; T=/w/src/boot; B=/w/build/boot
python3 $T/tools/a8img.py build --stub /w/build/diag/router.bin --kernel $R/zImage --dtb $R/mt7626-tplink-archer-a8-v1$1.dtb --rootfs $2 -o $3
python3 $T/tools/a8img.py check $3
[ ! -x $B/gplcheck-permit ] || for v in permit enforce; do echo "gpl-$v: $(timeout 15 qemu-arm-static $B/gplcheck-$v $3 2>/dev/null | tail -1)"; done
sha256sum $3; echo "free in the firmware area: $((0x3c3000 - $(stat -c %s $3) + 20)) bytes"
