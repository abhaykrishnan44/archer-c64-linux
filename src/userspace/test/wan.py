# SPDX-License-Identifier: GPL-2.0-or-later
"""Other ways to the internet: IPv6 with prefix delegation, fixed address, VLAN + PPPoE, address clash, cable pulled, no WAN at all."""
import sys; sys.path.insert(0, '/w/src/userspace/test')
from scene import *
s = scene(isp=True); r, v, c, w = s.r, s.v, s.c, s.w; I = s.I; I.pd = ('2001:db8:1200::', 56)
S = lambda: w('status')[1]
# --- IPv6
r.sh('kill -USR2 $(pidof odhcp6c)'); w('set', {'wan.ip6': '0'}); time.sleep(3); check('switching IPv6 off leaves IPv4 alone', S()['wan']['ip'] and 'you are' in c.sh('wget -T 5 -q -O - http://93.184.215.5/')); w('set', {'wan.ip6': '1'})
check('IPv6 prefix received', until(lambda: S()['wan']['net6'] == '2001:db8:1200::/56', 40), S()['wan']); print(r.sh('ip -6 a show dev br-lan; ip -6 r; a8 log')[-1500:])
c.sh('echo 1 > /proc/sys/net/ipv6/conf/$L/accept_ra; ip link set $L down; ip link set $L up'); g = until(lambda: re.search(r'2001:db8:1200:[0-9a-f:]+', c.sh('ip -6 a show dev $L')), 30)
check('client gets an address from it', g); a6 = g and g[0]; print(a6)
time.sleep(5); o = c.sh('ping -6 -c 3 -W 3 2001:db8:ffff::1', 20); check('client reaches the IPv6 internet', ' 0% packet loss' in o or '3 packets received' in o, o + r.sh('ip -6 neigh'))
sixsrc = ip6('2001:db8:ffff::1'); rm = getattr(I, 'router_mac', b'\xff' * 6)
def syn6(port): t = time.time(); s.wan.send(rm, 0x86dd, ipv6(sixsrc, ip6(a6), 6, tcpsyn(sixsrc, ip6(a6), 40000, port), 60)); time.sleep(.6); return s.lan.count(lambda f: f[12:14] == b'\x86\xdd' and f[20] == 6 and f[22:38] == sixsrc and f[54:58] == struct.pack('>HH', 40000, port), t)
check('IPv6 inbound is blocked', a6 and not syn6(80) and not syn6(22)); w('set', {'hole.0': f'1|x|tcp|8443|{a6}'}); time.sleep(2); check('an opened IPv6 port passes, others do not', a6 and syn6(8443) and not syn6(8444))
w('set', {'hole.0': '', 'wan.ip6': '0'}); I.pd = None
# --- address clash
w('set', {'lan.ip': '198.51.100.1/24'}); time.sleep(3); j = json.loads(r.sh('a8 status').split(' ', 1)[1]); check('same range on both sides is noticed', j['wan']['clash'] and not j['wan']['ip'], j['wan'])
r.sh("a8 set '{\"lan.ip\":\"192.168.77.1/24\"}'"); time.sleep(4); lease(c); until(lambda: w('hello')[0] == 200, 20); w('login', {'password': PW}); check('and works again after changing it back', until(lambda: S()['wan']['ip'], 20))
# --- fixed address
check('fixed address needs a gateway', w('set', {'wan.proto': 'static', 'wan.ip': '198.51.100.77/24'})[0] == 400)
check('fixed address', w('set', {'wan.proto': 'static', 'wan.ip': '198.51.100.77/24', 'wan.gw': '198.51.100.1', 'wan.dns1': '198.51.100.2', 'dns.mode': 'isp'})[0] == 200); time.sleep(3)
o = until(lambda: (lambda o: o if 'you are' in o else 0)(c.sh('wget -T 5 -q -O - http://93.184.215.5/')), 20); check('internet with fixed address', o and '198.51.100.77' in o, o); n = I.dns; nw = len(s.wan.seen); o = c.sh('nslookup -type=a good.example 192.168.77.1'); check('provider DNS when chosen', '93.184.215.6' in o and I.dns > n, (o, n, I.dns, s.dot.n, [f[:60].hex() for t, f in s.wan.seen[nw:]], r.sh('grep server= /run/a8/dnsmasq.conf; ps | grep -v "\\["; date; a8 log')[-1500:]))
# --- PPPoE on a VLAN
class Tagged: # the same wire seen through VLAN 7
    def __init__(t, w): t.w, t.mac, t.h = w, w.mac, []; w.h.append(lambda f: f[12:16] == b'\x81\0\0\x07' and [h(f[:12] + f[16:]) for h in t.h])
    def send(t, dst, et, p): t.w.send(dst, 0x8100, struct.pack('>HH', 7, et) + p)
ac = Pppoe(Tagged(s.wan)); ac.v6 = True
check('PPPoE saved', w('set', {'wan.proto': 'pppoe', 'wan.user': ac.user, 'wan.pass': ac.pw, 'wan.vlan': '7', 'wan.ip6': '1'})[0] == 200)
print(r.sh('ip a show dev eth0; ip r')) if 0 else None
check('PPPoE connects (CHAP, awkward password, VLAN 7)', until(lambda: S()['wan']['ip'] == ac.ip, 40), (ac.log, r.sh('a8 log')[-700:])); print(ac.log)
o = c.sh('ping -c 3 -W 3 198.51.100.9', 20); check('traffic flows through PPPoE, translated', ac.pings and ac.src == ac.ip, (o, ac.pings)); check('old address and route are gone', ' eth0' not in r.sh('ip r') and '198.51.100.77' not in r.sh('ip a')); print(r.sh('ip a show dev ppp0; ip r; free'))
n = len(ac.log); ac.up = False; ac.ncp(0xc021, 5, 77); time.sleep(3); check('address gone after the provider hangs up', not S()['wan']['ip'], S()['wan']); check('and it dials again', until(lambda: S()['wan']['ip'] == ac.ip, 40), ac.log)
ac.pw = 'different'; w('set', {'wan.user': 'me@isp2'}); time.sleep(8); check('wrong login: no connection, reason in the log', not S()['wan']['ip'] and re.search('auth', json.dumps(w('log')[1][-15:]), re.I), w('log')[1][-6:]); check('router page still fine', w('hello')[0] == 200)
print(json.dumps(w('log')[1][-25:])); print(f'{sum(x[1] for x in res)} of {len(res)} passed; failed: {[n for n, ok in res if not ok]}')
