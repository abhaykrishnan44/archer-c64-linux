#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-only
# In the container: test kernel at the router's addresses with 32 MiB of RAM.
set -e
D=/w/build/backup; X=/w/build/out/kernel/backup-test; T=$D/test-32
cat > $T.S <<'S'
	.arm
	mov r0, #0
	mvn r1, #0
	ldr r2, =0x40f00000
	ldr pc, =0x41000000
S
arm-linux-gnueabi-gcc -nostdlib -static -Wl,-Ttext=0x40e00000 -Wl,--build-id=none -o $T.elf $T.S 2>/dev/null
arm-linux-gnueabi-objcopy -O binary -j .text $T.elf $T.shim
head -c 4194304 /dev/urandom > $T.flash
cp $T.flash $T.pflash; truncate -s 64M $T.pflash
timeout 150 qemu-system-arm -M virt,gic-version=2 -cpu cortex-a7 -m 32M -nographic -no-reboot \
  -global virtio-mmio.force-legacy=false \
  -drive if=pflash,unit=1,file=$T.pflash,format=raw,readonly=on \
  -netdev user,id=n,net=192.168.0.0/24,host=192.168.0.2,hostfwd=tcp:127.0.0.1:8080-192.168.0.1:80 \
  -device virtio-net-device,netdev=n,bus=virtio-mmio-bus.0 \
  -device loader,file=$X/zImage,addr=0x41000000,force-raw=on \
  -device loader,file=$X/mt7626-a8-backup-32m-qemu.dtb,addr=0x40f00000,force-raw=on \
  -device loader,file=$T.shim,addr=0x40e00000,force-raw=on,cpu-num=0 > $T.raw 2>&1 < /dev/null &
Q=$!
python3 -I /w/src/kernel/test/backup_client.py http $T.flash $T.log.txt || echo "CLIENT FAILED"
kill $Q || true
cmp -n 4194304 $T.flash $T.pflash && echo "flash unchanged"
echo "power faults: $(grep -a -c HANG $T.raw)"
grep -a "Kernel code\|Kernel data\|System RAM\|MemTotal\|MemFree\|MemAvail" $T.log.txt
grep -a "WARN\|Oops\|panic" $T.raw | head -5; true
