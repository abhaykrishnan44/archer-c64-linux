/* SPDX-License-Identifier: GPL-2.0-only */
/* init for "qemu -M virt": does this kernel do a router's work? Three network
 * namespaces (client - router - server) joined by veth pairs, nftables NAT with
 * a flowtable, a TCP transfer through it, and a WireGuard interface.
 * This shows kernel features only. No MT7626 hardware is involved. */
#define _GNU_SOURCE
#include <arpa/inet.h>
#include <fcntl.h>
#include <linux/if_addr.h>
#include <linux/if_link.h>
#include <linux/netfilter.h>
#include <linux/netfilter/nf_tables.h>
#include <linux/netfilter/nfnetlink.h>
#include <linux/rtnetlink.h>
#include <linux/veth.h>
#include <net/if.h>
#include <sched.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mount.h>
#include <sys/reboot.h>
#include <sys/socket.h>
#include <sys/wait.h>
#include <unistd.h>
#include <errno.h>
#define NFT(t) ((NFNL_SUBSYS_NFTABLES << 8) | NFT_MSG_##t)
static char b[8192] __attribute__((aligned(4))); static int n; static struct nlmsghdr *h;
static int at(int t, const void *d, int l) { struct nlattr *a = (void *)(b + n); int s = n;
	a->nla_type = t; a->nla_len = 4 + l; if (l) memcpy(a + 1, d, l); n += 4 + ((l + 3) & ~3); return s; }
static int nest(int t) { return at(t | NLA_F_NESTED, 0, 0); }
static void end(int s) { ((struct nlattr *)(b + s))->nla_len = n - s; }
static void str(int t, const char *s) { at(t, s, strlen(s) + 1); }
static void be(int t, uint32_t v) { v = htonl(v); at(t, &v, 4); }
static void msg(int type, int flags, const void *hdr, int l) { if (h) h->nlmsg_len = (char *)(b + n) - (char *)h;
	h = (void *)(b + n); memset(h, 0, sizeof *h); h->nlmsg_type = type; h->nlmsg_flags = NLM_F_REQUEST | NLM_F_ACK | flags;
	memcpy(h + 1, hdr, l); n += sizeof *h + ((l + 3) & ~3); }
static int go(int proto) { static char r[8192]; int s = socket(AF_NETLINK, SOCK_RAW, proto), e = 0, got;
	struct sockaddr_nl a = { .nl_family = AF_NETLINK }; struct timeval tv = { 1 };
	h->nlmsg_len = (char *)(b + n) - (char *)h; setsockopt(s, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof tv);
	if (sendto(s, b, n, 0, (void *)&a, sizeof a) < 0) e = errno;
	while ((got = recv(s, r, sizeof r, MSG_DONTWAIT)) > 0)
		for (struct nlmsghdr *m = (void *)r; NLMSG_OK(m, got); m = NLMSG_NEXT(m, got))
			if (m->nlmsg_type == NLMSG_ERROR && ((struct nlmsgerr *)NLMSG_DATA(m))->error) e = -((struct nlmsgerr *)NLMSG_DATA(m))->error;
	close(s); n = 0; h = 0; return e; }
static void ok(const char *w, int e) { printf("RESULT %s: %s\n", w, e ? strerror(e) : "ok"); }
static int link_add(const char *name, const char *kind, const char *peer, int peer_pid) {
	struct ifinfomsg i = {0}; msg(RTM_NEWLINK, NLM_F_CREATE | NLM_F_EXCL, &i, sizeof i); str(IFLA_IFNAME, name);
	int l = nest(IFLA_LINKINFO); at(IFLA_INFO_KIND, kind, strlen(kind));
	if (peer) { int d = nest(IFLA_INFO_DATA), p = at(VETH_INFO_PEER | NLA_F_NESTED, &i, sizeof i);
		str(IFLA_IFNAME, peer); at(IFLA_NET_NS_PID, &peer_pid, 4); end(p); end(d); }
	end(l); return go(NETLINK_ROUTE); }
static void addr(const char *dev, const char *ip) { struct ifaddrmsg a = { AF_INET, 24, 0, 0, if_nametoindex(dev) }; in_addr_t v = inet_addr(ip);
	msg(RTM_NEWADDR, NLM_F_CREATE, &a, sizeof a); at(IFA_LOCAL, &v, 4); at(IFA_ADDRESS, &v, 4); int e = go(NETLINK_ROUTE); if (e) ok(ip, e);
	struct ifinfomsg i = { .ifi_index = a.ifa_index, .ifi_flags = IFF_UP, .ifi_change = IFF_UP }; msg(RTM_NEWLINK, 0, &i, sizeof i); if ((e = go(NETLINK_ROUTE))) ok(dev, e); }
