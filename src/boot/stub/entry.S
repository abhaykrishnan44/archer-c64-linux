/* SPDX-License-Identifier: GPL-2.0-only */
/*
 * Archer A8 boot stub: entry from the factory U-Boot and hand-off to Linux.
 *
 * The factory U-Boot "jmpaddr" command unpacks this file (LZMA in a uImage) to
 * its load address and calls it like a C function: SVC mode, IRQs off, a valid
 * stack, r9 = U-Boot global data, I-cache on, MMU and D-cache usually on.
 */
	.syntax unified
	.arch	armv7-a
	.arm

	.section .text.entry, "ax", %progbits
	.global	_start
_start:
	b	1f
	.word	0			/* reserved */
	.global	a8_desc
a8_desc:				/* offset 8, see desc.h */
	.word	0x54423841, 1, 0, 0, 0
	.word	0, 0, 0, 0
	.word	0, 0, 0, 0
1:	push	{r4-r12, lr}
	mov	r0, lr			/* an address inside the running U-Boot */
	bl	stub_main
	pop	{r4-r12, pc}		/* only reached if the stub gives up */

/*
 * void __noreturn enter_linux(u32 kernel, u32 dtb)
 *
 * Linux wants: MMU off, D-cache off, IRQ/FIQ off, SVC mode,
 * r0 = 0, r1 = machine id (unused with a DTB), r2 = DTB address.
 */
	.section .text.enter_linux, "ax", %progbits
	.global	enter_linux
enter_linux:
	cpsid	aif, #0x13
	mov	r12, r0			/* kernel */
	mov	lr, r1			/* dtb */
	dsb

	/* Stop allocating D-cache lines first. No memory access from here on
	 * until the caches are clean, so nothing can miss a dirty line. */
	mrc	p15, 0, r0, c1, c0, 0
	bic	r0, r0, #(1 << 2)	/* C */
	mcr	p15, 0, r0, c1, c0, 0
	isb

	/* Clean+invalidate every data/unified level to the point of coherency */
	mrc	p15, 1, r0, c0, c0, 1	/* CLIDR */
	ubfx	r3, r0, #24, #3		/* r3 = LoC */
	mov	r10, #0			/* r10 = level */
.Llevel:
	cmp	r10, r3
	bhs	.Lclean
	add	r1, r10, r10, lsl #1
	lsr	r1, r0, r1
	and	r1, r1, #7
	cmp	r1, #2			/* has a data or unified cache? */
	blo	.Lnext
	lsl	r2, r10, #1
	mcr	p15, 2, r2, c0, c0, 0	/* CSSELR */
	isb
	mrc	p15, 1, r1, c0, c0, 0	/* CCSIDR */
	and	r4, r1, #7
	add	r4, r4, #4		/* r4 = set shift */
	ubfx	r5, r1, #3, #10		/* r5 = ways - 1 */
	ubfx	r6, r1, #13, #15	/* r6 = sets - 1 */
	clz	r7, r5			/* r7 = way shift (32 if direct mapped) */
.Lset:
	mov	r8, r5
.Lway:
	orr	r11, r2, r6, lsl r4
	orr	r11, r11, r8, lsl r7
	mcr	p15, 0, r11, c7, c14, 2	/* DCCISW */
	subs	r8, r8, #1
	bpl	.Lway
	subs	r6, r6, #1
	bpl	.Lset
	dsb
.Lnext:
	add	r10, r10, #1
	b	.Llevel
.Lclean:
	mov	r1, #0
	mcr	p15, 2, r1, c0, c0, 0	/* CSSELR back to L1 data */
	dsb
	isb

	/* MMU, I-cache and branch predictor off (RAM is identity mapped) */
	mrc	p15, 0, r0, c1, c0, 0
	bic	r0, r0, #(1 << 0)	/* M */
	bic	r0, r0, #(1 << 11)	/* Z */
	bic	r0, r0, #(1 << 12)	/* I */
	bic	r0, r0, #(1 << 13)	/* V: low vectors */
	mcr	p15, 0, r0, c1, c0, 0
	isb
	mcr	p15, 0, r1, c8, c7, 0	/* TLBIALL */
	mcr	p15, 0, r1, c7, c5, 0	/* ICIALLU */
	mcr	p15, 0, r1, c7, c5, 6	/* BPIALL */
	dsb
	isb

#ifndef PLAT_QEMU
	/* Cortex-A7 caches only work with ACTLR.SMP set. The factory SPL sets
	 * it; a uniprocessor kernel never would, so make sure. */
	mrc	p15, 0, r0, c1, c0, 1
	tst	r0, #(1 << 6)
	orreq	r0, r0, #(1 << 6)
	mcreq	p15, 0, r0, c1, c0, 1
	isb
#endif
	mov	r0, #0
	mvn	r1, #0
	mov	r2, lr
	bx	r12
