/* SPDX-License-Identifier: GPL-2.0-only */
/*
 * Archer A8 diagnostic boot stub. It never writes to flash and has no code that
 * could; flash is only read, through the memory window at 0x30000000.
 *
 * The factory U-Boot that called us is still in RAM, with a web server that is
 * known to work on the A8 it was tried on. That server finds its pages in a linked
 * list { next, name, data, length }. We append our own entries and start it with
 * its console command "httpd", so the factory's own network code hands out:
 *	/log.txt	what we and Linux saw
 *	/unit.bin	last 8 KiB of the flash (MAC, PIN, radio calibration)
 *	/boot.bin	the factory boot loader
 *	/flash.bin	the whole flash
 * Its upload page keeps working, so the next image needs no reset button.
 *
 * Start 1 (no marker): the page, and a marker is left behind.
 * Next warm restart, marker found: a test of our Linux, under the watchdog.
 * Then again the page, with the log. If the marker does not survive a restart,
 * Linux is never started and the page always comes.
 *
 * Built with LINUX_FIRST the order is: Linux, then after a failed run the page.
 *
 * Built with ROUTER (the stub of the router firmware): Linux at every start. Linux
 * clears the marker when it restarts on purpose (drivers/soc/mediatek/a8_ramlog.c).
 * After a panic, a hang or a watchdog restart the marker is still there, and this
 * start shows the page with the log instead; the start after that is Linux again.
 * A firmware that has run well for ten minutes is trusted more: Linux sets PROVEN,
 * and then a crash starts Linux again. Only the fourth crash in a row, each before
 * ten good minutes, leads to the page, where the router waits for somebody.
 * No cable pulses: the switch stays in reset, as the A8's factory loader left it.
 */
#include "desc.h"
#include "plat.h"

extern const struct a8_desc a8_desc;
void enter_linux(u32 kernel, u32 dtb) __attribute__((noreturn));

typedef int (*cmd_fn)(void *cmdtp, int flag, int argc, char *const argv[]);
typedef unsigned short u16;

#define FLASH		0x30000000u
#define FLASH_SIZE	0x00400000u

/* RAM that neither U-Boot, the upload buffer nor Linux uses; kept over a warm
 * restart if the memory keeps its content */
#define KEEP		0x41a00000u
#define NOTES		(KEEP + 0x100)		/* our own text */
#ifdef ROUTER			/* 128 KiB, same numbers in the device tree */
#define NOTES_END	(KEEP + 0x4000)
#define KLOG		(KEEP + 0x4000)
#define KLOG_END	(KEEP + 0x20000)
#define NOTES_SPARE	0x1000
#else
#define NOTES_END	(KEEP + 0x10000)
#define KLOG		(KEEP + 0x10000)	/* text of the Linux console */
#define KLOG_END	(KEEP + 0x100000)
#define NOTES_SPARE	0x4000
#endif

/* copies for the web server, each behind an HTTP header */
#define WEB_LIST	0x40700000u
#define WEB_LOG		0x40710000u
#define WEB_UNIT	0x40840000u
#define WEB_BOOT	0x40850000u
#define WEB_FLASH	0x40880000u

#ifndef LINUX_FIRST
#ifdef ROUTER
#define LINUX_FIRST	1
#else
#define LINUX_FIRST	0
#endif
#endif

#define TAG		0xa8d00000u		/* | state << 16 | Linux progress */
#define ARMED		1u
#define RAN		2u
#define AGAIN		4u	/* + tries left: Linux, started after a crash */
#define TRIES		2u	/* after the first one */
#define PROVEN		8u	/* set by Linux, drivers/soc/mediatek/a8_ramlog.c */

#define GPT4		0x10004048u		/* U-Boot's 10 MHz counter */
#define TICKS_MS	10000u
#define SCP_STA		0x1000660cu
#define SCP_STA2	0x10006610u
#define SCP_ETH		(1u << 24)
#define MDIO		0x1b110004u
#define SW		29u

struct keep { u32 magic, state, check, notes; };
#define K		((volatile struct keep *)KEEP)
#define KEEP_MAGIC	0xa8d1a600u

static inline u32 rd(u32 a) { return *(volatile u32 *)a; }
static inline void wr(u32 v, u32 a) { *(volatile u32 *)a = v; }

/* ------------------------------------------------------------- text */
static void putch(u32 c)
{
	u32 n = 200000;

	while (!UART_READY(rd(UART_STAT)) && --n)
		;
	wr(c, UART_TX);
}

