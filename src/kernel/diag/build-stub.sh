#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-only
# In the container: compile the diagnostic stub.
set -e
S=/w/src/kernel/diag; B=/w/build/diag; X=arm-linux-gnueabi-
F="-Os -Wall -Wextra -Werror -marm -mcpu=cortex-a7 -mfloat-abi=soft -ffreestanding -fno-pic -fno-stack-protector -fno-asynchronous-unwind-tables -fno-tree-loop-distribute-patterns -ffixed-r9 -mno-unaligned-access"
for v in 0 1; do
${X}gcc $F -DLINUX_FIRST=$v -nostdlib -Wl,--defsym=STUB_ADDR=0x41c00000 -Wl,--build-id=none -Wl,-z,noexecstack,-z,max-page-size=4096,--no-warn-rwx-segments -T $S/stub.ld -o $B/diag$v.elf $S/entry.S $S/diag.c -lgcc
${X}objcopy -O binary $B/diag$v.elf $B/diag$v.bin; ls -l $B/diag$v.bin
done
${X}gcc $F -DROUTER -nostdlib -Wl,--defsym=STUB_ADDR=0x41c00000 -Wl,--build-id=none -Wl,-z,noexecstack,-z,max-page-size=4096,--gc-sections,--no-warn-rwx-segments -ffunction-sections -Wno-unused-function -T $S/stub.ld -o $B/router.elf $S/entry.S $S/diag.c -lgcc
${X}objcopy -O binary $B/router.elf $B/router.bin; ls -l $B/router.bin
