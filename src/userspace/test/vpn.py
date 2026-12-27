# SPDX-License-Identifier: GPL-2.0-or-later
"""WireGuard server and client against the reference tool `wg` in another machine; traffic shaping; SSH."""
import sys; sys.path.insert(0, '/w/src/userspace/test')
from scene import *
s = scene(); r, v, c, w = s.r, s.v, s.c, s.w; wip = w('status')[1]['wan']['ip']; S = lambda: w('status')[1]
check('WireGuard server on', w('set', {'wg.on': '1'})[0] == 200); time.sleep(2)
st, j = w('wgpeer', {'name': 'phone', 'split': '0'}); check('phone configuration made', st == 200, j); conf = j['conf']; print(re.sub('Key = .*', 'Key = ...', conf))
check('private key is not kept', re.search('PrivateKey = (.*)', conf)[1] not in json.dumps(w('config')[1]))
def up(v, conf, dev='wgp'):
    a = re.search('Address = (.*)', conf)[1]; body = '\n'.join(l for l in conf.split('\n') if not re.match('Address|DNS', l))
    v.sh(f"cat > /tmp/{dev}.conf <<'X'\n{body}\nX\nip link del {dev} 2>/dev/null; ip link add {dev} type wireguard; wg setconf {dev} /tmp/{dev}.conf; ip addr add {a} dev {dev}; ip link set {dev} up mtu 1420")
time.sleep(2); up(v, conf); v.sh('ip route add 192.168.77.0/24 dev wgp; ip route add 10.8.0.0/24 dev wgp')
o = v.sh('ping -c 3 -W 2 10.8.0.1', 15); check('handshake and ping to the router through the tunnel', '3 packets received' in o, o + v.sh('wg show'))
serve(c, 7000, 'hello-from-inside'); o = v.sh(f"wget -T 5 -q -O - http://{s.L['ip']}:7000/", 12); check('phone reaches a device at home', 'hello' in o, o)
o = v.sh('wget -T 5 -q -O - http://192.168.77.1/ | head -n 3'); check('phone reaches the admin page', 'html' in o, o); check('status shows the peer', S()['wg'][0]['ago'] > 0 and S()['wg'][0]['rx'] > 0, S()['wg'])
st, j2 = w('wgpeer', {'name': 'laptop', 'split': '1'}); check('second device gets its own address and only home routes', '10.8.0.3/32' in j2['conf'] and '0.0.0.0/0' not in j2['conf'], j2)
k = next(x for x in w('config')[1] if x.startswith('wg.peer.') and 'phone' in w('config')[1][x]); w('set', {k: ''}); time.sleep(2); o = v.sh('ping -c 2 -W 2 10.8.0.1', 15); check('removed phone is locked out', ' 0 packets received' in o, o)
bad = conf.replace(re.search('PrivateKey = (.*)', conf)[1], v.sh('wg genkey').strip().split()[-1]); up(v, bad); v.sh('ip route add 10.8.0.0/24 dev wgp'); o = v.sh('ping -c 2 -W 2 10.8.0.1', 15); check('unknown key gets nothing', 'transfer: 0 B received' in re.sub('\x1b\\[[0-9;]*m', '', v.sh('wg show wgp')), o + v.sh('wg show wgp')); v.sh('ip link del wgp')
# --- client: the ISP machine plays VPN provider
sk, ck = [v.sh('wg genkey').strip().split()[-1] for _ in 'ab']; pub = lambda k: v.sh(f'echo {k} | wg pubkey').strip().split()[-1]
v.sh(f"echo {sk} > /tmp/sk; ip link add wgs type wireguard; wg set wgs listen-port 51999 private-key /tmp/sk peer {pub(ck)} allowed-ips 10.99.0.2/32; ip addr add 10.99.0.1/24 dev wgs; ip link set wgs up")
check('VPN client saved', w('set', {'vpn.on': '1', 'vpn.all': '1', 'vpn.key': ck, 'vpn.ip': '10.99.0.2/32', 'vpn.peer': pub(sk), 'vpn.host': 'vpn.example:51999', 'vpn.nets': '0.0.0.0/0'})[0] == 200)
check('tunnel comes up (server found by name)', until(lambda: S().get('vpn') and S()['vpn'][0]['ago'] > 0, 40), (S().get('vpn'), r.sh('a8 log')[-600:]))
o = c.sh('wget -T 5 -q -O - http://93.184.215.5/', 12); check('home traffic comes out of the VPN', 'you are 10.99.0.2' in o, o + r.sh('ip rule; ip route show table 51'))
v.sh('ip link set wgs down'); t = time.time(); o = c.sh('wget -T 4 -q -O - http://93.184.215.5/', 12); check('VPN down: traffic stops instead of leaking', 'you are' not in o and not s.wan.count(lambda f: f[12:14] == b'\x08\0' and f[23] == 6 and f[30:34] == ip4('93.184.215.5') and f[36:38] == b'\0\x50', t), o)
w('set', {'vpn.on': '0'}); check('VPN off: direct again', until(lambda: wip in c.sh('wget -T 5 -q -O - http://93.184.215.5/', 12), 20))
# --- shaping
def speed(): v.sh('dd if=/dev/zero of=/tmp/big bs=1M count=6 2>/dev/null; mkdir -p /www; mv /tmp/big /www/; pidof httpd || httpd -p 8088 -h /www'); t = time.time(); c.sh('wget -q -O /dev/null http://93.184.215.5:8088/big; echo $?', 120); return 6 * 8.39 / (time.time() - t)
a = speed(); w('set', {'sqm.on': '1', 'sqm.down': '4000', 'sqm.up': '2000'}); time.sleep(2); b = speed(); check('traffic shaping holds 4 Mbit/s', 2.5 < b < 4.6 and a > b * 1.5, f'{a:.1f} -> {b:.1f} Mbit/s'); w('set', {'sqm.on': '0'}); time.sleep(2); x = speed(); check('and is gone when switched off', x > b * 1.5, f'{x:.1f}')
# --- SSH
c.sh('mkdir -p /root /.ssh; dropbearkey -t ed25519 -f /tmp/k >/dev/null 2>&1; dropbearkey -t ed25519 -f /tmp/k2 >/dev/null 2>&1'); pub = re.search(r'ssh-ed25519 \S+', c.sh('dropbearkey -y -f /tmp/k'))[0]
check('SSH closed before it is switched on', 'rc 1' in c.sh('nc -w 2 192.168.77.1 22 </dev/null; echo rc $?'))
check('SSH needs a key', w('set', {'ssh.on': '1'})[0] == 400); check('SSH on', w('set', {'ssh.on': '1', 'ssh.key.0': pub})[0] == 200); time.sleep(3)
ssh = lambda k, cmd: c.sh(f"dbclient -y -y -T {k} root@192.168.77.1 '{cmd}' </dev/null 2>&1", 30)
o = ssh('-i /tmp/k', 'echo uid=$(cat /proc/self/loginuid 2>/dev/null)0; whoami; a8 status'); check('SSH login with the key', 'version' in o, o); o = ssh('-i /tmp/k2', 'a8 status'); check('wrong key refused', 'version' not in o, o); o = ssh('', 'a8 status'); check('no password login offered', 'version' not in o and 'password' not in o.lower(), o)
print(r.sh('free; ps -o pid,user,rss,args | grep -v "\\["')); print(json.dumps(w('log')[1][-12:])); print(f'{sum(x[1] for x in res)} of {len(res)} passed; failed: {[n for n, ok in res if not ok]}')