static void putc1(char c)
{
	if (c == '\n')
		putch('\r');
	putch((u8)c);
	if (K->notes < NOTES_END - NOTES - 1) {
		*(volatile char *)(NOTES + K->notes) = c;
		K->notes = K->notes + 1;
	}
}

static void puts(const char *s)
{
	while (*s)
		putc1(*s++);
}

static void hex(u32 v, int digits)
{
	while (digits--)
		putc1("0123456789abcdef"[(v >> (4 * digits)) & 15]);
}

static void say(const char *s, u32 v)
{
	puts(s);
	hex(v, 8);
	putc1('\n');
}

/* -------------------------------------------------- time and watchdog */
static void wdt_kick(void) { wr(RGU_RESTART_KEY, RGU_RESTART); }

static void wdt_off(void)
{
	wr((rd(RGU_MODE) & 0xffu & ~RGU_MODE_EN) | RGU_MODE_KEY, RGU_MODE);
}

static void wdt_on(u32 seconds)
{
	u32 m = rd(RGU_MODE) & 0xffu & ~(RGU_MODE_IRQ | RGU_MODE_DUAL);

	wr(((seconds * 64) << 5) | RGU_LENGTH_KEY, RGU_LENGTH);
	wr(m | RGU_MODE_KEY | RGU_MODE_EXTEN | RGU_MODE_EN, RGU_MODE);
	wdt_kick();
}

static void keep_it(void);

static void restart(void)
{
	keep_it();
	wdt_kick();
	wr((rd(RGU_MODE) & 0xffu) | RGU_MODE_KEY | RGU_MODE_EXTEN, RGU_MODE);
	wr(RGU_SWRST_KEY, RGU_SWRST);
	for (;;)
		;
}

/* Power light: GPIO 59, low = lit (seen blinking under Linux on an A8 v1.6). */
#define LED_BIT		(1u << (59 - 32))

static void led(u32 on)
{
	wr(LED_BIT, GPIO_DIR_SET);
	wr(rd(GPIO_MODE_56_63) & ~(0xfu << 12), GPIO_MODE_56_63);
	wr(LED_BIT, on ? GPIO_OUT_CLR : GPIO_OUT_SET);
}

/* The light flickers while the stub works with the cable link. */
/* bounded even if the counter stands still: a register read takes > 25 ns */
static void delay(u32 ms)
{
	u32 t, n;

	while (ms--) {
		t = rd(GPT4);
		for (n = 0; rd(GPT4) - t < TICKS_MS && n < 40000; n++)
			;
		if (!(ms & 127)) {
			wdt_kick();
			led(ms >> 7 & 1);
		}
	}
}

/* ------------------------------------------------------ marker, state */
static u32 state_get(void)
{
	u32 v = rd(RGU_NONRST2);

	say("marker register: ", v);
	puts("marker in RAM: ");
	if (K->magic == KEEP_MAGIC && K->check == ~K->state)
		say("", K->state);
	else
		puts("none\n");
	if ((v & 0xfff00000u) == TAG)
		return (v >> 16) & 15;
	if (K->magic == KEEP_MAGIC && K->check == ~K->state)
		return K->state;
	return 0;
}

/* The data cache is on. Push the text and the marker out to the memory chip,
 * otherwise a restart loses them. */
static void keep_it(void)
{
	u32 a;

	for (a = KEEP; a < NOTES + K->notes + 64; a += 32)
		__asm__ volatile("mcr p15, 0, %0, c7, c14, 1" : : "r"(a));
	__asm__ volatile("dsb");
}

static void state_set(u32 s)
{
	K->state = s;
	K->check = ~s;
	K->magic = KEEP_MAGIC;
	wr(TAG | s << 16, RGU_NONRST2);
	keep_it();
}

/* ------------------------------------------------- switch, as U-Boot */
static u32 mdio(u32 write, u32 phy, u32 reg, u32 val)
{
	u32 cmd = reg << 25 | phy << 20 | (write ? 1u : 2u) << 18 | 1u << 16 | val, n;

	for (n = 0; rd(MDIO) >> 31 && n < 40000; n++)
		;
	wr(cmd, MDIO);
	wr(cmd | 1u << 31, MDIO);
	for (n = 0; rd(MDIO) >> 31 && n < 40000; n++)
		;
	return n < 40000 ? rd(MDIO) & 0xffffu : 0xdeadu;
}

