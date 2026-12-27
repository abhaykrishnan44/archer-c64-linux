#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-only
# Compiles the UNMODIFIED http_upgrade.c, flash_layout.c and md5.c from the GPL release, two ways.
set -e
U=/w/refs/git/uboot-c88; O=/w/build/boot; H=$(dirname "$0")
for v in permit enforce; do
	D=; [ $v = permit ] && D=-DUPGRADE_RSA_CHECK_FAIL_PERMIT
	arm-linux-gnueabihf-gcc -w -std=gnu89 -fcommon -fpermissive -static -O1 $D \
		-I$H/shim -I$U/lib/lib_uip/apps/upgrade -I$U/lib/flash_layout -I$U/lib/lib_verify \
		-idirafter $U/include/ -o $O/gplcheck-$v \
		$U/lib/lib_uip/apps/upgrade/http_upgrade.c $U/lib/flash_layout/flash_layout.c \
		$U/lib/lib_verify/md5.c -x c -std=gnu11 $H/main.c
done