static void gw(const char *ip) { struct rtmsg r = { .rtm_family = AF_INET, .rtm_table = RT_TABLE_MAIN, .rtm_protocol = RTPROT_BOOT, .rtm_type = RTN_UNICAST };
	in_addr_t v = inet_addr(ip); msg(RTM_NEWROUTE, NLM_F_CREATE, &r, sizeof r); at(RTA_GATEWAY, &v, 4); int e = go(NETLINK_ROUTE); if (e) ok("route", e); }
static void put(const char *f, const char *v) { int d = open(f, O_WRONLY); if (d < 0 || write(d, v, strlen(v)) < 0) printf("RESULT %s: %m\n", f); if (d >= 0) close(d); }
static struct nfgenmsg inet = { NFPROTO_INET, 0, 0 };
static void chain(const char *c, int hook, int prio, const char *type) { msg(NFT(NEWCHAIN), NLM_F_CREATE, &inet, 4);
	str(NFTA_CHAIN_TABLE, "t"); str(NFTA_CHAIN_NAME, c); int k = nest(NFTA_CHAIN_HOOK); be(NFTA_HOOK_HOOKNUM, hook); be(NFTA_HOOK_PRIORITY, prio); end(k); str(NFTA_CHAIN_TYPE, type); }
static int el, ex; static void rule(const char *c) { msg(NFT(NEWRULE), NLM_F_CREATE | NLM_F_APPEND, &inet, 4); str(NFTA_RULE_TABLE, "t"); str(NFTA_RULE_CHAIN, c); ex = nest(NFTA_RULE_EXPRESSIONS); }
static int expr(const char *w) { el = nest(NFTA_LIST_ELEM); str(NFTA_EXPR_NAME, w); return nest(NFTA_EXPR_DATA); }
static void done(int d) { end(d); end(el); }
static void cmp(const void *v, int l) { int d = expr("cmp"); be(NFTA_CMP_SREG, 1); be(NFTA_CMP_OP, NFT_CMP_EQ); int k = nest(NFTA_CMP_DATA); at(NFTA_DATA_VALUE, v, l); end(k); done(d); }
static void counter(void) { done(expr("counter")); }
static int nat(void) { struct nfgenmsg x = { 0, 0, htons(NFNL_SUBSYS_NFTABLES) }; int d; char wan[16] = "wan";
	msg(NFNL_MSG_BATCH_BEGIN, 0, &x, 4); h->nlmsg_flags = NLM_F_REQUEST;
	msg(NFT(NEWTABLE), NLM_F_CREATE, &inet, 4); str(NFTA_TABLE_NAME, "t");
	msg(NFT(NEWFLOWTABLE), NLM_F_CREATE, &inet, 4); str(NFTA_FLOWTABLE_TABLE, "t"); str(NFTA_FLOWTABLE_NAME, "ft");
	int k = nest(NFTA_FLOWTABLE_HOOK); be(NFTA_FLOWTABLE_HOOK_NUM, 0); be(NFTA_FLOWTABLE_HOOK_PRIORITY, 0); int dv = nest(NFTA_FLOWTABLE_HOOK_DEVS); str(NFTA_DEVICE_NAME, "lan"); str(NFTA_DEVICE_NAME, "wan"); end(dv); end(k);
	chain("fwd", NF_INET_FORWARD, 0, "filter"); chain("post", NF_INET_POST_ROUTING, 100, "nat");
	rule("fwd"); counter();
	uint8_t tcp = 6; d = expr("meta"); be(NFTA_META_DREG, 1); be(NFTA_META_KEY, NFT_META_L4PROTO); done(d); cmp(&tcp, 1);
	d = expr("flow_offload"); str(NFTA_FLOW_TABLE_NAME, "ft"); done(d); end(ex);
	rule("post"); d = expr("meta"); be(NFTA_META_DREG, 1); be(NFTA_META_KEY, NFT_META_OIFNAME); done(d); cmp(wan, 16); done(expr("masq")); end(ex);
	msg(NFNL_MSG_BATCH_END, 0, &x, 4); h->nlmsg_flags = NLM_F_REQUEST; return go(NETLINK_NETFILTER); }
