# SPDX-License-Identifier: GPL-2.0-or-later
"""Guest network isolation, blocked device, fixed lease, forced lookups. The guest is a raw station on a third wire put into br-guest."""
import sys; sys.path.insert(0, '/w/src/userspace/test')
from scene import *
g = Wire(5003, '02:00:00:00:00:91'); s = scene(extra=nic(5003, '02:00:00:00:00:a3')); r, v, c, w = s.r, s.v, s.c, s.w; me = '192.168.50.99'; RM = bytes.fromhex('50c7bf123410')
check('guest network on', w('set', {'guest.on': '1', 'guest.ssid': 'Gast', 'guest.key': 'gast zugang 1'})[0] == 200); time.sleep(4)
r.sh('for i in /sys/class/net/eth*; do case $(cat $i/address) in *:a3) G=${i##*/};; esac; done; ip link set $G nomaster; ip link set $G up; ip link set $G master br-guest; ip link set br-guest up'); print(r.sh('ip -4 a show dev br-guest; cat /sys/class/net/br-guest/address'))
gm = bytes.fromhex(re.search(r'([0-9a-f:]{17})\n', r.sh('cat /sys/class/net/br-guest/address'))[1].replace(':', ''))
g.h.append(lambda f: f[12:14] == b'\x08\6' and f[20:22] == b'\0\1' and f[38:42] == ip4(me) and g.send(f[6:12], 0x806, struct.pack('>HHBBH', 1, 0x800, 6, 4, 2) + g.mac + ip4(me) + f[22:32]))
def tcp(dst, port): # answer to a SYN: flags, or None
    sp = 30000 + port % 1000 + len(res) * 7; t = time.time(); g.send(gm, 0x800, ipv4(ip4(me), ip4(dst), 6, tcpsyn(ip4(me), ip4(dst), sp, port))); time.sleep(1.2)
    for x, f in g.seen:
        if x >= t and f[12:14] == b'\x08\0' and f[23] == 6 and f[26:30] == ip4(dst) and f[36:38] == struct.pack('>H', sp): return f[47]
serve(c, 7000, 'hello-from-inside'); lan = s.L['ip']
check('guest reaches the internet', tcp('93.184.215.5', 80) == 0x12)
n = s.lan.count(lambda f: f[12:14] == b'\x08\0' and f[26:30] == ip4(me)); check('guest cannot reach a home device', tcp(lan, 7000) is None and s.lan.count(lambda f: f[12:14] == b'\x08\0' and f[26:30] == ip4(me)) == n)
for a in ('192.168.77.1', '192.168.50.1', '198.51.100.58'):
    for p in (80, 443, 22): check(f'guest cannot open {a} port {p}', tcp(a, p) is None)
q = b'\x12\x34\1\0\0\1\0\0\0\0\0\0\3www\7example\3com\0\0\1\0\1'; t = time.time(); g.send(gm, 0x800, ipv4(ip4(me), ip4('192.168.50.1'), 17, udp(ip4(me), ip4('192.168.50.1'), 5555, 53, q))); time.sleep(2)
check('guest can look up names', any(x >= t and f[12:14] == b'\x08\0' and f[23] == 17 and ip4('93.184.215.5') in f for x, f in g.seen))
t = time.time(); c.sh(f'ping -c 1 -W 2 {me}', 9); check('home devices do not reach guests either', not g.count(lambda f: f[12:14] == b'\x08\0' and f[23] == 1, t))
# --- one device
d = w('devices')[1]; m = next(x['mac'] for x in d if x['ip'] == lan)
check('fixed lease saved', w('set', {'host.0': f'{m}|192.168.77.42|drucker'})[0] == 200); time.sleep(3); L2 = lease(c); check('device gets its fixed address', L2.get('ip') == '192.168.77.42', L2); check('and its name', '192.168.77.42' in c.sh('nslookup -type=a drucker.lan 192.168.77.1'))
w('login', {'password': PW})
get = lambda: 'you are' in c.sh('wget -T 4 -q -O - http://93.184.215.5/', 12)
check('before blocking: internet works', get()); check('block device', w('set', {'dev.0': f'{m}|Drucker|1'})[0] == 200); time.sleep(2); check('blocked device has no internet', not get()); check('but still reaches the router page', w('hello')[0] == 200)
w('set', {'dev.0': f'{m}|Drucker|0'}); time.sleep(2); check('unblocked again', get())
n = s.dot.n; o = c.sh('nslookup -type=a www.example.com 93.184.215.6', 12); w('set', {'dns.force': '1'}); time.sleep(2); o2 = c.sh('nslookup -type=a www.example.com 93.184.215.6', 12); check('lookups to other servers are answered by the router when forced', '93.184.215.5' not in o and '93.184.215.5' in o2, (o, o2))
print(f'{sum(x[1] for x in res)} of {len(res)} passed; failed: {[n for n, ok in res if not ok]}')
