// SPDX-License-Identifier: GPL-2.0-only
/*
 * /init of the Archer A8 backup-only image. Serves the whole flash, read only,
 * at http://192.168.0.1/ on every Ethernet port, and hands out an address by
 * DHCP (no gateway, no DNS, so a PC keeps its other connection). One process,
 * one client at a time. It opens the flash through /dev/mtd0ro, and the kernel
 * under it has no flash write code at all.
 *
 * Every port is a separate network: sockets bound to each one, all with the
 * same address. No bridge, so no loop and nothing passes between WAN and LAN.
 *
 * There is no console, so the LEDs tell what works. GPIO numbers are those of
 * the Archer C80 (ARCHERC80V1.c), INFERRED for the A8:
 *   power   blinks: Linux runs     steady: this program runs
 *   2.4G    on: network controller found
 *   5G      on: switch chip found
 *   LAN     on: a cable has link   blinks: data arrives from the cable
 *   WAN orange  on: the first way to start Ethernet reached nobody, second runs
 *   WAN green   on: a computer has answered us (both directions work)
 *
 * Method A: Linux drivers from a cold start. After TIME_A seconds without a
 * computer: method B, replay of U-Boot's own sequence plus the C80 port's
 * driver. TIME_ALL seconds after the last contact the router restarts.
 */
#include <arpa/inet.h>
#include <dirent.h>
#include <fcntl.h>
#include <linux/ethtool.h>
#include <linux/reboot.h>
#include <linux/sockios.h>
#include <linux/watchdog.h>
#include <glob.h>
#include <net/if.h>
#include <poll.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/klog.h>
#include <sys/mount.h>
#include <sys/reboot.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/time.h>
#include <time.h>
#include <unistd.h>

#define FLASH_SIZE	0x400000
#define MAX_PORTS	8
#ifdef DIAG		/* short test run, everything goes to the kernel log */
#define TIME_A		40
#define TIME_ALL	180
#else
#define TIME_A		100
#define TIME_ALL	300
#endif

static int wd = -1, nports;
static struct pollfd lst[2 * MAX_PORTS];	/* HTTP, DHCP, HTTP, DHCP... */
static char name[MAX_PORTS][IFNAMSIZ];
static char sum[2][65], note[160];
static uint8_t buf[16384];
static char page[400000], past[150000];		/* answer; states before a change */
static int npast, method, contact, got_flash, want_b;
static time_t deadline;

static time_t now(void)
{
	struct timespec t;

	clock_gettime(CLOCK_MONOTONIC, &t);
	return t.tv_sec;
}

static void kick(void)
{
	if (wd >= 0)
		ioctl(wd, WDIOC_KEEPALIVE, 0);
}

/* SHA-256, FIPS 180-4 */
static const uint32_t K[64] = {
0x428a2f98,0x71374491,0xb5c0fbcf,0xe9b5dba5,0x3956c25b,0x59f111f1,0x923f82a4,0xab1c5ed5,
0xd807aa98,0x12835b01,0x243185be,0x550c7dc3,0x72be5d74,0x80deb1fe,0x9bdc06a7,0xc19bf174,
0xe49b69c1,0xefbe4786,0x0fc19dc6,0x240ca1cc,0x2de92c6f,0x4a7484aa,0x5cb0a9dc,0x76f988da,
0x983e5152,0xa831c66d,0xb00327c8,0xbf597fc7,0xc6e00bf3,0xd5a79147,0x06ca6351,0x14292967,
0x27b70a85,0x2e1b2138,0x4d2c6dfc,0x53380d13,0x650a7354,0x766a0abb,0x81c2c92e,0x92722c85,
0xa2bfe8a1,0xa81a664b,0xc24b8b70,0xc76c51a3,0xd192e819,0xd6990624,0xf40e3585,0x106aa070,
0x19a4c116,0x1e376c08,0x2748774c,0x34b0bcb5,0x391c0cb3,0x4ed8aa4a,0x5b9cca4f,0x682e6ff3,
0x748f82ee,0x78a5636f,0x84c87814,0x8cc70208,0x90befffa,0xa4506ceb,0xbef9a3f7,0xc67178f2 };
static uint32_t H[8];
#define R(x, n) ((x) >> (n) | (x) << (32 - (n)))