static uint64_t forwarded(void) { static char r[4096]; int s = socket(AF_NETLINK, SOCK_RAW, NETLINK_NETFILTER), l; uint64_t v = ~0ull;
	msg(NFT(GETRULE), NLM_F_DUMP, &inet, 4); h->nlmsg_flags &= ~NLM_F_ACK; h->nlmsg_len = n; send(s, b, n, 0); n = 0; h = 0; l = recv(s, r, sizeof r, 0);
	for (int i = 0; i + 24 < l; i += 4) if (!memcmp(r + i, "counter", 8)) { for (int j = i + 8; j < i + 48; j += 4) { struct nlattr *a = (void *)(r + j); if (a->nla_len == 12 && (a->nla_type & 0x3fff) == NFTA_COUNTER_PACKETS) { memcpy(&v, a + 1, 8); v = __builtin_bswap64(v); } } break; }
	close(s); return v; }
static void show(const char *f, const char *key) { char l[256]; FILE *p = fopen(f, "r"); while (p && fgets(l, sizeof l, p)) if (!key || strstr(l, key)) printf("%s", l); if (p) fclose(p); }
#define MB 16
int main(void) {
	int c[2], v[2], s1[2]; pid_t cl, sv; char x;
	setvbuf(stdout, 0, _IONBF, 0); mount("p", "/proc", "proc", 0, 0); mount("s", "/sys", "sysfs", 0, 0);
	show("/proc/version", 0); show("/proc/meminfo", "Mem"); 
	pipe(c); pipe(v); pipe(s1);
	if (!(sv = fork())) { unshare(CLONE_NEWNET); write(s1[1], "", 1); read(v[0], &x, 1); addr("srv", "203.0.113.2");
		int s = socket(AF_INET, SOCK_STREAM, 0), t; struct sockaddr_in a = { AF_INET, htons(80) }, p; socklen_t pl = sizeof p; static char k[65536]; long tot = 0, g;
		bind(s, (void *)&a, sizeof a); listen(s, 1); write(s1[1], "", 1); t = accept(s, (void *)&p, &pl); printf("server sees client as %s\n", inet_ntoa(p.sin_addr));
		while ((g = read(t, k, sizeof k)) > 0) tot += g; printf("RESULT server received %ld of %ld bytes from %s: %s\n", tot, (long)MB << 20, inet_ntoa(p.sin_addr), tot == MB << 20 && p.sin_addr.s_addr == inet_addr("203.0.113.1") ? "ok" : "FAIL"); _exit(0); }
	if (!(cl = fork())) { unshare(CLONE_NEWNET); write(s1[1], "", 1); read(c[0], &x, 1); addr("cli", "192.168.0.2"); gw("192.168.0.1");
		int s = socket(AF_INET, SOCK_STREAM, 0); struct sockaddr_in a = { AF_INET, htons(80), { inet_addr("203.0.113.2") } }; static char k[65536];
		if (connect(s, (void *)&a, sizeof a)) { printf("RESULT connect: %m\n"); _exit(1); }
		for (int i = 0; i < MB * 16; i++) if (write(s, k, sizeof k) != sizeof k) { printf("RESULT write: %m\n"); break; } _exit(0); }
	read(s1[0], &x, 1); read(s1[0], &x, 1);
	ok("veth lan", link_add("lan", "veth", "cli", cl)); ok("veth wan", link_add("wan", "veth", "srv", sv));
	addr("lan", "192.168.0.1"); addr("wan", "203.0.113.1"); put("/proc/sys/net/ipv4/ip_forward", "1");
	ok("nftables NAT + flowtable", nat());
	ok("WireGuard interface", link_add("wg0", "wireguard", 0, 0)); addr("wg0", "10.9.0.1");
	ok("bridge", link_add("br0", "bridge", 0, 0));
	show("/proc/meminfo", "MemFree"); write(v[1], "", 1); read(s1[0], &x, 1); write(c[1], "", 1);
	waitpid(cl, 0, 0); waitpid(sv, 0, 0);
	uint64_t f = forwarded(); printf("RESULT packets through the normal forward path: %llu of about %d: flowtable %s\n", (unsigned long long)f, MB * 1048576 / 1448, f < 2000 ? "ok" : "FAIL");
	put("/proc/sys/vm/drop_caches", "3"); show("/proc/meminfo", "Mem"); show("/proc/meminfo", "Slab"); show("/proc/meminfo", "Unreclaim"); show("/proc/mtd", 0); show("/proc/filesystems", "squash");
	printf("RESULT finished\n"); reboot(RB_POWER_OFF); for (;;) pause(); }
