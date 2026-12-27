#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-only
# Boot a router kernel in QEMU: sh /w/src/kernel/test/router.sh [zImage]
Z=${1:-/w/build/out/kernel/qemu/zImage}; D=/w/build/regmodel; mkdir -p $D/rt; cd $D/rt
arm-linux-gnueabi-gcc -march=armv7-a -mfloat-abi=soft -static -Os -Wall -Wno-unused-result -o init /w/src/kernel/test/routerinit.c || exit 1
arm-linux-gnueabi-strip init; mkdir -p proc sys dev; printf 'init\nproc\nsys\ndev\n' | cpio -o -H newc 2>/dev/null | xz --check=crc32 > ../rt.cpio.xz
timeout ${T:-80} qemu-system-arm -M virt -cpu cortex-a7 -m ${M:-32M} -nographic -nic none -no-reboot -kernel "$Z" -initrd ../rt.cpio.xz -append "console=ttyAMA0 panic=5" > ../router.log 2>&1
tr -d '\r' < ../router.log | grep -E "RESULT|Mem|Slab|Unrec|Linux version|Memory:|server sees|squash|Oops|panic|WARN|wireguard:|zram:|Run /init"