static void sha_block(const uint8_t *p)
{
	uint32_t w[64], v[8], a, b;
	int i;

	for (i = 0; i < 16; i++, p += 4)
		w[i] = (uint32_t)p[0] << 24 | p[1] << 16 | p[2] << 8 | p[3];
	for (; i < 64; i++)
		w[i] = w[i - 16] + (R(w[i - 15], 7) ^ R(w[i - 15], 18) ^ (w[i - 15] >> 3)) +
		       w[i - 7] + (R(w[i - 2], 17) ^ R(w[i - 2], 19) ^ (w[i - 2] >> 10));
	memcpy(v, H, sizeof(v));
	for (i = 0; i < 64; i++) {
		a = v[7] + (R(v[4], 6) ^ R(v[4], 11) ^ R(v[4], 25)) +
		    ((v[4] & v[5]) ^ (~v[4] & v[6])) + K[i] + w[i];
		b = (R(v[0], 2) ^ R(v[0], 13) ^ R(v[0], 22)) +
		    ((v[0] & v[1]) ^ (v[0] & v[2]) ^ (v[1] & v[2]));
		memmove(v + 1, v, 28);
		v[4] += a;
		v[0] = a + b;
	}
	for (i = 0; i < 8; i++)
		H[i] += v[i];
}

/* Hash the whole flash. 4 MiB is a multiple of 64, so the padding is one block. */
static int hash_flash(char *out)
{
	static const uint32_t H0[8] = { 0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
					0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19 };
	static const uint8_t pad[64] = { [0] = 0x80, [60] = FLASH_SIZE >> 21 };
	int fd = open("/dev/mtd0ro", O_RDONLY), n = 0, i;

	if (fd < 0)
		return -1;
	memcpy(H, H0, sizeof(H));
	while (n < FLASH_SIZE && read(fd, buf, sizeof(buf)) == sizeof(buf)) {
		for (i = 0; i < (int)sizeof(buf); i += 64)
			sha_block(buf + i);
		n += sizeof(buf);
		kick();
	}
	close(fd);
	if (n != FLASH_SIZE)
		return -1;
	sha_block(pad);
	for (i = 0; i < 8; i++)
		sprintf(out + 8 * i, "%08x", (unsigned)H[i]);
	return 0;
}

static void put(const char *path, const char *s)
{
	int fd = open(path, O_WRONLY);

	if (fd < 0)
		return;
	if (write(fd, s, strlen(s)) < 0)
		printf("backup: %s: %m\n", path);
	close(fd);
}

static int cat(const char *path, char *to, int max)
{
	int fd = open(path, O_RDONLY), n = 0, k;

	if (fd < 0)
		return 0;
	while (n < max && (k = read(fd, to + n, max - n)) > 0)
		n += k;
	close(fd);
	return n;
}

static int up(int s, const char *name, int address)
{
	struct sockaddr_in *a;
	struct ifreq r = { 0 };

	strncpy(r.ifr_name, name, IFNAMSIZ - 1);
	if (address) {
		a = (struct sockaddr_in *)&r.ifr_addr;
		a->sin_family = AF_INET;
		a->sin_addr.s_addr = inet_addr("192.168.0.1");
		if (ioctl(s, SIOCSIFADDR, &r))
			return -1;
		a->sin_addr.s_addr = inet_addr("255.255.255.0");
		if (ioctl(s, SIOCSIFNETMASK, &r))
			return -1;
	}
	if (ioctl(s, SIOCGIFFLAGS, &r))
		return -1;
	r.ifr_flags |= IFF_UP;
	return ioctl(s, SIOCSIFFLAGS, &r);
}

