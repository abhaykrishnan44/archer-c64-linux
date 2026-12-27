# SPDX-License-Identifier: GPL-2.0-or-later
"""The owner's management tunnel: the router calls a hub, and only SSH from the hub comes back."""
import sys; sys.path.insert(0, '/w/src/userspace/test')
from scene import *
s = scene(files={'new.bin': rd(L + '/fw2.bin')}); r, v, c, w = s.r, s.v, s.c, s.w; S = lambda: w('status')[1]
HUB, ME = '10.0.9.1', '10.0.9.2'
sk, ck = [v.sh('wg genkey').strip().split()[-1] for _ in 'ab']; pub = lambda k: v.sh(f'echo {k} | wg pubkey').strip().split()[-1]; psk = v.sh('wg genpsk').strip().split()[-1]
v.sh(f"echo {sk} > /tmp/sk; echo {psk} > /tmp/psk; ip link add wgh type wireguard; wg set wgh listen-port 51821 private-key /tmp/sk peer {pub(ck)} preshared-key /tmp/psk allowed-ips {ME}/32,192.168.77.0/24; ip addr add {HUB}/32 dev wgh; ip addr add 10.0.9.9/32 dev wgh; ip link set wgh up; ip route add {ME}/32 dev wgh src {HUB}; ip route add 192.168.77.0/24 dev wgh src {HUB}")
c.sh('mkdir -p /root /.ssh; dropbearkey -t ed25519 -f /tmp/k >/dev/null 2>&1'); key = re.search(r'ssh-ed25519 \S+', c.sh('dropbearkey -y -f /tmp/k'))[0]
v.sh('mkdir -p /root /.ssh; dropbearkey -t ed25519 -f /tmp/hk >/dev/null 2>&1'); hkey = re.search(r'ssh-ed25519 \S+', v.sh('dropbearkey -y -f /tmp/hk'))[0]
m = {'mgmt.on': '1', 'mgmt.key': ck, 'mgmt.ip': ME, 'mgmt.hub': HUB, 'mgmt.peer': pub(sk), 'mgmt.psk': psk, 'mgmt.host': '198.51.100.1:51821'}
check('refused without SSH', w('set', m)[0] == 400); check('refused without a key', w('set', {**m, 'ssh.on': '1', 'ssh.key.0': key, 'mgmt.key': ''})[0] == 400)
check('nothing half done', 'wgmgmt' not in r.sh('ip link'))
st = w('set', {**m, 'ssh.on': '1', 'ssh.key.0': key, 'ssh.key.1': hkey}); check('tunnel and SSH on in one step', st[0] == 200, st)
check('the router calls the hub by itself', until(lambda: S().get('mgmt') and S()['mgmt'][0]['ago'] > 0, 40), (S().get('mgmt'), v.sh('wg show wgh')))
ping = lambda a=ME, src=HUB: ' 0 packets' not in v.sh(f'ping -c 2 -W 2 -I {src} {a}', 12) and True
login = lambda: v.sh(f"dbclient -y -y -T -i /tmp/hk root@{ME} 'a8 status' </dev/null 2>&1", 25)
banner = lambda: 'SSH-2.0' if '"version"' in login() else ''
check('hub: ping', ping()); check('hub: SSH login', until(lambda: banner(), 30), login())
opened = [p for p in (53, 80, 443) if 'rc 0' in v.sh(f'nc -w 2 {ME} {p} </dev/null >/dev/null 2>&1; echo rc $?', 8)]; check('hub: no name service and no web page', not opened, opened)
check('hub: page not by the home address either', 'rc 0' not in v.sh('nc -w 2 192.168.77.1 80 </dev/null >/dev/null 2>&1; echo rc $?', 8))
cip = s.L['ip']; serve(c, 7000, 'hello-from-inside'); o = v.sh(f'wget -T 4 -q -O - http://{cip}:7000/', 10); check('hub: no way to devices at home', 'hello' not in o, o)
check('another address behind the hub gets nothing', not ping(src='10.0.9.9'))
o = c.sh(f'ping -c 2 -W 2 {HUB}', 10); check('home: no way to the hub', ' 0 packets received' in o, o)
o = c.sh('wget -T 5 -q -O - http://93.184.215.5/', 12); check('home traffic does not use the tunnel', 'you are ' + S()['wan']['ip'] in o, o)
cf = json.dumps(w('config')[1]); check('keys are not shown', ck not in cf and psk not in cf); check('SSH cannot be switched off under it', w('set', {'ssh.on': '0'})[0] == 400)
o = c.sh("dbclient -y -y -T -i /tmp/k root@192.168.77.1 'a8 status' </dev/null 2>&1", 30); check('SSH from home still works', 'version' in o, o)
a = S()['mgmt'][0]['rx']; w('set', {'guest.on': '1', 'guest.ssid': 'G', 'guest.key': 'gast zugang 1'}); time.sleep(5); check('other settings leave the tunnel alone', S()['mgmt'][0]['rx'] >= a and banner() != '')
# a VPN for all traffic at the same time
v.sh(f"ip link add wgs type wireguard; wg set wgs listen-port 51999 private-key /tmp/sk peer {pub(ck)} allowed-ips 10.99.0.2/32; ip addr add 10.99.0.1/24 dev wgs; ip link set wgs up")
w('set', {'vpn.on': '1', 'vpn.all': '1', 'vpn.key': ck, 'vpn.ip': '10.99.0.2/32', 'vpn.peer': pub(sk), 'vpn.host': '198.51.100.1:51999', 'vpn.nets': '0.0.0.0/0'})
check('with a VPN for everything: home uses the VPN', until(lambda: 'you are 10.99.0.2' in c.sh('wget -T 5 -q -O - http://93.184.215.5/', 12), 40)); check('and the hub still gets in', banner() != ''); w('set', {'vpn.on': '0'}); time.sleep(3)
v.sh('ip link set wgh down'); time.sleep(3); v.sh(f'ip link set wgh up; ip route add {ME}/32 dev wgh src {HUB}'); check('hub was away: back by itself', until(lambda: banner() != '', 60, 3))
check('off', w('set', {'mgmt.on': '0'})[0] == 200); time.sleep(3); check('tunnel gone', 'wgmgmt' not in r.sh('ip link') and not ping()); o = c.sh("dbclient -y -y -T -i /tmp/k root@192.168.77.1 'a8 status' </dev/null 2>&1", 30); check('SSH from home still works after it', 'version' in o, o)
# a new firmware from the hub, over SSH
w('set', m); check('on again', until(lambda: banner() != '', 40, 2))
size = os.path.getsize(L + '/fw2.bin'); up = lambda args, feed: v.sh(f"{feed} | dbclient -y -y -T -i /tmp/hk root@{ME} 'a8 update {args}' 2>&1", 60)
o = up(f'{size} unsigned', 'head -c 3000000 /new.bin'); check('update: half a file is refused', 'not installed' in o, o); o = up(size, 'cat /new.bin'); check('update: unsigned only on request', 'not signed' in o, o)
o = up(f'{size} unsigned', '(cat /new.bin; echo more)'); check('update: a longer file is refused', 'not installed' in o, o); o = up(9999999, 'cat /new.bin'); check('update: too large is refused', 'too large' in o, o)
o = up(f'{size} unsigned', 'cat /new.bin'); check('update: accepted', 'is being written' in o, o); r.wait('firmware written, restarting', 200); time.sleep(3); r.stop()
import lab, struct; off, ln = struct.unpack('>II', rd(L + '/fw2.bin')[84:92]); lab.ROOT = (0x25000 + off, (ln + 4095) & ~4095); r = router(fresh=False); shell(r)
check('the new firmware runs', 'second version' in r.sh('cat /etc/v2')); check('and the hub gets in', until(lambda: banner() != '', 60, 2), login())
w('login', {'password': PW}); print(json.dumps(w('log')[1][-8:])); print(f'{sum(x[1] for x in res)} of {len(res)} passed; failed: {[n for n, ok in res if not ok]}')