static u32 sw_rd(u32 phy, u32 reg)
{
	mdio(1, phy, 31, 0x000e);
	mdio(1, phy, 23, reg);
	mdio(1, phy, 21, 1);
	return mdio(0, phy, 25, 0);
}

static void sw_wr(u32 reg, u32 val)
{
	mdio(1, SW, 31, 0x000e);
	mdio(1, SW, 23, reg);
	mdio(1, SW, 24, val);
	mdio(1, SW, 21, 3);
}

static u32 phy_op(u32 phy, u32 reg, u32 write, u32 val)
{
	u32 ocp = 0xa400 + 2 * reg, n;

	for (n = 0; sw_rd(SW, 0x1f01) && n < 100; n++)
		;
	sw_wr(0x1d15, (sw_rd(SW, 0x1d15) & ~0x0fc0u) | (ocp & 0xfc00) >> 4);
	if (write)
		sw_wr(0x1f03, val);
	sw_wr(0x1f02, 0x2000 | phy << 5 | (ocp >> 1 & 0x1f) | (ocp >> 6 & 0xf) << 8);
	sw_wr(0x1f00, write ? 3 : 1);
	for (n = 0; sw_rd(SW, 0x1f01) && n < 100; n++)
		;
	return write ? 0 : sw_rd(SW, 0x1f04);
}

static void reset_pin(u32 low)
{
	if (low) {
		wr(SW_RESET_BIT, GPIO_OUT_CLR);
		wr(SW_RESET_BIT, GPIO_DIR_SET);
		wr(rd(GPIO_MODE_56_63) & ~SW_RESET_MODE, GPIO_MODE_56_63);
	} else {
		wr(SW_RESET_BIT, GPIO_OUT_SET);
	}
}

static void phys(u32 on)
{
	u32 p;

	for (p = 0; p < 5; p++)
		phy_op(p, 0, 1, on ? 0x1340 : 0x1940);
}

static void bmsr(void)
{
	u32 p;

	puts("PHY status, ports 0-4 (bit 2 = link):");
	for (p = 0; p < 5; p++) {
		phy_op(p, 1, 0, 0);		/* latched low: read twice */
		putc1(' ');
		hex(phy_op(p, 1, 0, 0), 4);
	}
	putc1('\n');
}

/* Reset the switch and find it. 1 = it answered with a known-looking id. */
static u32 switch_start(void)
{
	u32 p, id = 0;

	if (!(rd(SCP_STA) & rd(SCP_STA2) & SCP_ETH)) {
		puts("Ethernet block has no power, switch not touched\n");
		return 0;
	}
	reset_pin(1);
	delay(50);
	reset_pin(0);
	/* does an untouched switch give a link by itself? */
	delay(1000);
	puts("switch reset with GPIO 60; id with U-Boot's method:\n");
	say(" MDIO register before: ", rd(MDIO));
	for (p = 0; p < 32; p++) {
		u32 a, b;

		mdio(1, p, 31, 0x000e);
		mdio(1, p, 23, 0x13c2);
		mdio(1, p, 24, 0x0249);
		mdio(1, p, 21, 3);
		a = sw_rd(p, 0x1300);
		b = sw_rd(p, 0x1301);
		if (p == SW)
			id = a;
		if (p != SW && (a == 0xffff || !a) && (b == 0xffff || !b))
			continue;
		puts(" address ");
		hex(p, 2);
		puts(": id ");
		hex(a, 4);
		puts(" version ");
		hex(b, 4);
		puts(" plain ids ");
		hex(mdio(0, p, 2, 0), 4);
		putc1(' ');
		hex(mdio(0, p, 3, 0), 4);
		putc1('\n');
	}
	if (!id || id == 0xffff || id == 0xdead)
		return 0;
	sw_wr(0x13c2, 0);
	sw_wr(0x13c0, 0x0249);
	puts(" chip option ");
	hex(sw_rd(SW, 0x13c1), 4);
	sw_wr(0x13c0, 0);
	puts(", PHY power register 130f ");
	hex(sw_rd(SW, 0x130f), 4);
	putc1('\n');
	delay(5000);
	puts("6 s after the reset, nothing configured: ");
	bmsr();
	return 1;
}

/* Cable link as a signal: n times up for 6 s and down for 4 s, then up. */
static void pulses(u32 n)
{
	sw_wr(0x130f, sw_rd(SW, 0x130f) & ~0x20u);
	phys(0);
	delay(4000);
	while (n--) {
		phys(1);
		delay(6000);
		puts("link pulse: ");
		bmsr();
		phys(0);
		delay(4000);
	}
	phys(1);
	delay(6000);
}

