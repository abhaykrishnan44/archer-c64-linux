#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-only
# In the container: replay tables for chip option 1 and 0 -> build/backup/
set -e
cd /w/src/kernel/regmodel; B=/w/build/regmodel; mkdir -p /w/build/backup
gcc -O1 -shared -fPIC -o $B/libmodel.so model_so.c
for opt in 1 0; do
  for f in 0x0000 0xffff; do
    timeout 100 python3 uboot_eth.py /w/stock/ex/00000d4.bin $B/libmodel.so $f $opt > $B/ub-$opt-$f.log &
  done; wait
  echo "chip option $opt:"; python3 gen-replay.py $B/ub-$opt-0x0000.log $B/ub-$opt-0xffff.log /w/build/backup/a8-replay-$opt.bin
done
