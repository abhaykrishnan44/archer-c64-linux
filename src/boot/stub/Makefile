# SPDX-License-Identifier: GPL-2.0-only
# make -> stub.bin         leaves the network switch alone
#         stub-router.bin  same, and holds the switch in reset until Linux runs
#         stub-qemu.bin    emulator test only
CROSS_COMPILE ?= arm-linux-gnueabi-
O ?= /w/build/boot
CFLAGS := -Os -Wall -Wextra -Werror -marm -mcpu=cortex-a7 -mfloat-abi=soft \
	-ffreestanding -fno-pic -fno-stack-protector -fno-asynchronous-unwind-tables \
	-fno-tree-loop-distribute-patterns -fno-builtin -ffixed-r9 -mno-unaligned-access
# 0x41c00000: where the factory U-Boot already unpacks the stock 192 KiB U-Boot
all: $(O)/stub.bin $(O)/stub-router.bin $(O)/stub-qemu.bin

$(O)/stub.elf: ADDR = 0x41c00000
$(O)/stub-router.elf: ADDR = 0x41c00000
$(O)/stub-router.elf: DEFS = -DHOLD_SWITCH=1
$(O)/stub-qemu.elf: ADDR = 0x41c00000
$(O)/stub-qemu.elf: DEFS = -DPLAT_QEMU
$(O)/%.elf: entry.S stub.c stub.ld desc.h plat.h Makefile
	$(CROSS_COMPILE)gcc $(CFLAGS) $(DEFS) -nostdlib -Wl,--defsym=STUB_ADDR=$(ADDR) \
		-Wl,--build-id=none -Wl,-z,noexecstack -Wl,-z,max-page-size=4096 \
		-T stub.ld -o $@ entry.S stub.c -lgcc
$(O)/%.bin: $(O)/%.elf
	$(CROSS_COMPILE)objcopy -O binary $< $@
clean:
	rm -f $(O)/stub*.elf $(O)/stub*.bin
.PRECIOUS: $(O)/%.elf