static int bound(int type, int port, const char *dev)
{
	struct sockaddr_in a = { .sin_family = AF_INET, .sin_port = htons(port) };
	int s = socket(AF_INET, type | SOCK_CLOEXEC, 0), one = 1;

	setsockopt(s, SOL_SOCKET, SO_REUSEADDR, &one, sizeof(one));
	setsockopt(s, SOL_SOCKET, SO_BROADCAST, &one, sizeof(one));
	if (setsockopt(s, SOL_SOCKET, SO_BINDTODEVICE, dev, strlen(dev) + 1) ||
	    bind(s, (void *)&a, sizeof(a)) || (type == SOCK_STREAM && listen(s, 4))) {
		printf("backup: %s port %d: %m\n", dev, port);
		close(s);
		return -1;
	}
	return s;
}

static void listen_on(int s, const char *dev)
{
	if (nports == MAX_PORTS)
		return;
	if (up(s, dev, 1)) {
		printf("backup: %s: %m\n", dev);
		return;
	}
	strcpy(name[nports], dev);
	lst[2 * nports].fd = bound(SOCK_STREAM, 80, dev);
	lst[2 * nports + 1].fd = bound(SOCK_DGRAM, 67, dev);
	lst[2 * nports].events = lst[2 * nports + 1].events = POLLIN;
	printf("backup: listening on %s\n", dev);
	nports++;
}

/* DIAG: flashes of the power light if the kernel panics from here on */
static void stage(const char *n)
{
#ifdef DIAG
	printf("backup: stage %s\n", n);
	put("/sys/module/a8_ramlog/parameters/stage", n);
#endif
}

static void network(void)
{
	int s = socket(AF_INET, SOCK_DGRAM, 0), pass;
	struct dirent *e;
	struct stat st;
	char p[300];
	DIR *d;

	while (nports) {		/* the ports of the method before */
		nports--;
		close(lst[2 * nports].fd);
		close(lst[2 * nports + 1].fd);
	}
	put("/proc/sys/net/ipv4/conf/all/ignore_routes_with_linkdown", "1");
	put("/proc/sys/net/ipv4/conf/default/ignore_routes_with_linkdown", "1");
	up(s, "lo", 0);
	stage("7");
	/* the link to the switch first; it carries no address itself */
	for (pass = 0; pass < 2; pass++) {
		if (pass)
			stage("8");
		if (!(d = opendir("/sys/class/net")))
			break;
		while ((e = readdir(d))) {
			if (e->d_name[0] == '.' || !strcmp(e->d_name, "lo"))
				continue;
			snprintf(p, sizeof(p), "/sys/class/net/%s/dsa", e->d_name);
			if (!stat(p, &st) != !pass)
				continue;
			if (pass)
				listen_on(s, e->d_name);
			else if (up(s, e->d_name, 0))
				printf("backup: %s: %m\n", e->d_name);
		}
		closedir(d);
	}
	close(s);
	stage("9");
}

static void led(const char *which, int mode)	/* 0 off, 1 on, 2 blink */
{
	char p[80];

	snprintf(p, sizeof(p), "/sys/class/leds/%s/trigger", which);
	put(p, mode == 2 ? "timer" : "none");
	snprintf(p, sizeof(p), "/sys/class/leds/%s/brightness", which);
	if (mode != 2)
		put(p, mode ? "1" : "0");
}

static long number(const char *dev, const char *what)
{
	char p[100], b[24] = "";

	snprintf(p, sizeof(p), "/sys/class/net/%s/%s", dev, what);
	b[cat(p, b, sizeof(b) - 1)] = 0;
	return atol(b);
}

static int matches(const char *pattern)
{
	glob_t g;
	int n = glob(pattern, 0, NULL, &g) ? 0 : g.gl_pathc;

	if (n)
		globfree(&g);
	return n;
}

static void leds(void)
{
	static int old[4] = { -1, -1, -1, -1 };
	static const char *const n[4] = { "green:wlan2g", "green:wlan5g", "green:lan", "green:wan" };
	int v[4] = { matches("/sys/class/net/eth*") > 0, nports > 1, 0, contact }, i;

	for (i = 0; i < nports; i++) {
		if (v[2] < 2 && number(name[i], "carrier"))
			v[2] = 1;
		if (number(name[i], "statistics/rx_packets"))
			v[2] = 2;
	}
	for (i = 0; i < 4; i++)
		if (v[i] != old[i])
			led(n[i], old[i] = v[i]);
}