/* Without a working switch driver the reset pin is the only signal left. */
static void pin_pulses(u32 n)
{
	while (n--) {
		reset_pin(0);
		delay(6000);
		reset_pin(1);
		delay(4000);
	}
	reset_pin(0);
}

/* ------------------------------------------------- the factory's server */
static u32 same(u32 p, const char *s)
{
	do {
		if (*(volatile u8 *)p++ != (u8)*s)
			return 0;
	} while (*s++);
	return 1;
}

/* The running copy of U-Boot is the one around our caller, see the normal stub. */
static u32 lo_of(u32 caller) { return (caller & ~0xfffu) - 0x20000u; }
static u32 hi_of(u32 caller)
{
	u32 hi = lo_of(caller) + 0x80000u;

	return hi > RAM_END - 32 ? RAM_END - 32 : hi;
}

/* a word in the running copy that points at this string; from = start there */
static u32 word_for(const char *name, u32 lo, u32 hi, u32 from)
{
	u32 p, q;

	for (p = lo; p < hi; p++) {
		if (!same(p, name) || ((volatile u8 *)p)[-1])
			continue;
		for (q = from; q < hi; q += 4)
			if (rd(q) == p)
				return q;
	}
	return 0;
}

static u32 is_file(u32 f, u32 lo, u32 hi)
{
	return !(f & 3) && f >= lo && f < hi && rd(f + 4) >= lo && rd(f + 4) < hi &&
	       *(volatile u8 *)rd(f + 4) == '/' && rd(f + 8) >= lo && rd(f + 8) < hi &&
	       rd(f + 12) - 1 < 0x40000;
}

/* last entry of the page list, 0 = not recognised */
static u32 page_list(u32 lo, u32 hi)
{
	static const char *const names[] = { "/index.html", "/404.html", "/fail.html" };
	u32 i, f, n, at;

	for (i = 0; i < 3; i++) {
		for (at = lo; (at = word_for(names[i], lo, hi, at)); at += 4) {
			f = at - 4;
			for (n = 0; n < 32 && is_file(f, lo, hi); n++) {
				if (!rd(f))
					return f;
				f = rd(f);
			}
		}
	}
	return 0;
}

static u32 text(u32 to, const char *s)
{
	while (*s)
		*(volatile u8 *)to++ = (u8)*s++;
	return to;
}

static u32 number(u32 to, u32 v)
{
	char d[11];
	u32 n = 10;

	d[10] = 0;
	do {
		d[--n] = '0' + v % 10;
		v /= 10;
	} while (v);
	return text(to, d + n);
}

/* HTTP header; the data has to follow it at once */
static u32 head(u32 to, const char *type, u32 len)
{
	to = text(to, "HTTP/1.0 200 OK\r\nServer: a8\r\nContent-Type: ");
	to = text(to, type);
	to = text(to, "\r\nContent-Length: ");
	to = number(to, len);
	return text(to, "\r\nConnection: close\r\n\r\n");
}

static u32 copy(u32 to, u32 from, u32 len)
{
	while (len && (from & 3)) {
		*(volatile u8 *)to++ = *(volatile u8 *)from++;
		len--;
	}
	/* 32-bit reads: the flash window is slow. Bytes out: any alignment. */
	for (; len >= 4; len -= 4, from += 4) {
		u32 v = rd(from), i;

		if (!(len & 0xffff))
			wdt_kick();

		for (i = 0; i < 4; i++, v >>= 8)
			*(volatile u8 *)to++ = (u8)v;
	}
	while (len--)
		*(volatile u8 *)to++ = *(volatile u8 *)from++;
	return to;
}

static u32 crc32(u32 p, u32 n)
{
	u32 crc = ~0u, k;

	while (n--) {
		if (!(n & 0xffff))
			wdt_kick();
		crc ^= *(volatile u8 *)p++;
		for (k = 0; k < 8; k++)
			crc = (crc >> 1) ^ (0xedb88320u & -(crc & 1));
	}
	return ~crc;
}

static u32 differs(u32 at, u32 from, u32 len)
{
	u32 n = 0, i, v;

	for (; len; len -= 4, from += 4) {
		v = rd(from);
		for (i = 0; i < 4 && *(volatile u8 *)(at + i) == (u8)(v >> (8 * i)); i++)
			;
		n += i < 4;
		at += 4;
		if (!(len & 0xffff))
			wdt_kick();
	}
	return n;
}

static void add(u32 *tail, u32 *slot, const char *name, u32 data, u32 end)
{
	u32 f = *slot, s = f + 16;

	*slot = text(s, name);
	*(volatile u8 *)*slot = 0;
	*slot = (*slot + 4) & ~3u;
	wr(0, f);
	wr(s, f + 4);
	wr(data, f + 8);
	wr(end - data, f + 12);
	wr(f, *tail);			/* last: the list is valid at every moment */
	*tail = f;
}

static void put_file(u32 *tail, u32 *slot, const char *name, u32 at, u32 from, u32 len)
{
	add(tail, slot, name, at, copy(head(at, "application/octet-stream", len), from, len));
}

static u32 klog_len(void)
{
	u32 p = KLOG;

	while (p < KLOG_END && *(volatile u8 *)p)
		p++;
	return p - KLOG;
}

/* Returns only if the factory's server cannot be used. */
static void web(u32 caller)
{
	static const char name[] = "httpd";
	u32 lo = lo_of(caller), hi = hi_of(caller), q, tail, slot = WEB_LIST, len, kl, p;
	char *argv[2] = { (char *)name, 0 };
	cmd_fn fn = 0;

	for (q = lo; (q = word_for(name, lo, hi, q)); q += 4)
		if (rd(q + 4) - 1 < 64 && rd(q + 8) <= 1 && !(rd(q + 12) & 3) &&
		    rd(q + 12) >= lo && rd(q + 12) < hi) {
			fn = (cmd_fn)rd(q + 12);
			break;
		}
	say("factory command httpd: ", (u32)fn);
	if (!fn)
		return;
	tail = page_list(lo, hi);
	say("factory page list, last entry: ", tail);
	if (tail) {
		u32 a = head(WEB_FLASH, "application/octet-stream", FLASH_SIZE);

		copy(a, FLASH, FLASH_SIZE);
		say("words that differ in a second read: ", differs(a, FLASH, FLASH_SIZE));
		wdt_kick();
		put_file(&tail, &slot, "/unit.bin", WEB_UNIT, FLASH + 0x3fe000, 0x2000);
		put_file(&tail, &slot, "/boot.bin", WEB_BOOT, FLASH, 0x25000);
		add(&tail, &slot, "/flash.bin", WEB_FLASH, a + FLASH_SIZE);
		puts("pages added: /log.txt /unit.bin /boot.bin /flash.bin\n");
		len = K->notes;
		kl = klog_len();
		p = head(WEB_LOG, "text/plain", len + kl);
		p = copy(p, NOTES, len);
		add(&tail, &slot, "/log.txt", WEB_LOG, copy(p, KLOG, kl));
	}
	keep_it();
	wdt_off();			/* the factory server does not feed it */
	fn((void *)q, 0, 1, argv);
}

/* ------------------------------------------------------------ Linux */
static u32 load(const struct a8_seg *s)
{
	u32 try, i;

	for (try = 0; try < 3; try++) {
		for (i = 0; i < s->len; i += 4)
			wr(rd(s->src + i), s->dst + i);
		wdt_kick();
		if (crc32(s->dst, s->len) == s->crc)
			return 1;
		puts("copy error\n");
	}
	return 0;
}

#ifdef ROUTER
/* End of the newest text: before "\n<<<< newest", or else at the first zero */
static u32 klog_end(void)
{
	u32 p;

	for (p = KLOG; p < KLOG_END - 8 && *(volatile u8 *)p; p++)
		if (*(volatile u8 *)p == '<' && *(volatile u8 *)(p + 1) == '<' &&
		    *(volatile u8 *)(p + 3) == '<' && *(volatile u8 *)(p + 5) == 'n' &&
		    *(volatile u8 *)(p + 7) == 'w')
			break;
	return p - KLOG;
}
#endif

static void linux_test(const struct a8_desc *d)
{
	u32 p;

	wdt_on(31);
	puts("\n== test of Linux\n");
#ifndef ROUTER
	if (switch_start())
		pulses(2);
	else
		pin_pulses(3);
	bmsr();
#endif
	if (!load(&d->kernel) || !load(&d->dtb) ||
	    rd(d->kernel.dst + 0x24) != 0x016f2818u || rd(d->dtb.dst) != 0xedfe0dd0u) {
		puts("kernel or device tree is damaged\n");
		return;
	}
	/* started after a crash: Linux saves the old text, then clears it itself */
	for (p = KLOG; p < KLOG_END && !(rd(RGU_NONRST2) & 0xffffu); p += 4)
		wr(0, p);
	led(1);
	puts("starting Linux, watchdog 31 s\n\n== console of Linux\n");
	wdt_on(31);
	enter_linux(d->kernel.dst, d->dtb.dst);
}

static void registers(void)
{
	static const u32 r[] = {
		RGU_MODE, RGU_LENGTH, RGU_BASE + 0x0c, RGU_BASE + 0x10, RGU_BASE + 0x18,
		RGU_BASE + 0x20, RGU_NONRST2, 0x10006000, 0x100062e0, SCP_STA, SCP_STA2,
		0x10000220, 0x10000228, 0x10217000, 0x10217010, 0x10217100, 0x10217110,
		0x10217200, 0x10217210, 0x10217320, 0x10217360, GPIO_MODE_56_63, GPT4,
	};
	u32 i, v;

	for (i = 0; i < sizeof(r) / sizeof(r[0]); i++) {
		putc1(' ');
		hex(r[i], 8);
		say(": ", rd(r[i]));
	}
	__asm__ volatile("mrc p15, 0, %0, c14, c0, 0" : "=r"(v));
	say(" CNTFRQ: ", v);
	__asm__ volatile("mrc p15, 0, %0, c1, c0, 1" : "=r"(v));
	say(" ACTLR: ", v);
	/* without an FPU the enable bits for cp10/cp11 cannot be set */
	__asm__ volatile("mrc p15, 0, %0, c1, c0, 2" : "=r"(i));
	__asm__ volatile("mcr p15, 0, %0, c1, c0, 2\n isb" : : "r"(i | 0xf00000u));
	__asm__ volatile("mrc p15, 0, %0, c1, c0, 2" : "=r"(v));
	__asm__ volatile("mcr p15, 0, %0, c1, c0, 2\n isb" : : "r"(i));
	puts((v & 0xf00000u) ? " this CPU has an FPU, CPACR " : " this CPU has no FPU, CPACR ");
	say("", v);
}

void stub_main(u32 caller)
{
	/* volatile: the packer fills this in after compilation */
	const struct a8_desc *d = &a8_desc;
	u32 s, n;

	__asm__ volatile("" : "+r"(d) : : "memory");
#ifdef ROUTER
	/* The factory loader already holds the switch in reset. Say it again, so
	 * that WAN and LAN stay apart whatever a warm restart left behind. If the
	 * page is needed, the factory server gives the switch its own reset pulse. */
	reset_pin(1);
#endif
	wdt_on(31);			/* first act: a hang ends in a restart */
	if (K->magic != KEEP_MAGIC || K->check != ~K->state ||
	    K->notes >= NOTES_END - NOTES - NOTES_SPARE) {
		K->notes = 0;
		wr(0, KLOG);
	}
	puts("\n==== Archer A8 diagnostic stub 2\n");
	s = state_get();
	say("called from ", caller);
	registers();
	/* LINUX_FIRST: also without a marker, so at every power-on */
	if ((s == ARMED || (LINUX_FIRST && s != RAN && s != AGAIN)) && d->magic == A8_DESC_MAGIC && d->kernel.len && d->dtb.len) {
#ifdef ROUTER
		if (s == PROVEN || (s > AGAIN && s <= AGAIN + TRIES)) {
			puts("crash, but this firmware is proven: Linux again\n");
			/* Linux saves the end of the old text, which is found
			 * by the low half of the register */
			n = rd(RGU_NONRST2) & 0xffffu;
			if (!n)		/* the watchdog clears it */
				n = klog_end() >> 4;
			state_set(s == PROVEN ? AGAIN + TRIES : s - 1);
			wr(rd(RGU_NONRST2) | n, RGU_NONRST2);
		} else
#endif
		state_set(RAN);		/* before the risk: next start is the page */
		linux_test(d);
#ifdef ROUTER
		s = 0;			/* damaged image: the page, right now */
#else
		restart();
#endif
	}
	if (s == RAN || s == AGAIN)
		say("back after the test; Linux console bytes, by the register: ",
		    (rd(RGU_NONRST2) & 0xffffu) << 4);
	state_set(LINUX_FIRST ? 0 : ARMED);
	web(caller);

	/* No factory server. Say so with the cable: 4 pulses, long pause. */
	wdt_on(31);
	puts("no factory web server\n");
	n = switch_start();
	for (;;) {
		if (n)
			pulses(4);
		else
			pin_pulses(4);
		delay(20000);
	}
}
