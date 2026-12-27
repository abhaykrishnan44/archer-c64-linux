/* SPDX-License-Identifier: GPL-2.0-only */
/*
 * Boot descriptor. It lives at byte 8 of the stub binary and is filled in by
 * tools/a8img.py. All fields are little endian (native).
 */
#ifndef A8_DESC_H
#define A8_DESC_H

typedef unsigned int u32;
typedef unsigned char u8;

#define A8_DESC_MAGIC	0x54423841u	/* "A8BT" */
#define A8_DESC_VERSION	1u

/* flags */
#define A8_F_WATCHDOG	0x1u	/* start the hardware watchdog before Linux */
#define A8_F_ATTEMPTS	0x2u	/* count failed starts, then open web recovery */

struct a8_seg {
	u32 src;		/* absolute address in the NOR window */
	u32 len;		/* bytes; the stub copies len rounded up to 4 */
	u32 dst;		/* RAM address, 4-byte aligned */
	u32 crc;		/* CRC-32 (zlib) of len bytes */
};

struct a8_desc {
	u32 magic;
	u32 version;
	u32 flags;
	u32 wdt_seconds;	/* 1..31 */
	u32 max_attempts;	/* 1..15 */
	struct a8_seg kernel;	/* ARM zImage */
	struct a8_seg dtb;
};
#endif
