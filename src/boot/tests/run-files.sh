#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-only
# Every test file through (a) the compiled GPL check, permit and enforce builds,
# (b) the A8's own stock web-upgrade check. Run inside the container.
B=/w/build/boot; T=/w/src/boot/tests
for f in /w/stock/fw.bin $B/probe.bin $B/t-plain.bin $B/bad-damaged.bin $B/bad-truncated.bin $B/bad-wrong-product.bin $B/bad-oversized.bin; do
	echo "== $f"
	for v in permit enforce; do
		echo "  gpl-$v: $(timeout 15 qemu-arm-static $B/gplcheck-$v $f 2>/dev/null | tail -1)"
	done
	echo "  stock web page: $(timeout 40 python3 $T/emu/tpos_check.py $f | cut -d: -f2-)"
done
