/* SPDX-License-Identifier: GPL-2.0-only */
/*
 * Archer A8 boot stub.
 *
 * Replaces the "normal U-Boot" inside IMG0. It copies a zImage and a device
 * tree from the memory mapped NOR flash to RAM, checks them, and starts Linux.
 * It never writes to flash and has no code that could.
 *
 * If the copy is bad, or Linux failed to come up several times in a row, it
 * opens the web recovery page that is already in the factory U-Boot.
 */
#include "desc.h"
#include "plat.h"

extern const struct a8_desc a8_desc;
void enter_linux(u32 kernel, u32 dtb) __attribute__((noreturn));

typedef int (*cmd_fn)(void *cmdtp, int flag, int argc, char *const argv[]);

static inline u32 rd(u32 a) { return *(volatile u32 *)a; }
static inline void wr(u32 v, u32 a) { *(volatile u32 *)a = v; }

static void putch(u32 c)
{
	u32 n = 200000;

	while (!UART_READY(rd(UART_STAT)) && --n)
		;
	wr(c, UART_TX);
}

static void puts(const char *s)
{
	while (*s) {
		if (*s == '\n')
			putch('\r');
		putch((u8)*s++);
	}
}

static u32 crc32(const u8 *p, u32 n)
{
	u32 crc = ~0u, k;

	while (n--) {
		crc ^= *p++;
		for (k = 0; k < 8; k++)
			crc = (crc >> 1) ^ (0xedb88320u & -(crc & 1));
	}
	return ~crc;
}

/* 1 = loaded and verified */
static int load(const struct a8_seg *s)
{
	u32 try, i;

	for (try = 0; try < 3; try++) {
		for (i = 0; i < s->len; i += 4)
			wr(rd(s->src + i), s->dst + i);
		if (crc32((const u8 *)s->dst, s->len) == s->crc)
			return 1;
		puts("A8: copy error\n");
	}
	return 0;
}

#if HAVE_RGU
static void wdt_off(void)
{
	wr((rd(RGU_MODE) & 0xffu & ~RGU_MODE_EN) | RGU_MODE_KEY, RGU_MODE);
}

static void wdt_on(u32 seconds)
{
	u32 m = rd(RGU_MODE) & 0xffu & ~(RGU_MODE_IRQ | RGU_MODE_DUAL);

	wr(((seconds * 64) << 5) | RGU_LENGTH_KEY, RGU_LENGTH);
	wr(m | RGU_MODE_KEY | RGU_MODE_EXTEN | RGU_MODE_EN, RGU_MODE);
	wr(RGU_RESTART_KEY, RGU_RESTART);
}

static void soft_reset(void)
{
	wr(RGU_RESTART_KEY, RGU_RESTART);
	wr((rd(RGU_MODE) & 0xffu) | RGU_MODE_KEY | RGU_MODE_EXTEN, RGU_MODE);
	wr(RGU_SWRST_KEY, RGU_SWRST);
}
#else
static void wdt_off(void) { }
static void wdt_on(u32 seconds) { (void)seconds; }
static void soft_reset(void) { }
#endif

#if HOLD_SWITCH
/*
 * Router images only. A switch without set-up may forward between WAN and LAN,
 * so keep it in reset until Linux takes over. Level first, then direction and
 * mode: the pin is never driven high on the way.
 */
static void switch_hold(void)
{
	u32 m;

	wr(SW_RESET_BIT, GPIO_OUT_CLR);
	wr(SW_RESET_BIT, GPIO_DIR_SET);
	m = rd(GPIO_MODE_56_63);
	if (m & SW_RESET_MODE)
		wr(m & ~SW_RESET_MODE, GPIO_MODE_56_63);
}

/*
 * Before the factory recovery page is called. That page resets the switch by
 * itself (pulse, 1 s wait, set-up); this is only in case some build does not.
 */
