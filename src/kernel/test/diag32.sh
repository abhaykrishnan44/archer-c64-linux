#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-only
# In the container: diagnostic kernel, 32 MiB, a Cortex-A7 WITHOUT FPU, register model.
#   sh diag32.sh http            normal run, download of the "flash" compared
#   sh diag32.sh panic "<args>"  extra kernel arguments that make it panic
# After the run the reserved RAM log is read out of the emulated memory.
D=/w/build/backup; X=/w/build/out/kernel/diag-test; M=$1; T=$D/diag32-$M$3
cp $X/mt7626-a8-backup-32m-qemu.dtb $T.dtb
fdtput -t s $T.dtb /chosen bootargs "earlycon=a8ram,mmio,0x41a10000 keep_bootcon console=ttyAMA0 loglevel=6 ignore_loglevel initcall_debug printk.devkmsg=on $2"
fdtput -c $T.dtb /reserved-memory/diag@41a00000; fdtput -t x $T.dtb /reserved-memory/diag@41a00000 reg 41a00000 100000
fdtput $T.dtb /reserved-memory/diag@41a00000 no-map
head -c 4194304 /dev/urandom > $T.flash; cp $T.flash $T.pflash; truncate -s 64M $T.pflash
rm -f $T.mon; mkfifo $T.mon; (sleep ${W:-22}; echo "pmemsave 0x41a00000 0x100000 \"$T.ram\""; echo "pmemsave 0x10212000 0x40 \"$T.rgu\""; sleep 1; echo quit) > $T.mon &
timeout 150 qemu-system-arm -M virt,gic-version=2 -cpu cortex-a7,neon=off,vfp=off,vfp-d32=off -m 32M -display none -monitor stdio -serial file:$T.raw -no-reboot \
  -global virtio-mmio.force-legacy=false -drive if=pflash,unit=1,file=$T.pflash,format=raw,readonly=on \
  -netdev user,id=n,net=192.168.0.0/24,host=192.168.0.2,hostfwd=tcp:127.0.0.1:8080-192.168.0.1:80 \
  -device virtio-net-device,netdev=n,bus=virtio-mmio-bus.0 \
  -device loader,file=$X/zImage,addr=0x41000000,force-raw=on -device loader,file=$T.dtb,addr=0x40f00000,force-raw=on \
  -device loader,file=$D/test-32.shim,addr=0x40e00000,force-raw=on,cpu-num=0 < $T.mon > $T.qemu 2>&1 &
[ $M != http ] || python3 -I /w/src/kernel/test/backup_client.py http $T.flash $T.log.txt || echo "CLIENT FAILED"
wait
tr -d '\0' < $T.ram | tail -c +1 > $T.ramlog; echo "RAM log: $(wc -c < $T.ramlog) bytes, first/last lines:"; head -2 $T.ramlog; grep -a "backup:\|panic\|Kernel panic\|Reboot" $T.ramlog | tail -25
grep -a -o "a8: stage [0-9]*" $T.raw | tr '\n' ' '; echo
echo "power light, seconds from the panic (GPIO 59, 0 = lit):"
grep -a "@W 10217110" $T.raw | awk '{t=$2; sub("]","",t); v=(index("89abcdef",substr($NF,1,1))>0||1)?(index("89abcdef",substr($NF,2,1))>0):0; if (v!=o) printf "%s:%d ", t, v; o=v}' ; echo
