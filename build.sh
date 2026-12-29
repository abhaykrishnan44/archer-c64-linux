#!/bin/bash
# SPDX-License-Identifier: GPL-2.0-or-later
# Build the router firmware: kernel, boot stub, user space, one file for the recovery page. Run ./setup.sh first.
#   ./build.sh            -> build/out/a8-router-${A8_VERSION}.bin
#   ./build.sh diag       -> build/out/a8-diag-page-first.bin (reads out the whole flash; use this one first, see docs/boot.md)
#   ./build.sh kernel | stub | userspace | pack | firmware     single steps
# The radio firmware is not in this repository. Put TP-Link's own download at stock/fw.zip, see docs/building.md.
set -euo pipefail
cd "$(dirname "$0")"; R=$PWD; K="src/kernel/run.sh"; V=${A8_VERSION:-0.3}; mkdir -p build/out build/boot build/diag build/backup build/regmodel build/userspace/lab
box(){ sh $K "$@"; }
firmware(){
	if [ -f stock/fw.zip ]; then box python3 -I /w/src/wifi/tools/extract-wifi-blobs.py /w/stock/fw.zip /w/build/wifi-a8/fwroot/mediatek; box python3 -I /w/src/boot/tools/unpack-stock.py /w/stock/fw.zip /w/stock
	else echo "note: no stock/fw.zip, so this image will have no Wi-Fi"; fi; }
kernel(){ box sh /w/src/kernel/build.sh rel ${KERNEL_FRAGS:-base net pppoe wireguard sqm wifi zram crashlog speed}; }
stub(){ box make -s -C /w/src/boot/stub; box sh /w/src/kernel/diag/build-stub.sh; }
userspace(){ (cd src/userspace; if [ -f ../../build/userspace/out/pppd ]; then ./rk env A8_VERSION="$V" ./build.sh a8 rootfs; else ./rk env A8_VERSION="$V" ./build.sh; fi); }
pack(){ OUT="build/out/a8-router-${V}.bin"; if [ -e "$OUT" ] && [ "${OVERWRITE:-0}" != "1" ]; then echo "refusing to overwrite $OUT (bump A8_VERSION or set OVERWRITE=1)"; exit 1; fi; KERNEL=rel box sh /w/src/kernel/diag/pack-router.sh -daily /w/build/userspace/out/root.squashfs "/w/$OUT"; (cd build/out && { command -v shasum >/dev/null && shasum -a 256 "$(basename "$OUT")" || sha256sum "$(basename "$OUT")"; } > "$(basename "$OUT").sha256"); }
diag(){
	[ -f stock/ex/00000d4.bin ] || firmware; [ -f stock/ex/00000d4.bin ] || { echo "the diagnostic image needs stock/fw.zip"; exit 1; }
	stub; DIAG=1 box sh /w/src/kernel/backup/build.sh; DIAG=0 box sh /w/src/kernel/backup/pack.sh; }
[ $# -gt 0 ] || set -- firmware kernel stub userspace pack
for s; do case $s in firmware|kernel|stub|userspace|pack|diag) echo "=== $s"; $s;; *) echo "unknown step: $s"; exit 1;; esac; done