static void switch_release(void)
{
	u32 n = 400000;		/* a register read takes > 25 ns: >= 10 ms low */

	while (n--)
		rd(UART_STAT);
	wr(SW_RESET_BIT, GPIO_OUT_SET);
}
#else
static void switch_hold(void) { }
static void switch_release(void) { }
#endif

/*
 * Find a console command of the U-Boot that called us, by name, in its command
 * table { name, maxargs, repeatable, function, usage }. This needs no fixed
 * address, so it does not depend on the exact factory build.
 *
 * U-Boot relocates itself, so a stale copy of the same table is still in RAM
 * at the link address. Only the copy around our caller may be used, hence the
 * narrow window.
 */
static cmd_fn find_cmd(const char *name, u32 caller, void **entry)
{
	u32 lo = (caller & ~0xfffu) - 0x20000u, hi = lo + 0x80000u, p, q, i;

	if (hi > RAM_END - 32)
		hi = RAM_END - 32;

	for (p = lo; p < hi; p++) {
		if (*(const u8 *)p != (u8)name[0] || ((const u8 *)p)[-1])
			continue;
		for (i = 1; name[i] && ((const u8 *)p)[i] == (u8)name[i]; i++)
			;
		if (name[i] || ((const u8 *)p)[i])
			continue;
		for (q = lo; q < hi; q += 4)
			if (rd(q) == p && rd(q + 4) - 1 < 64 && rd(q + 8) <= 1 &&
			    !(rd(q + 12) & 3) && rd(q + 12) >= lo &&
			    rd(q + 12) < hi) {
				*entry = (void *)q;
				return (cmd_fn)rd(q + 12);
			}
	}
	return 0;
}

static void rescue(u32 caller)
{
	static const char name[] = "httpd";
	char *argv[2] = { (char *)name, 0 };
	void *entry;
	cmd_fn fn = find_cmd(name, caller, &entry);

	switch_release();
	if (fn) {
		puts("A8: starting web recovery, http://192.168.0.1\n");
		fn(entry, 0, 1, argv);
	}
	puts("A8: reset\n");
	soft_reset();
}

#define ATTEMPT_TAG	0xa8b70000u

/* 1 = go on, 0 = too many failed starts */
static int count_attempt(u32 max)
{
#if HAVE_RGU
	u32 v = rd(RGU_NONRST2);
	u32 n = (v & 0xffff0000u) == ATTEMPT_TAG ? v & 0xffffu : 0;

	if (n >= max) {
		wr(0, RGU_NONRST2);
		return 0;
	}
	wr(ATTEMPT_TAG | (n + 1), RGU_NONRST2);
#else
	(void)max;
#endif
	return 1;
}

void stub_main(u32 caller)
{
	/* volatile: the packer fills this in after compilation */
	const struct a8_desc *d = &a8_desc;

	switch_hold();		/* first act */
	__asm__ volatile("" : "+r"(d) : : "memory");
	wdt_off();
	puts("\nA8 boot stub 1\n");

	if (d->magic != A8_DESC_MAGIC || d->version != A8_DESC_VERSION ||
	    !d->kernel.len || !d->dtb.len) {
		puts("A8: no boot descriptor\n");
		rescue(caller);
		return;
	}
	if ((d->flags & A8_F_ATTEMPTS) && !count_attempt(d->max_attempts)) {
		puts("A8: Linux did not come up, giving up\n");
		rescue(caller);
		return;
	}
	if (!load(&d->kernel) || !load(&d->dtb) ||
	    rd(d->kernel.dst + 0x24) != 0x016f2818u ||	/* zImage */
	    rd(d->dtb.dst) != 0xedfe0dd0u) {		/* FDT */
		puts("A8: bad kernel or device tree\n");
		rescue(caller);
		return;
	}
	if (d->flags & A8_F_WATCHDOG)
		wdt_on(d->wdt_seconds);
	puts("A8: starting Linux\n");
	enter_linux(d->kernel.dst, d->dtb.dst);
}
