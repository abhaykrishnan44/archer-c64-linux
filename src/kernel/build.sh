#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-only
# Build one kernel variant. Runs inside the a8-build container with this repository at /w:
#   sh /w/src/kernel/build.sh NAME [fragment...]
# Output: build/out/kernel/NAME/{zImage,*.dtb,System.map,config,sizes.txt}
set -e
W=${W:-/w}; N=$1; shift
K=${K:-$W/build/kernel-a8}; O=$W/build/kobj/$N; R=$W/build/out/kernel/$N; C=$W/src/kernel/config
export ARCH=arm CROSS_COMPILE=arm-linux-gnueabi- KBUILD_BUILD_USER=a8 KBUILD_BUILD_HOST=a8 KBUILD_BUILD_TIMESTAMP='2026-12-24'
mkdir -p "$O" "$R"
for f; do cat "$C/$f.config"; echo; done > "$O/all.config"
[ -z "$EXTRA" ] || printf '%s\n' $EXTRA >> "$O/all.config"
make -s -C "$K" O="$O" allnoconfig KCONFIG_ALLCONFIG="$O/all.config" 2>/dev/null
# every request must have survived Kconfig; the last value of a symbol counts
awk -F'[ =]' '/^CONFIG_/{i=index($0,"=");v[substr($0,1,i-1)]=substr($0,i+1)} END{for(k in v)print k"="v[k]}' "$O/all.config" | sort |
while IFS= read -r l; do k=${l%%=*}; v=${l#*=}
  if [ "$v" = n ]; then ! grep -q "^$k=" "$O/.config" || echo "LOST $l (is $(grep "^$k=" "$O/.config"))"
  else grep -qxF "$l" "$O/.config" || echo "LOST $l"; fi; done | tee "$R/lost.txt"
[ -z "$CONFIG_ONLY" ] || exit 0
make -s -C "$K" O="$O" -j${J:-3} zImage dtbs
cp "$O/arch/arm/boot/zImage" "$O/System.map" "$R/"; cp "$O/.config" "$R/config"
cp "$O"/arch/arm/boot/dts/mediatek/mt7626-*.dtb "$R/" 2>/dev/null || true
{ echo "zImage $(stat -c %s "$R/zImage")"; echo "Image $(stat -c %s "$O/arch/arm/boot/Image")"
  ${CROSS_COMPILE}size "$O/vmlinux"; } | tee "$R/sizes.txt"
