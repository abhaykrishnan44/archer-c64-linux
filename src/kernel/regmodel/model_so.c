/* SPDX-License-Identifier: GPL-2.0-only */
#include <stdint.h>
#include <stdio.h>
typedef uint32_t u32; typedef uint16_t u16;
static void (*log_cb)(const char *);
static char lb[128];
#define MODEL_LOG(...) do { snprintf(lb, sizeof(lb), __VA_ARGS__); if (log_cb) log_cb(lb); } while (0)
#include "model.h"
u32 a8_read(u32 pa) { return model_read(pa); }
void a8_write(u32 pa, u32 v, u32 mask) { model_write(pa, v, mask); }
void a8_init(void) { model_init(); }
void a8_set_log(void (*f)(const char *)) { log_cb = f; }

/* Other reset defaults: bits that U-Boot leaves alone then show the default. */
void a8_defaults(u32 fill, u32 option)
{
	int i;

	m_option = option;
	for (i = 0; i < 0x10000; i++)
		if (!m_sw[i] && i != 0x1322 && i != 0x1336 && (i & 0xff00) != 0x6600)
			m_sw[i] = fill;
	/* U-Boot branches on these. The C80 read c0a0 and 1f00 at the end on
	 * real hardware, so the untouched bits are 0 except bit 12 of 1d11.
	 */
	m_sw[0x1305] = 0;
	m_sw[0x1d11] = fill & 0x1000;
	m_sw[0x1d41] = fill & 0x001f;	/* the C80 port saw 001f and 0000 */
	for (i = 0; i < 5 * 0x1000; i++)
		if (!m_phy[i >> 12][i & 0xfff])
			m_phy[i >> 12][i & 0xfff] = fill;
	for (i = 0; i < 32 * 256; i++)
		m_sds[i >> 8][i & 0xff] = fill;
}
