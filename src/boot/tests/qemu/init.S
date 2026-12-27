/* SPDX-License-Identifier: GPL-2.0-only
 * Smallest possible PID 1 for the QEMU hand-off test: prints one line and
 * powers the virtual machine off. */
.syntax unified
.arm
.global _start
_start:
	mov	r0, #1
	ldr	r1, =msg
	mov	r2, #(msg_end - msg)
	mov	r7, #4			/* write */
	svc	#0
	mov	r7, #36			/* sync */
	svc	#0
	ldr	r0, =0xfee1dead		/* reboot(..., POWER_OFF) */
	ldr	r1, =672274793
	ldr	r2, =0x4321fedc
	mov	r7, #88
	svc	#0
1:	b	1b
.section .rodata
msg:	.ascii	"\nA8-BOOT-TEST: userspace reached\n"
msg_end:
