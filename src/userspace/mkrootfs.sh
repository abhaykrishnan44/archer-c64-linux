#!/bin/bash
# SPDX-License-Identifier: GPL-2.0-or-later
# Assemble the root filesystem and its squashfs. Runs in the build container, as an ordinary user.
set -euo pipefail
S=/w/src/userspace; B=/w/build/userspace; O=$B/out; R=$B/rootfs
W_PPPOE=${A8_WITH_PPPOE:-1}; W_SSH=${A8_WITH_SSH:-1}; W_IPV6=${A8_WITH_IPV6:-1}
rm -rf $R; mkdir -p $R/{bin,sbin,lib,etc,dev,proc,sys,run,mnt}
cp $O/busybox $R/bin/; cp $O/a8 $O/dnsmasq $O/hostapd $O/wpa_supplicant $R/sbin/
[ "$W_IPV6" = 0 ] || cp $O/odhcp6c $R/sbin/
if [ "$W_PPPOE" != 0 ]; then mkdir -p $R/{usr/lib/pppd,etc/ppp}; cp $O/pppd $R/sbin/; cp $O/pppoe.so $R/usr/lib/pppd/; fi
if [ "$W_SSH" != 0 ]; then cp $O/dropbearmulti $R/sbin/dropbear; ln -s dropbear $R/sbin/dropbearkey; fi
cp $O/libc.so $O/libwolfssl.so $R/lib/; ln -s libc.so $R/lib/ld-musl-arm.so.1
for a in $(qemu-arm-static -L $B/sysroot $O/busybox --list); do [ $a = busybox ] || ln -s busybox $R/bin/$a; done
HOOKS="dhcp4"
[ "$W_IPV6" = 0 ] || HOOKS="$HOOKS dhcp6"
[ "$W_PPPOE" = 0 ] || HOOKS="$HOOKS ppp-up ppp-down"
[ "$W_PPPOE" = 0 ] || [ "$W_IPV6" = 0 ] || HOOKS="$HOOKS ppp-up6"
for h in $HOOKS; do ln -s a8 $R/sbin/a8-$h; done
ln -s a8 $R/sbin/init; ln -s run/tmp $R/tmp; ln -s run/root $R/root; ln -s run $R/var
mkdir -p $R/lib/firmware; cp $B/regdb/regulatory.db $R/lib/firmware/
# Radio firmware: extracted by you from your own TP-Link download, never part of the sources.
F=${WIFI_FW:-/w/build/wifi-a8/fwroot/mediatek}
if [ -d "$F" ]; then mkdir -p $R/lib/firmware/mediatek; cp "$F"/mt7626_*.bin $R/lib/firmware/mediatek/; chmod 644 $R/lib/firmware/mediatek/*; else echo "note: no radio firmware, image will have no Wi-Fi"; fi
printf 'root:x:0:0:root:/root:/bin/sh\nweb:x:100:100::/:/bin/false\ndns:x:101:101::/:/bin/false\ndnsmasq:x:102:102::/:/bin/false\n' > $R/etc/passwd
printf 'root:x:0:\nweb:x:100:\ndns:x:101:\ndnsmasq:x:102:\n' > $R/etc/group
echo 'root:!:20000::::::' > $R/etc/shadow		# no password login exists, on purpose
echo /bin/sh > $R/etc/shells; echo 'nameserver 127.0.0.1' > $R/etc/resolv.conf; echo '127.0.0.1 localhost' > $R/etc/hosts
chmod -R go-w $R; chmod 600 $R/etc/shadow; chmod +x $R/sbin/* $R/bin/* 2>/dev/null || true
sq(){ rm -f $2; mksquashfs $1 $2 -comp xz -Xbcj arm,armthumb -b ${BS:-64K} -no-xattrs -all-root -noappend -no-progress -quiet -all-time $SOURCE_DATE_EPOCH -mkfs-time $SOURCE_DATE_EPOCH "${@:3}" >/dev/null; }
export -n SOURCE_DATE_EPOCH 2>/dev/null; SOURCE_DATE_EPOCH=${SDE:-1798070400}
sq $R $O/root.squashfs -p 'dev/console c 600 0 0 5 1' -p 'dev/null c 666 0 0 1 3'
ls -l $O/root.squashfs
