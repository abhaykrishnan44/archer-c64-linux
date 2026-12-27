#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-only
# In the container: the backup image on the register model, with a random 4 MiB
# "flash" and a virtio network card carrying the traffic. NOT tested here: the
# real flash window, the real Ethernet data path, LEDs, the MediaTek watchdog.
#   sh backup.sh http   download, log, method B on request
#   sh backup.sh dhcp   raw DHCP exchange
#   (second argument: model options such as "a8opt=0 a8eth=1 a8id=6642")
#   sh backup.sh idle   nobody comes: method B at 100 s, restart at 300 s
set -e
M=${1:-http}; CMD=$2; D=/w/build/backup; X=/w/build/out/kernel/backup-test; T=$D/test-$M${3:+-$3}
head -c 4194304 /dev/urandom > $T.flash
case $M in
http) N="user,id=n,net=192.168.0.0/24,host=192.168.0.2,hostfwd=tcp:127.0.0.1:8080-192.168.0.1:80";;
*) N="dgram,id=n,local.type=inet,local.host=127.0.0.1,local.port=7001,remote.type=inet,remote.host=127.0.0.1,remote.port=7002";;
esac
timeout 330 qemu-system-arm -M virt,gic-version=2 -cpu cortex-a7 -m 64M -nographic -no-reboot \
  -global virtio-mmio.force-legacy=false -kernel $X/zImage -dtb $X/mt7626-a8-backup-qemu.dtb \
  -netdev $N -device virtio-net-device,netdev=n,bus=virtio-mmio-bus.0 \
  -device loader,file=$T.flash,addr=0x43c00000,force-raw=on \
  -append "console=ttyAMA0 loglevel=6 $CMD" > $T.raw 2>&1 < /dev/null &
Q=$!
if [ $M = idle ]; then
  S=$(date +%s); wait $Q || true; echo "guest ended after $(($(date +%s)-S)) s"
else
  python3 -I /w/src/kernel/test/backup_client.py $M $T.flash $T.log.txt || echo "CLIENT FAILED"
  kill $Q || true
fi
echo "power faults: $(grep -a -c "HANG" $T.raw)"; echo "--- guest"; grep -a -v "@" $T.raw | grep -a "backup:\|bringup\|c80\|rtl8365mb\|Oops\|WARN\|panic\|BUG\|reboot\|Restarting" | grep -v "configuring for\|driver \[" | tail -${L:-45}
