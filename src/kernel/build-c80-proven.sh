#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-only
# The fallback path: pristine 6.12.113 + the C80 port's patch and config, both
# unmodified. Ethernet and RAM boot of exactly this code ran on a real C80.
#   sh /w/src/kernel/build-c80-proven.sh     (tree: build/kernel-c80)
set -e
export ARCH=arm CROSS_COMPILE=arm-linux-gnueabi- KBUILD_BUILD_USER=a8 KBUILD_BUILD_HOST=a8
K=/w/build/kernel-c80; O=/w/build/kobj/c80-proven; R=/w/build/out/kernel/c80-proven; mkdir -p $O $R
make -s -C $K O=$O allnoconfig KCONFIG_ALLCONFIG=/w/refs/git/castish-c80/research/openwrt-ram42-boot-timing/minimal.config
make -s -C $K O=$O -j${J:-2} zImage dtbs
cp $O/arch/arm/boot/zImage $O/.config $O/arch/arm/boot/dts/mediatek/mt7626-*.dtb $R/; ls -l $R
grep -E "C80|DSA_REALTEK_RTL8365MB=|MTD_PHYSMAP_OF=" $O/.config