/* counters of the MAC and of each switch port; zeros are left out */
static int counters(char *to, int max)
{
	static struct { struct ethtool_gstrings h; char s[400][ETH_GSTRING_LEN]; } t;
	static struct { struct ethtool_stats h; uint64_t v[400]; } v;
	int s = socket(AF_INET, SOCK_DGRAM, 0), i, n = 0;
	struct ethtool_drvinfo d;
	struct if_nameindex *all = if_nameindex(), *p;
	struct ifreq r;

	for (p = all; p && p->if_index; p++) {
		memset(&r, 0, sizeof(r));
		strcpy(r.ifr_name, p->if_name);
		d.cmd = ETHTOOL_GDRVINFO;
		r.ifr_data = (void *)&d;
		if (ioctl(s, SIOCETHTOOL, &r) || !d.n_stats || d.n_stats > 400)
			continue;
		t.h.cmd = ETHTOOL_GSTRINGS;
		t.h.string_set = ETH_SS_STATS;
		v.h.cmd = ETHTOOL_GSTATS;
		t.h.len = v.h.n_stats = d.n_stats;
		r.ifr_data = (void *)&t;
		if (ioctl(s, SIOCETHTOOL, &r))
			continue;
		r.ifr_data = (void *)&v;
		if (ioctl(s, SIOCETHTOOL, &r))
			continue;
		n += snprintf(to + n, max - n, "%s:", p->if_name);
		for (i = 0; i < (int)d.n_stats && n < max - 80; i++)
			if (v.v[i])
				n += snprintf(to + n, max - n, " %.32s=%llu", t.s[i],
					      (unsigned long long)v.v[i]);
		n += snprintf(to + n, max - n, "\n");
	}
	if (all)
		if_freenameindex(all);
	close(s);
	return n;
}

/* what the hardware looks like now; needs about 20 KB */
static int state(char *to)
{
	static const char *const files[] = {
		"/sys/bus/platform/devices/*bringup/regs", "/sys/bus/mdio_bus/devices/*/a8_regs" };
	int n, i;
	unsigned k;
	glob_t g;

	n = sprintf(to, "\n== method %c, %ld s after start\n", 'A' + method, (long)now());
	for (i = 0; i < nports; i++)
		n += sprintf(to + n, "%s: link %ld, received %ld, sent %ld\n", name[i],
			     number(name[i], "carrier"), number(name[i], "statistics/rx_packets"),
			     number(name[i], "statistics/tx_packets"));
	for (i = 0; i < 2; i++) {
		if (glob(files[i], 0, NULL, &g)) {
			n += sprintf(to + n, "(no %s)\n", files[i]);
			continue;
		}
		for (k = 0; k < g.gl_pathc; k++)
			n += cat(g.gl_pathv[k], to + n, 8000);
		globfree(&g);
	}
	return n + counters(to + n, 8000);
}

static int whole_log(char *to)
{
	int n = sprintf(to, "Archer A8 backup image, method %c, contact %d\n", 'A' + method, contact), k;

	n += state(to + n);
	memcpy(to + n, past, npast);
	n += npast;
	n += sprintf(to + n, "\n== /proc/iomem\n");
	n += cat("/proc/iomem", to + n, 8000);
	n += sprintf(to + n, "\n== /proc/interrupts\n");
	n += cat("/proc/interrupts", to + n, 8000);
	n += sprintf(to + n, "\n== /proc/net/dev and arp\n");
	n += cat("/proc/net/dev", to + n, 4000);
	n += cat("/proc/net/arp", to + n, 4000);
	n += sprintf(to + n, "\n== /proc/meminfo\n");
	n += cat("/proc/meminfo", to + n, 4000);
	n += sprintf(to + n, "\n== kernel log\n");
	k = klogctl(3, to + n, 131072);
	return n + (k > 0 ? k : 0);
}

static void met(const char *how, int port)
{
	if (!contact)
		printf("backup: first contact by %s on %s after %ld s, method %c\n",
		       how, name[port], (long)now(), 'A' + method);
	contact = 1;
	deadline = now() + TIME_ALL;
}

