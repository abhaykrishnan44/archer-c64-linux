#!/bin/sh
# SPDX-License-Identifier: ISC
# run-sim.sh NAME STEPS [module parameters, name:value,name:value]
# Runs inside the build container, needs build/wifi-a8/um (see docs/wifi.md).
# Output goes to build/wifi-a8/simout/NAME and overwrites an older run.
set -u
B=/w/build/wifi-a8
OUT=$B/simout/$1
mkdir -p "$OUT"
: > "$OUT/trace.bin"
EEP=${EEPROM:-$B/simout/eeprom-sane.bin}
sed "s/EEPROM/$(od -An -v -tx1 "$EEP" | tr -d '\n')/" \
	/w/src/wifi/tests/sim/sim.dts > "$OUT/sim.dts"
$B/um/scripts/dtc/dtc -q -I dts -O dtb -o "$OUT/sim.dtb" "$OUT/sim.dts"
export TMPDIR="$OUT" HOME="$OUT"
timeout "${TMO:-120}" $B/um/vmlinux umid=a8 mem=192M rootfstype=hostfs root=/dev/root \
	rootflags=/ rw init=/w/src/wifi/tests/sim/init.py dtb="$OUT/sim.dtb" \
	con=null con0=fd:0,fd:1 firmware_class.path=$B/fwroot a8.out="$OUT" \
	a8.ko=$B/um/sim/a8sim.ko a8.steps="$2" a8.silent="${SILENT:-}" a8.mod="${3:-}" \
	</dev/null > "$OUT/console.log" 2>&1
echo "$1: exit $?"
