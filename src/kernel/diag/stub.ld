/* SPDX-License-Identifier: GPL-2.0-only */
OUTPUT_ARCH(arm)
ENTRY(_start)
SECTIONS
{
	. = STUB_ADDR;
	.text : { KEEP(*(.text.entry)) *(.text*) *(.rodata*) }
	.data : { *(.data*) }
	.bss : { *(.bss*) *(COMMON) }
	/DISCARD/ : { *(.comment) *(.note*) *(.ARM.*) }
	ASSERT(SIZEOF(.data) + SIZEOF(.bss) == 0, "stub must have no writable data")
	ASSERT(SIZEOF(.text) <= 0x4000, "stub too large")
}
