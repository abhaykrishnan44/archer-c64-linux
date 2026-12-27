/* SPDX-License-Identifier: GPL-2.0-only */
/* init of the register model test: bring up eth0 and every switch port, wait, power off */
#include <stdio.h>
#include <string.h>
#include <unistd.h>
#include <fcntl.h>
#include <sys/ioctl.h>
#include <sys/mount.h>
#include <sys/reboot.h>
#include <sys/socket.h>
#include <net/if.h>
int main(void)
{
	static const char *n[] = { "eth0", "wan", "lan1", "lan2", "lan3", "lan4" };
	int s = socket(AF_INET, SOCK_DGRAM, 0), i;
	struct ifreq r;

	setvbuf(stdout, NULL, _IONBF, 0);
	mount("p", "/proc", "proc", 0, 0); mount("s", "/sys", "sysfs", 0, 0);
	printf("@# init runs\n");
	for (i = 0; i < 6; i++) {
		memset(&r, 0, sizeof(r)); strcpy(r.ifr_name, n[i]);
		if (ioctl(s, SIOCGIFFLAGS, &r)) { printf("RESULT %s MISSING\n", n[i]); continue; }
		r.ifr_flags |= IFF_UP;
		printf("@# up %s\n", n[i]);
		if (ioctl(s, SIOCSIFFLAGS, &r)) perror("RESULT up");
	}
	sleep(6);
	for (i = 0; i < 6; i++) {
		char p[64], b[16] = "?"; int f;
		snprintf(p, 64, "/sys/class/net/%s/carrier", n[i]);
		if ((f = open(p, 0)) >= 0) { int k = read(f, b, 15); b[k > 0 ? k - 1 : 0] = 0; }
		printf("RESULT %s carrier %s\n", n[i], b);
	}
	reboot(RB_POWER_OFF);
	for (;;) pause();
}
