/* SPDX-License-Identifier: GPL-2.0-only */
/* init: bridge the four LAN ports as a router does, WAN stays out; then take
 * one port out again. The register log is checked by bridge_check.py. */
#include <fcntl.h>
#include <net/if.h>
#include <stdio.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mount.h>
#include <sys/reboot.h>
#include <sys/socket.h>
#include <unistd.h>
#include <linux/sockios.h>
static int s;
static void up(const char *n) { struct ifreq r = {0}; strcpy(r.ifr_name, n);
	ioctl(s, SIOCGIFFLAGS, &r); r.ifr_flags |= IFF_UP;
	if (ioctl(s, SIOCSIFFLAGS, &r)) printf("RESULT up %s: %m\n", n); }
static void port(const char *n, int add) { struct ifreq r = {0}; strcpy(r.ifr_name, "br0");
	r.ifr_ifindex = if_nametoindex(n);
	printf("@# %s br0 %s\n", add ? "join" : "leave", n);
	if (ioctl(s, add ? SIOCBRADDIF : SIOCBRDELIF, &r)) printf("RESULT bridge %s: %m\n", n); }
int main(void)
{
	static const char *l[] = { "lan1", "lan2", "lan3", "lan4" };
	int i;
	setvbuf(stdout, NULL, _IONBF, 0);
	mount("p", "/proc", "proc", 0, 0); mount("s", "/sys", "sysfs", 0, 0);
	s = socket(AF_INET, SOCK_DGRAM, 0);
	up("eth0"); up("wan");
	if (ioctl(s, SIOCBRADDBR, "br0")) printf("RESULT br0: %m\n");
	for (i = 0; i < 4; i++) { port(l[i], 1); up(l[i]); }
	up("br0"); sleep(3);
	printf("@# all joined\n");
	port("lan4", 0); sleep(1);
	printf("@# lan4 left\n");
	reboot(RB_POWER_OFF);
	for (;;) pause();
}