/* smallest useful DHCP server: one address per port */
static void dhcp(int port)
{
	static const uint8_t cookie[4] = { 99, 130, 83, 99 }, me[4] = { 192, 168, 0, 1 };
	struct sockaddr_in to = { .sin_family = AF_INET, .sin_port = htons(68),
				  .sin_addr.s_addr = INADDR_BROADCAST };
	uint8_t p[1500], *o, type = 0, mine = 1, want = 0, heard = 0;
	int s = lst[2 * port + 1].fd, n = recv(s, p, sizeof(p), MSG_DONTWAIT), i;

	if (n < 244 || p[0] != 1 || p[1] != 1 || memcmp(p + 236, cookie, 4))
		return;
	for (i = 240; i + 1 < n && p[i] != 255; i += p[i] ? 2 + p[i + 1] : 1) {
		if (!p[i] || i + 2 + p[i + 1] > n)
			continue;
		if (p[i] == 53 && p[i + 1] == 1)
			type = p[i + 2];
		else if (p[i] == 54 && p[i + 1] == 4)
			heard = mine = !memcmp(p + i + 2, me, 4);
		else if (p[i] == 50 && p[i + 1] == 4)
			want = memcmp(p + i + 2, me, 3) || p[i + 5] != 100 + port;
	}
	if (type == 3 && !want && heard)
		met("DHCP", port);	/* it names us only after hearing our offer */
	if ((type != 1 && type != 3) || !mine)
		return;
	p[0] = 2;
	p[3] = 0;
	memcpy(p + 16, me, 4);
	p[16] = 192; p[17] = 168; p[18] = 0; p[19] = 100 + port;
	memcpy(p + 20, me, 4);
	memset(p + 44, 0, 192);
	o = p + 240;
	*o++ = 53; *o++ = 1;
	if (type == 3 && want) {		/* an address of some other network */
		*o++ = 6;
		memset(p + 16, 0, 4);
	} else {
		*o++ = type == 1 ? 2 : 5;
	}
	*o++ = 54; *o++ = 4; memcpy(o, me, 4); o += 4;
	if (o[-7] != 6) {
		*o++ = 51; *o++ = 4; *o++ = 0; *o++ = 0; *o++ = 14; *o++ = 16;
		*o++ = 1; *o++ = 4; *o++ = 255; *o++ = 255; *o++ = 255; *o++ = 0;
	}
	*o++ = 255;
	memset(o, 0, p + 320 - o);
	if (sendto(s, p, 320, 0, (void *)&to, sizeof(to)) < 0)
		printf("backup: DHCP on %s: %m\n", name[port]);
}

static void check_flash(void)
{
	if (sum[1][0])
		return;
	if (hash_flash(sum[0]) || hash_flash(sum[1]))
		strcpy(note, "PROBLEM: the flash could not be read.");
	else if (strcmp(sum[0], sum[1]))
		strcpy(note, "PROBLEM: two reads of the flash differ. Do not trust the download.");
	else
		strcpy(note, "The flash was read twice, with the same result.");
	printf("backup: %s\nbackup: sha256 %s\n", note, sum[0]);
}

/* DIAG: the console is kept in RAM and shown by the boot stub after a restart */
static void to_kernel_log(const char *what, char *t, int n)
{
#ifdef DIAG
	int fd = open("/dev/kmsg", O_WRONLY), len;
	char *e;

	t[n] = 0;
	printf("backup: %s\n", what);
	for (; fd >= 0 && *t; t += len + (t[len] == '\n')) {
		e = strchr(t, '\n');
		len = e ? e - t : (int)strlen(t);
		if (len > 900)
			len = 900;
		if (len && write(fd, t, len) < 0)
			break;
		kick();
	}
	close(fd);
#endif
}

