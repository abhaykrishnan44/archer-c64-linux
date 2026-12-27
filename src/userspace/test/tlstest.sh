# SPDX-License-Identifier: GPL-2.0-or-later
B=/w/build/userspace; A="-march=armv7-a -mthumb -mfloat-abi=soft"
$B/bin/mcc $A -Os -DWOLFSSL_USER_SETTINGS -w test/tlstest.c -L$B/sysroot/lib ${1:--lwolfssl} -o /tmp/t && qemu-arm-static -L $B/sysroot -E LD_LIBRARY_PATH=$B/sysroot/lib /tmp/t $B/obj-a8test/roots.bin
