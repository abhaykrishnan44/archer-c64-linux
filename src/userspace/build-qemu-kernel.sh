#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-or-later
# Runs inside the container. Builds the QEMU-only test kernel.
set -e
B=/w/build/userspace; S=/w/src/userspace
cd $B/linux-qemu
export ARCH=arm CROSS_COMPILE=arm-linux-gnueabihf- KBUILD_BUILD_TIMESTAMP='2026-12-24' KBUILD_BUILD_USER=a8 KBUILD_BUILD_HOST=a8
make -s allnoconfig KCONFIG_ALLCONFIG=$S/configs/qemu.config
grep '^CONFIG' $S/configs/qemu.config | while read l; do case $l in *=n) ;; *) grep -qx "$l" .config || echo "MISSING $l";; esac; done
make -j3 -s zImage
cp arch/arm/boot/zImage $B/out/zImage-qemu-us
ls -l $B/out/zImage-qemu-us
