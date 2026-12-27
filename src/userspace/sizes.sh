#!/bin/bash
# SPDX-License-Identifier: GPL-2.0-or-later
# What each part costs: raw size, xz on its own, and how much smaller the squashfs is without it.
S=/w/src/userspace; B=/w/build/userspace; R=$B/rootfs; T=$B/tmp-size; O=$B/out
sq(){ rm -f $T.sq; mksquashfs $1 $T.sq -comp xz -Xbcj arm,armthumb -b ${BS:-64K} -no-xattrs -all-root -noappend -no-progress -quiet "${@:2}" >/dev/null; python3 -c "import struct;b=open('$T.sq','rb').read(96);print(struct.unpack('<Q',b[40:48])[0])"; }
all=$(sq $R); printf '%-34s %8s %9s\n' part raw 'in image'
for p in bin/busybox sbin/a8 sbin/hostapd sbin/dnsmasq sbin/dropbear sbin/pppd usr/lib/pppd/pppoe.so sbin/odhcp6c lib/libc.so lib/libwolfssl.so lib/firmware/regulatory.db lib/firmware/mediatek; do printf '%-34s %8s %9s\n' $p $(find $R/$p -type f -printf '%s\n' | awk '{s+=$1}END{print s}') $((all-$(sq $R -e $R/$p))); done
echo "total $all bytes; image file $(stat -c %s $O/root.squashfs)"; rm -f $T.sq
