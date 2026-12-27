#!/bin/bash
# SPDX-License-Identifier: GPL-2.0-or-later
# Unit tests on the build machine: ./rk ./test-host.sh
set -e
H=/w/build/userspace/host; M=/w/build/userspace/src/monocypher/src; mkdir -p $H; cd $H
[ -f liba8c.a ] || { gcc -O2 -c $M/monocypher.c -o m.o; gcc -O2 -I$M -c $M/optional/monocypher-ed25519.c -o e.o; ar rcs liba8c.a m.o e.o; }
cd /w/src/userspace/a8; A8_LIBS=$H CARGO_TARGET_DIR=$H/t cargo "${@:-test}" --offline 2>&1