static void method_b(void)
{
	glob_t g;
	unsigned i;
	char *d;

	printf("backup: nobody reached with method A, starting method B\n");
	led("orange:wan", 1);
	npast = state(past);
	to_kernel_log("state of method A", past, npast);
	method = 1;
	contact = 0;
	/* the switch first, it hangs below the network controller */
	if (!glob("/sys/bus/mdio_bus/drivers/rtl8365mb-mdio/*:1d", 0, NULL, &g)) {
		for (i = 0; i < g.gl_pathc; i++) {
			d = strrchr(g.gl_pathv[i], '/') + 1;
			put("/sys/bus/mdio_bus/drivers/rtl8365mb-mdio/unbind", d);
		}
		globfree(&g);
	}
	kick();
	put("/sys/bus/platform/drivers/mtk_soc_eth/unbind", "1b100000.ethernet");
	kick();
	if (!glob("/sys/bus/platform/devices/*bringup/replay", 0, NULL, &g)) {
		put(g.gl_pathv[0], "1");
		globfree(&g);
	}
	kick();
	network();
}

static int sendall(int c, const void *p, int n)
{
	int k;

	for (; n > 0; n -= k, p = (const char *)p + k) {
		kick();
		if ((k = send(c, p, n, MSG_NOSIGNAL)) <= 0)
			return -1;
	}
	return 0;
}

static void text(int c, const char *status, const char *type, int n)
{
	char h[200];

	sprintf(h, "HTTP/1.0 %s\r\nContent-Type: %s\r\nContent-Length: %d\r\n"
		"Cache-Control: no-store\r\nConnection: close\r\n\r\n", status, type, n);
	if (!sendall(c, h, strlen(h)))
		sendall(c, page, n);
}

static void serve(int c, int port)
{
	struct timeval tv = { .tv_sec = 8 };
	char q[1024], h[300], path[64] = "";
	int n = 0, k, fd, i;

	setsockopt(c, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof(tv));
	setsockopt(c, SOL_SOCKET, SO_SNDTIMEO, &tv, sizeof(tv));
	do {
		kick();
		if ((k = recv(c, q + n, sizeof(q) - 1 - n, 0)) <= 0)
			break;
		q[n += k] = 0;
	} while (n < (int)sizeof(q) - 1 && !strstr(q, "\r\n\r\n"));
	q[n] = 0;
	if (n)
		met("HTTP", port);
	if (sscanf(q, "GET %63s", path) != 1) {
		n = sprintf(page, "only GET\n");
		text(c, "405 Method Not Allowed", "text/plain", n);
	} else if (!strcmp(path, "/flash.bin")) {
		if ((fd = open("/dev/mtd0ro", O_RDONLY)) < 0) {
			n = sprintf(page, "no flash window\n");
			text(c, "500 Error", "text/plain", n);
			return;
		}
		sprintf(h, "HTTP/1.0 200 OK\r\nContent-Type: application/octet-stream\r\n"
			"Content-Length: %d\r\nConnection: close\r\nContent-Disposition: "
			"attachment; filename=\"archer-a8-flash.bin\"\r\n\r\n", FLASH_SIZE);
		n = sendall(c, h, strlen(h));
		for (i = 0; !n && i < FLASH_SIZE; i += k) {
			if ((k = read(fd, buf, sizeof(buf))) <= 0)
				break;
			n = sendall(c, buf, k);
		}
		close(fd);
		if (!n && i == FLASH_SIZE) {
			/* all sent; count it when the other side has everything */
			shutdown(c, SHUT_WR);
			for (k = 0; k < 40 && !ioctl(c, SIOCOUTQ, &i) && i; k++) {
				kick();
				usleep(100000);
			}
			if (!i)
				got_flash = 1;
			printf("backup: flash sent to %s, %s\n", name[port],
			       i ? "but not all confirmed" : "complete");
		}
	} else if (!strcmp(path, "/log.txt")) {
		n = whole_log(page);
		text(c, "200 OK", "text/plain", n);
	} else if (!strcmp(path, "/radio.txt")) {
		/* its own page: a wrong guess here could hang the router */
		glob_t g;

		n = 0;
		if (!glob("/sys/bus/platform/devices/*bringup/radio", 0, NULL, &g)) {
			n = cat(g.gl_pathv[0], page, 4000);
			globfree(&g);
		}
		text(c, "200 OK", "text/plain", n);
	} else if (!strcmp(path, "/method-b")) {
		n = sprintf(page, "%s\n", method ? "method B runs already" :
			    "switching to method B; try again in 20 seconds");
		text(c, "200 OK", "text/plain", n);
		want_b = !method;
	} else if (!strcmp(path, "/")) {
		check_flash();
		n = sprintf(page, "<!doctype html><title>Archer A8 backup</title>"
			"<h1>Archer A8 backup</h1><p>%s</p>"
			"<p><a href=/flash.bin>Download the whole flash (4 MiB)</a></p>"
			"<p>SHA-256 of the flash: <code>%s</code></p>"
			"<p><a href=/log.txt>Log and hardware state</a></p>"
			"<p><a href=/radio.txt>Wi-Fi chip identity</a> (read only; get the "
			"flash and the log first)</p>"
			"<p>Ethernet was started with method %c. "
			"<a href=/method-b>Try method B</a></p>"
			"<p>The router restarts %d minutes after the last request, unless "
			"the flash was downloaded. To go back to TP-Link's firmware: "
			"switch off, hold the reset button, switch on, hold it for 10 more "
			"seconds, then open http://192.168.0.1 again.</p>"
			"<p>This image cannot write to the flash.</p>",
			note, sum[0], 'A' + method, TIME_ALL / 60);
		text(c, "200 OK", "text/html", n);
	} else {
		n = sprintf(page, "not found\n");
		text(c, "404 Not Found", "text/plain", n);
	}
}

