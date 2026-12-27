/* SPDX-License-Identifier: GPL-2.0-only */
/* Plays the factory U-Boot for the QEMU test: identity map, MMU and caches on,
 * valid stack, interrupts off, then calls the stub like "jmpaddr" does. */
	.syntax unified
	.arch armv7-a
	.arm
	.global _start
_start:
	cpsid	aif, #0x13
	ldr	r0, =0x4f000000		/* page table */
	ldr	r1, =0x00000c0e		/* section, cacheable, full access */
	mov	r2, #0
1:	mov	r3, r2, lsl #20
	orr	r3, r3, r1
	cmp	r2, #0x400		/* below 0x40000000: strongly ordered */
	bichs	r4, r3, #0
	biclo	r4, r3, #0xc
	str	r4, [r0, r2, lsl #2]
	add	r2, r2, #1
	cmp	r2, #0x1000
	blo	1b
	dsb
	mcr	p15, 0, r0, c2, c0, 0
	mov	r3, #0
	mcr	p15, 0, r3, c2, c0, 2
	mvn	r3, #0
	mcr	p15, 0, r3, c3, c0, 0
	mov	r3, #0
	mcr	p15, 0, r3, c8, c7, 0
	dsb
	isb
	mrc	p15, 0, r3, c1, c0, 0
	orr	r3, r3, #0x1000
	orr	r3, r3, #0x800
	orr	r3, r3, #5
	mcr	p15, 0, r3, c1, c0, 0
	isb
	ldr	sp, =0x4e000000
	ldr	r3, =0x41c00000
	blx	r3
2:	b	2b
