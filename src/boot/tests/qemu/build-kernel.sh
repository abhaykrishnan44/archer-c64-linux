#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-only
# Builds the throw-away QEMU "virt" kernel (NOT the router kernel). Run in the a8-build container.
set -e
B=/w/build/boot; S=/w/src/boot/tests/qemu; K=/w/build/kernel-boot-qemu
arm-linux-gnueabi-gcc -nostdlib -static -march=armv7-a -Wl,-z,noexecstack -o $B/qemu-init $S/init.S
printf 'dir /dev 755 0 0\nnod /dev/console 600 0 0 c 5 1\nfile /init %s 755 0 0\n' $B/qemu-init > $B/qemu-initramfs.list
cd $K
export ARCH=arm CROSS_COMPILE=arm-linux-gnueabi-
make KCONFIG_ALLCONFIG=$S/kernel.config allnoconfig
make -j3 zImage
cp arch/arm/boot/zImage $B/qemu-zImage
