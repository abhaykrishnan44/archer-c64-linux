# SPDX-License-Identifier: GPL-2.0-or-later
"""Little memory: the router machine gets 32 MiB minus the radio's share (argument, default 24 = 32 - 10 for the radio + 2 because the emulated network cards hold 3 MB of buffers and the real one about 1), everything switched on, then load."""
import sys; sys.path.insert(0, '/w/src/userspace/test')
from scene import *
M = int(sys.argv[1]) if len(sys.argv) > 1 else 24; NAMES = int(sys.argv[2]) if len(sys.argv) > 2 else 60000
s = scene(mem=M, cmd='mac80211_hwsim.radios=2'); r, v, c, w = s.r, s.v, s.c, s.w; time.sleep(8); low = [1 << 30]
def mem(t):
    o = r.sh('cat /proc/meminfo; echo; cat /proc/vmstat | grep -E "^(pswp|pgmajfault|oom_kill|allocstall_n)"; cat /sys/block/zram0/mm_stat', 30); g = lambda k: int((re.search(k + r':?\s+(\d+)', o) or [0, 0])[1])
    low[0] = min(low[0], g('MemAvailable')); print(f"{t:34} total {g('MemTotal')} free {g('MemFree')} available {g('MemAvailable')} swap used {g('SwapTotal') - g('SwapFree')} slab {g('Slab')} kernel stack {g('KernelStack')} majfault {g('pgmajfault')} swapin {g('pswpin')} oom {g('oom_kill')} zram " + ' '.join(o.strip().split('\n')[-1].split()[:3]))
rss = lambda: print(r.sh('ps -o pid,user,rss,args | grep -v "\\[" | grep -v " ps "', 30))
check('no memory is locked away after fragmentation (watermark boost off)', r.sh('cat /proc/sys/vm/watermark_boost_factor').split() == ['0']); mem('online, 2 networks, idle'); rss()
L = Https(b''.join(b'0.0.0.0 host-%d.some-advert.example\n' % i for i in range(NAMES)))
check('everything on', w('set', {'guest.on': '1', 'guest.ssid': 'Gast', 'guest.key': 'gast zugang 1', 'wg.on': '1', 'sqm.on': '1', 'sqm.down': '20000', 'sqm.up': '10000'})[0] == 200); time.sleep(8); mem('+ guest, WireGuard, shaping')
w('set', {'dns.block': '1', 'dns.list.0': 'https://lists.example/hosts.txt'}); n = until(lambda: (w('status', t=20)[1].get('dns') or {}).get('names', 0) >= NAMES - 5, 120); check(f'block list with {NAMES} names loaded', n, w('status')[1].get('dns')); mem('+ block list')
c.sh('nslookup -type=a host-777.some-advert.example 192.168.77.1', 20); check('a listed name is blocked', until(lambda: w('status', t=20)[1]['dns']['blocked'] > 0, 40))
stop = [0]
def flows(): # 6000 connections opened from inside
    for i in range(9000):
        a, b = ip4(s.L['ip']), ip4('93.184.216.9'); s.lan.send(bytes.fromhex('50c7bf123410'), 0x800, ipv4(a, b, 6, tcpsyn(a, b, 1024 + i, 443))); time.sleep(.002)
def pages():
    while not stop[0]:
        try: W = Web(tls=True); W('hello', t=30); w('status', t=30)
        except Exception: pass
v.sh('dd if=/dev/zero of=/tmp/big bs=1M count=20 2>/dev/null; mkdir -p /www; mv /tmp/big /www/; httpd -p 8089 -h /www')
T_ = [threading.Thread(target=f, daemon=True) for f in (flows, pages, pages, pages)]; [t.start() for t in T_]
t0 = time.time(); c.sh('for i in 1 2 3 4; do (wget -q -O /dev/null http://93.184.215.5:8089/big &) ; done; for i in $(seq 200); do nslookup -type=a n$i.www.example.com 192.168.77.1 >/dev/null 2>&1; done', 120)
for i in range(5): mem(f'under load {i}'); time.sleep(3)
T_[0].join(90); mem('9000 half-open connections'); o = r.sh('cat /proc/sys/net/netfilter/nf_conntrack_count').split(); check('connection table is full', int(o[0]) > 5000, o); rss(); stop[0] = 1; time.sleep(5)
check('no program was killed for lack of memory', not re.search('Out of memory|oom-kill|Killed process|allocation failure', r.sh('dmesg')))
j = w('status', t=30)[1]; check('no program had to restart', not re.search('stopped .*restarting', r.sh('a8 log')), j['svc'])
check('page answers', w('hello', t=10)[0] == 200); check('names resolve', '93.184.215.5' in c.sh('nslookup -type=a www.example.com 192.168.77.1', 20)); check('internet works', 'you are' in c.sh('wget -T 9 -q -O - http://93.184.215.5/', 20)); check('Wi-Fi on', all(x['on'] for x in j['radios']))
mem('after load')
# update with everything running: the uploaded file has to fit in memory
try: st, i = w('upload', rd(B + '/lab/fw2-signed.bin'), t=120)
except OSError as e: st, i = 0, {'error': repr(e)}
print('upload at the worst moment:', st, i); alive = lambda: w('hello', t=20)[0] == 200 and not re.search('Out of memory|Killed process', r.sh('dmesg'))
check('update file: taken, or refused with a reason; nothing is killed', (st == 200 and i.get('signed') or st == 503 and 'memory' in i.get('error', '')) and alive(), i); mem('after that')
if st != 200:
    print('waiting for the connections to time out'); st = until(lambda: w('upload', rd(B + '/lab/fw2-signed.bin'), t=120)[0] == 200, 240, 15); mem('update file in memory'); check('taken once the flood is over', st and alive())
n0 = w('flash', {'password': PW}, t=60); check('update starts', n0[0] == 200, n0); r.wait('firmware written, restarting', 200); check('and is written', True)
print('lowest available', low[0], 'kB'); print(f'{sum(x[1] for x in res)} of {len(res)} passed; failed: {[n for n, ok in res if not ok]}')
