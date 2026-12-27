/* SPDX-License-Identifier: GPL-2.0-only */
/*
 * Runs the published U-Boot upgrade code on a file, against a simulated flash.
 *   gplcheck FILE [FLASH_OUT]
 * Prints one line:  check=<rc> upgrade=<rc> boot=<rc> unsafe_writes=<n>
 */
#include <sys/mman.h>
#include <fcntl.h>
#include <unistd.h>
#include "common.h"

int upgrade_init(void);
int do_http_check(const ulong size);
int do_http_upgrade(const ulong size);
int validateLocalFirmware(void);

int shim_gd;
static uint8_t *flash = (uint8_t *)CFG_FLASH_BASE;
static uint8_t *ram = (uint8_t *)WEBFAILSAFE_UPLOAD_RAM_ADDRESS;
static int unsafe;

static void touch(const char *what, uint32_t a, uint32_t n)
{
	uint32_t o = a - CFG_FLASH_BASE;
	int fw = o >= 0x25000 && o + n <= 0x3e8000;
	int cfg = o >= 0x3f6000 && o + n <= 0x3fc000;

	fprintf(stderr, "[flash] %s %#x..%#x\n", what, o, o + n);
	if ((o | n) & 0xfff || !(fw || cfg))
		unsafe++;
}
int readFlash(uint32_t a, uint8_t *b, uint32_t n) { memcpy(b, (void *)a, n); return 0; }
int eraseFlash(uint32_t a, uint32_t n) { touch("erase", a, n); memset((void *)a, 0xff, n); return 0; }
int writeFlash(uint32_t a, uint8_t *b, uint32_t n)
{
	touch("write", a, n);
	for (uint32_t i = 0; i < n; i++)
		((uint8_t *)a)[i] &= b[i];	/* NOR can only clear bits */
	return 0;
}

int main(int argc, char **argv)
{
	int fd = open(argv[1], O_RDONLY), rc, up = -99, boot = -99;
	ssize_t n;

	if (argc < 2 || fd < 0)
		return 2;
	if (mmap(flash, 0x400000, 3, MAP_FIXED | MAP_PRIVATE | MAP_ANONYMOUS, -1, 0) != flash ||
	    mmap(ram, 0x1a00000, 3, MAP_FIXED | MAP_PRIVATE | MAP_ANONYMOUS, -1, 0) != ram)
		return 3;
	memset(flash, 0xa5, 0x400000);
	memcpy(flash + 0x3fe000 + 0x44, "US\0", 4);	/* PROFILE: SID, CID */
	memcpy(flash + 0x3fe000 + 0x50, "US", 2);
	n = read(fd, ram, 0x1a00000);
	if (upgrade_init() < 0)
		return 4;
	rc = do_http_check(n);
	if (rc >= 0) {
		up = do_http_upgrade(n);
		boot = validateLocalFirmware();
	}
	printf("check=%d upgrade=%d boot=%d unsafe_writes=%d\n", rc, up, boot, unsafe);
	if (argc > 2) {
		fd = open(argv[2], O_WRONLY | O_CREAT | O_TRUNC, 0644);
		if (write(fd, flash, 0x400000) != 0x400000)
			return 5;
	}
	return 0;
}
