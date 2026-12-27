/* SPDX-License-Identifier: GPL-2.0-only */
/* The only board knowledge in the stub. PLAT_QEMU is for the emulator test. */
#ifndef A8_PLAT_H
#define A8_PLAT_H

#ifdef PLAT_QEMU		/* qemu-system-arm -M virt */
#define UART_TX		0x09000000u
#define UART_STAT	0x09000018u
#define UART_READY(v)	(!((v) & 0x20u))
#define RAM_END		0x50000000u
#define HAVE_RGU	0
#else				/* MT7626 */
#define UART_TX		0x11002000u
#define UART_STAT	0x11002014u
#define UART_READY(v)	((v) & 0x20u)
#define RAM_END		0x42000000u	/* 32 MiB; also correct on a 64 MiB unit,
					 * because U-Boot is built for 32 MiB */
#define HAVE_RGU	1
#endif

/*
 * GPIO 60 = reset of the RTL8367S switch, active low. Registers from the GPL
 * U-Boot (asm/arch-leopard/gpio.h, gpio.c), same layout in Linux
 * pinctrl-mt7629.c. +4 sets bits, +8 clears bits, so other pins are untouched.
 */
#define GPIO_BASE	0x10217000u
#define GPIO_DIR_SET	(GPIO_BASE + 0x014u)	/* pins 32..63, 1 = output */
#define GPIO_OUT_SET	(GPIO_BASE + 0x114u)
#define GPIO_OUT_CLR	(GPIO_BASE + 0x118u)
#define GPIO_MODE_56_63	(GPIO_BASE + 0x370u)	/* 4 bits per pin, 0 = GPIO */
#define SW_RESET_BIT	(1u << (60 - 32))
#define SW_RESET_MODE	(0xfu << ((60 - 56) * 4))

/* Reset/watchdog block, values from the GPL U-Boot (wdt.h) */
#define RGU_BASE	0x10212000u
#define RGU_MODE	(RGU_BASE + 0x00u)
#define RGU_LENGTH	(RGU_BASE + 0x04u)
#define RGU_RESTART	(RGU_BASE + 0x08u)
#define RGU_SWRST	(RGU_BASE + 0x14u)
#define RGU_NONRST2	(RGU_BASE + 0x24u)	/* attempt counter lives here */

#define RGU_MODE_KEY	0x22000000u
#define RGU_MODE_EN	0x01u
#define RGU_MODE_EXTEN	0x04u
#define RGU_MODE_IRQ	0x08u
#define RGU_MODE_DUAL	0x40u
#define RGU_LENGTH_KEY	0x08u
#define RGU_RESTART_KEY	0x1971u
#define RGU_SWRST_KEY	0x1209u
#endif