int main(void)
{
	int c, i, k, t = 20;
#ifdef DIAG
	time_t tick = 0;
#endif

	setvbuf(stdout, NULL, _IONBF, 0);
	signal(SIGPIPE, SIG_IGN);
	mount("proc", "/proc", "proc", 0, 0);
	mount("sysfs", "/sys", "sysfs", 0, 0);
	mount("dev", "/dev", "devtmpfs", 0, 0);
	/* never closed: if this program dies or hangs, the router restarts */
	wd = open("/dev/watchdog", O_WRONLY | O_CLOEXEC);
	if (wd < 0)
		printf("backup: no watchdog: %m\n");
	else
		ioctl(wd, WDIOC_SETTIMEOUT, &t);
	kick();
#ifdef DIAG
	i = open("/dev/kmsg", O_WRONLY);
	if (i >= 0) {
		dup2(i, 1);
		close(i);
		setvbuf(stdout, NULL, _IOLBF, 0);
	}
#endif
	led("green:power", 1);
	put("/proc/sys/kernel/printk", "7");
	network();
	leds();
	deadline = TIME_ALL;
	printf("backup: ready on %d ports, http://192.168.0.1/\n", nports);
	for (;;) {
		kick();
		/* one port only means that the switch did not start */
		if (!method && (want_b || (!contact && now() >= (nports > 1 ? TIME_A : 10))))
			method_b();
		if (!got_flash && now() >= deadline) {
			/* the watchdog (20 s) resets the chip without asking any
			 * driver; an ordinary restart is the spare way
			 */
			to_kernel_log("last state", page, state(page));
			to_kernel_log("interrupts", page, cat("/proc/interrupts", page, 8000));
			to_kernel_log("memory map", page, cat("/proc/iomem", page, 8000));
			printf("backup: no contact, leaving the restart to the watchdog\n");
			led("green:power", 2);
			sleep(45);
			reboot(RB_AUTOBOOT);
			for (;;)
				pause();
		}
		k = poll(lst, 2 * nports, 500);
#ifdef DIAG
		/* sign of life: steady light with a short gap about every 3 s */
		if (now() != tick) {
			tick = now();
			led("green:power", tick % 3 != 0);
		}
#endif
		leds();
		if (k <= 0) {
			if (!nports)
				usleep(500000);
			continue;
		}
		for (i = 0; i < nports; i++) {
			if (lst[2 * i + 1].revents & POLLIN)
				dhcp(i);
			if (!(lst[2 * i].revents & POLLIN))
				continue;
			if ((c = accept(lst[2 * i].fd, NULL, NULL)) < 0)
				continue;
			serve(c, i);
			shutdown(c, SHUT_WR);
			close(c);
		}
	}
}
