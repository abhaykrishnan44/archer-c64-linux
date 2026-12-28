# SPDX-License-Identifier: GPL-2.0-or-later
"""The internet over somebody else's Wi-Fi: 5 GHz radio = client of that network, 2.4 GHz radio = own network. Simulated radios cannot
cross machines, so the foreign access point runs inside the router machine on radio 4 and is bridged to the provider's wire.
Run: test/run uplink [part]    part = main | guard | small | mute"""
import sys; sys.path.insert(0, '/w/src/userspace/test')
from scene import *
import lab
PART = sys.argv[1] if len(sys.argv) > 1 else 'main'; UP, UPKEY, F = 'upstream test', 'uplink "pass" #1\\', T + '/flash.bin'
done = lambda: print(f'{sum(x[1] for x in res)} of {len(res)} passed; failed: {[n for n, ok in res if not ok]}')
def start(radios, **kw):
    """router machine with one more card for the foreign network; it is unplugged until it has left the home bridge"""
    a = nic(5001, '02:00:00:00:00:a7'); p = next(p for p, m in HUB[5001].items() if m.endswith(':a7')); HUB[5001].pop(p)
    r = router(cmd=f'mac80211_hwsim.radios={radios}', extra=a, **kw); shell(r)
    r.sh('for i in /sys/class/net/eth*; do [ $(cat $i/address) = 02:00:00:00:00:a7 ] && A=${i##*/}; done; B=/mnt/busybox; $B ip link set $A nomaster; $B ip link set $A down; $B ip link set $A name air0; $B ip link add br-air type bridge; $B ip link set air0 master br-air; $B ip link set air0 up; $B ip link set br-air up')
    HUB[5001][p] = '02:00:00:00:00:a7'; lamps(r); return r
def air(r, chan=157, key=UPKEY, ssid=UP):
    airoff(r); five = chan > 14
    r.sh("cat > /run/tmp/air.conf <<'X'\n" + f'interface=wlan3\nbridge=br-air\ndriver=nl80211\nssid={ssid}\ncountry_code=US\nhw_mode={"a" if five else "g"}\nchannel={chan}\nieee80211n=1\nwmm_enabled=1\nwpa=2\nwpa_key_mgmt=WPA-PSK\nrsn_pairwise=CCMP\nwpa_passphrase={key}\nX')
    r.sh('hostapd -B -P /run/tmp/air.pid /run/tmp/air.conf >/run/tmp/air.log 2>&1'); time.sleep(1)
LAMPS = ('green:power', 'green:wlan2g', 'green:wlan5g', 'green:lan', 'green:wan', 'orange:wan')
def lamps(r): # the lab machine has no front lights: real light devices of the kernel without a lamp behind them
    for n in LAMPS: r.sh(f"printf '{n}" + '\\000' * (64 - len(n)) + f"\\001\\000\\000\\000' > /run/tmp/led{LAMPS.index(n)}; (dd if=/run/tmp/led{LAMPS.index(n)} bs=68 count=1 >&7 2>/dev/null; exec /mnt/busybox sleep 99999) 7<>/dev/uleds >/dev/null 2>&1 &")
    time.sleep(2)
def lit(r):
    o = r.sh('for n in ' + ' '.join(LAMPS) + '; do d=/sys/class/leds/$n; echo $(cat $d/brightness) $(cat $d/delay_on 2>/dev/null || echo -); done').split('\n')
    v = [x.split() for x in o if len(x.split()) == 2][:6]; return ' '.join('?' if len(x) != 2 else 'blink' + x[1] if x[1] != '-' else 'on' if x[0] != '0' else 'off' for x in v)
both = []
def lights(r, name, want, t=12): # order: power, 2.4 GHz, 5 GHz, LAN, internet green, orange
    def ok(): x = lit(r); y = x.split(); both.append(x) if len(y) == 6 and y[4] != 'off' and y[5] != 'off' else None; return x == want
    check(f'lights: {name}', until(ok, t), lit(r))
airoff = lambda r: r.sh('kill $(cat /run/tmp/air.pid 2>/dev/null) 2>/dev/null; /mnt/busybox sleep 1')
def provider(v, net): # what the foreign network hands out
    v.sh(f'kill $(cat /tmp/dm.pid); ip addr flush dev $W; ip addr add 198.51.100.1/24 dev $W; ip addr add {net}.1/24 dev $W; for n in 162.159.200.0/24 216.239.35.0/24 129.6.15.0/24; do ip route replace $n via 198.51.100.2; done; sleep 1; dnsmasq -u root -p 0 -i $W --dhcp-range={net}.50,{net}.60,255.255.255.0,600 --dhcp-option=3,{net}.1 --dhcp-option=6,198.51.100.2 -l /tmp/leases{net} -x /tmp/dm.pid')
def client24(r, ssid, key): # a phone on the 2.4 GHz network
    r.sh('kill $(cat /run/tmp/wp) 2>/dev/null; /mnt/busybox sleep 1')
    r.sh("cat > /run/tmp/w.conf <<'X'\n" + f'ctrl_interface=/run/tmp/wpa\nsae_pwe=2\nnetwork={{\nssid="{ssid}"\nkey_mgmt=WPA-PSK\npsk="{key}"\n}}\nX'); r.sh('/mnt/wpas -B -P /run/tmp/wp -i wlan2 -c /run/tmp/w.conf >/run/tmp/wlog 2>&1')
    o = until(lambda: (lambda o: o if 'wpa_state=COMPLETED' in o else None)(r.sh('/mnt/wpacli -p /run/tmp/wpa status')), 25) or ''
    return o, r.sh('/mnt/busybox timeout 14 udhcpc -i wlan2 -n -q -t 5 -T 2 -s /bin/true 2>&1 | tail -n 2', 40)
con = lambda r: json.loads(r.sh('a8 status').split(' ', 1)[1])
if PART == 'small': # the 5 GHz radio is missing, and settings saved by the previous firmware
    text = b'admin.pass=x\nsetup.done=1\nuplink.key=some password\nuplink.on=1\nuplink.ssid=upstream\nwifi.key=wifi for everyone\nwifi.ssid=Old\n'
    h = b'A8CONF1\n' + struct.pack('<II', 7, len(text)); conf = h + b'\0' * 16 + hashlib.blake2b(h + text, digest_size=32).digest() + text
    lab.make_flash(F); f = bytearray(rd(F)); f[0x3e8000:0x3e8000 + len(conf)] = conf; open(F, 'wb').write(f); img = rd(f'{L}/fw1.bin')[20:]; off, ln = struct.unpack('>II', img[64:72]); lab.ROOT = (0x25000 + off, (ln + 4095) & ~4095)
    lan = Wire(5002, '02:00:00:00:00:98'); r = router(fresh=False, cmd='mac80211_hwsim.radios=1'); c = client_vm(); client_up(c); shell(r); l = lease(c); w = Web()
    check('settings saved by the old firmware are read', 'settings loaded' in r.sh('a8 log')); check('its home address was never stored, so the new one applies', l.get('router') == '192.168.77.1' and l['ip'].startswith('192.168.77.'), l); check('the page answers there and knows it was set up', until(lambda: w('hello')[0] == 200 and w('hello')[1]['setup'], 20))
    j = until(lambda: (lambda j: j if j['radios'] and j['radios'][0]['on'] else None)(con(r)), 40) or con(r); check('5 GHz missing: the own 2.4 GHz network runs', j['radios'] and [x['five'] for x in j['radios']] == [False] and j['radios'][0]['on'], j['radios'])
    lamps(r); lights(r, 'no 5 GHz radio: 2.4 on, 5 off, no internet', 'on on off on off off')
    check('and the page says why there is no internet', 'radio for this band' in j['wan']['wifi']['why'] and not j['wan']['cable'], j['wan']['wifi']); check('nothing keeps restarting', all(v == 1 for k, v in j['svc'].items()), j['svc'])
    r.sh('a8 set \'{"uplink.on":"0"}\''); time.sleep(5); check('switching back to the internet port works without the radio', con(r)['wan']['cable'], con(r)['wan']); done(); sys.exit()
wan = Wire(5001, '02:00:00:00:00:99'); lan = Wire(5002, '02:00:00:00:00:98'); I = Isp(wan); dot = Dot('good')
r = start(4); v = isp_vm(); c = client_vm(); isp_up(v); client_up(c); lease(c); w = Web(); until(lambda: w('hello')[0] == 200, 20)
S = lambda: w('status')[1]; W_ = lambda: S()['wan']; online = lambda t=60: until(lambda: W_()['cable'] and W_()['ip'], t); page = lambda t=20: until(lambda: (lambda o: o if 'you are' in o else None)(c.sh('wget -T 5 -q -O - http://93.184.215.5/')), t)
on = {'uplink.on': '1', 'uplink.ssid': UP, 'uplink.key': UPKEY}
check('set-up', w('setup', {'password': PW, 'ssid': 'A8-test', 'key': KEY})[0] == 200)
if PART == 'guard': # the note on the flash chip that keeps a crashing radio off
    air(r); until(lambda: len(S()['radios']) == 2, 30); w('set', on); check('online over Wi-Fi', online()); b = rd(F); check('a note is on the chip before the radio takes the new job', b'radio.state=try ' in b[0x3e8000:0x3fe000])
    r.stop(); r2 = router(fresh=False, cmd='mac80211_hwsim.radios=3'); shell(r2); lease(c); until(lambda: w('hello')[0] == 200, 30); w('login', {'password': PW}); j = S(); check('after a crash in the first minute the radio stays off', 'kept off' in j['wifi'] and not j['radios'], j['wifi']); lamps(r2); lights(r2, 'radio kept off', 'on off off on off off'); check('the wired side works', j['firewall'] and w('config')[0] == 200)
    r2.stop(); r2 = router(fresh=False, cmd='mac80211_hwsim.radios=3'); shell(r2); lease(c); until(lambda: w('hello')[0] == 200, 30); w('login', {'password': PW}); check('and stays off at the next start, too', 'kept off' in S()['wifi'], S()['wifi'])
    check('"Try again" starts it', w('radio')[0] == 200 and until(lambda: len(S()['radios']) == 2 and any(x['on'] for x in S()['radios']), 30), S()['wifi']); time.sleep(64); check('after a minute without a crash the note changes', until(lambda: re.search(rb'radio.state=ok ', rd(F)[0x3e8000:0x3fe000]), 20))
    n = rd(F); r2.stop(); r2 = router(fresh=False, cmd='mac80211_hwsim.radios=3'); shell(r2); lease(c); until(lambda: w('hello')[0] == 200, 30); w('login', {'password': PW}); check('then it starts by itself again', until(lambda: any(x['on'] for x in S()['radios']), 30), S()['wifi']); time.sleep(65); check('and nothing more is written to the chip', rd(F)[0x3e8000:0x3fe000] == n[0x3e8000:0x3fe000])
    check('the radio can be switched off for good', w('set', {'wifi.radio': '0'})[0] == 200); time.sleep(2); check('and says so', S()['wifi'] == 'switched off' and not S()['radios'], S()['wifi']); r2.stop(); r2 = router(fresh=False, cmd='mac80211_hwsim.radios=3'); shell(r2); lease(c); until(lambda: w('hello')[0] == 200, 30); w('login', {'password': PW}); time.sleep(3); check('also after a restart', S()['wifi'] == 'switched off'); check('and on again', w('set', {'wifi.radio': '1'})[0] == 200 and until(lambda: any(x['on'] for x in S()['radios']), 30), S()['wifi']); done(); sys.exit()
if PART == 'mute': # joined, but the other router answers nothing any more, as with a radio that is stuck (0.3-r9 and older)
    lg = lambda s: r.sh('a8 log').count(s); far = lambda on: r.sh(f'/mnt/busybox ip link set air0 {"up" if on else "down"}'); R = 'restarting the Wi-Fi'
    air(r); until(lambda: len(S()['radios']) == 2, 30); w('set', on); check('online over Wi-Fi', online() and page() and until(lambda: S()['online'], 60)); check('own network sends broadcasts to each station', 'multicast_to_unicast=1' in r.sh('cat /run/a8/ap-wlan0.conf'), r.sh('cat /run/a8/ap-wlan0.conf')[-200:].replace(KEY, '*'))
    n = S()['svc']; far(0); t = time.time(); check('silence is noticed and the Wi-Fi restarted', until(lambda: lg(R) == 1, 120), r.sh('a8 log')[-400:]); print(f'{time.time() - t:.0f} s'); time.sleep(4); k = S()['svc']; print(n, k); check('both Wi-Fi programs, nothing else', {x for x in k if k[x] != n.get(x)} == {'wifi2', 'uplink'}, (n, k)); check('only once so far', lg(R) == 1)
    far(1); check('back online', online() and until(page, 40)); check('and it says so', until(lambda: lg('answers again') == 1, 40)); check('own network is back', until(lambda: S()['radios'][0]['on'], 30))
    far(0); t = time.time(); check('a second time: Wi-Fi first', until(lambda: lg(R) == 2, 120)); check('then once more', until(lambda: lg(R) == 3, 150)); 
    try: r.wait('reboot: Restarting system', 260); ok = True
    except TimeoutError: ok = False
    check('then the router restarts', ok); print(f'{time.time() - t:.0f} s'); done(); sys.exit()
check('wired internet first', page(30) and online()); lights(r, 'internet through the port', 'on on on on on off', 40); air(r); until(lambda: all(x['on'] for x in S()['radios']) and len(S()['radios']) == 2, 30)
check('status says that the internet works', S()['online'])
# --- join
check('needs a name and a password', w('set', {'uplink.on': '1'})[0] == 400); check('not together with PPPoE', w('set', {**on, 'wan.proto': 'pppoe', 'wan.user': 'a', 'wan.pass': 'b'})[0] == 400); t = time.time()
check('saved', w('set', on)[0] == 200); check('joined on 5 GHz and got an address', online(), S()['wan']); print(f'{time.time() - t:.0f} s'); j = S(); print(json.dumps(j['wan'])); u = j['wan'].get('wifi', {}); check('status: network, channel, signal, link rate', u.get('ssid') == UP and u.get('chan') == 157 and int(u.get('signal') or 0) < 0 and 'Mbit/s' in u.get('link', ''), u)
check('the password is not shown', w('config')[1]['uplink.key'] == '********' and UPKEY not in json.dumps(w('log')[1]))
lights(r, 'internet over 5 GHz', 'on on on on on off', 20); o = page(); check('the wired client reaches the internet through it, translated', o and f"you are {W_()['ip']}" in o, o); check('names resolve through encrypted DNS', '93.184.215.5' in (until(lambda: (lambda o: o if '215.5' in o else None)(c.sh('nslookup -type=a www.example.com 192.168.77.1', 15)), 30) or '') and I.dns == 0)
check('the internet port is down meanwhile', r.sh('cat /sys/class/net/eth0/flags').split() == ['0x1002'], r.sh('cat /sys/class/net/eth0/flags')); check('own network on 2.4 GHz only', [x['on'] for x in S()['radios']] == [True, False], S()['radios']); apc = re.search(r'\nchannel=(\d+)', r.sh('cat /run/a8/ap-wlan0.conf')); check('on a measured channel', apc and 4 <= int(apc[1]) <= 11, apc and apc[1])
o, l = client24(r, 'A8-test', KEY); check('a phone joins it and gets a home address', 'COMPLETED' in o and 'lease of 192.168.77.' in l, (o, l)); check('the uplink is not part of the home bridge', 'uplink' not in r.sh('ls /sys/class/net/br-lan/brif'), r.sh('ls /sys/class/net/br-lan/brif'))
ul = r.sh('/mnt/busybox ip link show uplink; nft list 2>/dev/null; a8 log').splitlines(); check('no firewall or network complaint', not [x for x in ul if 'FIREWALL' in x or 'problem' in x], [x for x in ul if 'problem' in x])
# --- nothing from the uplink side gets in
wip = W_()['ip']; m = mac(r.sh('cat /sys/class/net/uplink/address').split()[0]); print('uplink', m.hex(':'), wip)
def syn(dst, port): t = time.time(); wan.send(m, 0x800, ipv4(ip4('198.51.100.2'), ip4(dst), 6, tcpsyn(ip4('198.51.100.2'), ip4(dst), 40000, port))); time.sleep(.3); a = [f for ts, f in wan.seen if ts >= t and f[6:12] == m and f[12:14] == b'\x08\0' and f[23] == 6 and f[34:36] == struct.pack('>H', port)]; return f'{a[0][47]:#x}' if a else None
check('no open ports towards the uplink', not [p for p in (21, 22, 23, 53, 80, 443, 5353, 8080, 51820) if syn(wip, p)]); check('the router does send there at all', wan.count(lambda f: f[6:12] == m) > 0)
hip = lease(c)['ip']; t0 = time.time(); inside = (ip4('198.51.100.2'), ip4('192.168.77.99'))
for a in inside: wan.send(m, 0x800, ipv4(a, ip4(hip), 6, tcpsyn(a, ip4(hip), 41000, 80))); wan.send(m, 0x800, ipv4(a, ip4(hip), 17, udp(a, ip4(hip), 5, 5, b'x'))); wan.send(m, 0x800, ipv4(a, ip4('192.168.77.1'), 6, tcpsyn(a, ip4('192.168.77.1'), 41001, 80)))
wan.send(m, 0x800, ipv4(inside[0], ip4(wip), 1, (lambda b: b[:2] + struct.pack('>H', csum(b)) + b[4:])(b'\x08\0\0\0\0\1\0\1abcd')))
disc = b'\1\1\6\0' + b'\1\2\3\4' + b'\0\0\x80\0' + b'\0' * 16 + mac('02:00:00:00:00:77') + b'\0' * 10 + b'\0' * 192 + b'\x63\x82\x53\x63\x35\1\1\xff'; wan.send('ff:ff:ff:ff:ff:ff', 0x800, ipv4(b'\0' * 4, b'\xff' * 4, 17, udp(b'\0' * 4, b'\xff' * 4, 68, 67, disc)))
wan.send('ff:ff:ff:ff:ff:ff', 0x88b5, b'layer two from outside'); time.sleep(1.5)
check('nothing from there reaches the home side', not lan.count(lambda f: f[12:14] == b'\x08\0' and f[26:30] in inside or f[12:14] == b'\x88\xb5' or f[6:12] == mac('02:00:00:00:00:77'), t0)); check('no answer to ping, spoofed page requests or DHCP', not wan.count(lambda f: f[6:12] == m and f[12:14] == b'\x08\0' and (f[23] == 1 and f[34] == 0 or f[23] == 6 and f[47] == 0x12 or f[23] == 17 and f[34:36] == b'\0\x43'), t0))
t0 = time.time(); lan.send('ff:ff:ff:ff:ff:ff', 0x88b6, b'layer two from inside'); time.sleep(1); check('and no home broadcast leaves', not wan.count(lambda f: f[12:14] == b'\x88\xb6', t0))
serve(c, 7000, 'hello-from-inside'); w('set', {'fwd.0': f'1|test|tcp|8000|{hip}|7000'}); time.sleep(3); o = v.sh(f'wget -T 5 -q -O - http://{wip}:8000/', 12); check('a port forward works over Wi-Fi as over the cable', 'hello-from-inside' in o, o); w('set', {'fwd.0': ''})
check('shaping works on it', w('set', {'sqm.on': '1', 'sqm.down': '20000', 'sqm.up': '10000'})[0] == 200); time.sleep(3); check('and traffic still flows', page() and 'shaping:' not in r.sh('a8 log')); w('set', {'sqm.on': '0'}); time.sleep(3)
# --- numbers for tuning
d = w('diag')[1]['text']; check('diagnosis: signal, rates, retries, load, kernel log', all(x in d for x in ('uplink peer', 'retries', 'Mbit/s', '==== softirqs', '==== kernel', 'cfg80211', UP))); check('diagnosis holds no passwords', not any(x in d for x in (UPKEY, KEY, PW))); print(len(d), 'bytes of diagnosis')
o = w.raw('POST', '/api/blast', b'{"mb":"8"}', t=60); check('speed test towards the client', o[0] == 200 and len(o[1]) == 8 << 20); o = w('sink', b'x' * (4 << 20), t=60); check('speed test from the client', o[0] == 200 and o[1]['bytes'] == 4 << 20, o); n = Web(); check('both need a login', n.raw('POST', '/api/blast', b'{"mb":"1"}')[0] == 401 and n('sink', b'x')[0] == 401 and n('diag')[0] == 401); check('the page answers during a test', (lambda t: (t.start(), time.sleep(1), w('hello', t=10)[0] == 200, t.join(90))[2])(threading.Thread(target=lambda: w.raw('POST', '/api/blast', b'{"mb":"60"}', t=90))))
# --- wrong password
w('set', {'uplink.key': 'not the password'}); x = until(lambda: 'password' in W_()['wifi']['why'], 60); check('wrong password: said so on the page', x, W_()['wifi']); lights(r, 'wrong password: 5 GHz blinks slowly, no internet', 'on on blink1000 on off off'); check('own network stays', S()['radios'][0]['on'] and 'COMPLETED' in r.sh('/mnt/wpacli -p /run/tmp/wpa status')); check('no internet meanwhile', not W_()['cable'] and not page(1)); w('set', {'uplink.key': UPKEY}); check('right password again: back', online() and page(), W_())
# --- network gone and back
airoff(r); check('uplink lost: noticed', until(lambda: not W_()['cable'], 30), W_()['wifi']); lights(r, 'uplink lost', 'on on blink1000 on off off'); time.sleep(8); check('page and own network keep working, reason given', 'looking' in W_()['wifi']['why'] and S()['radios'][0]['on'], W_()['wifi']); t = time.time(); air(r); check('and comes back by itself', online(90) and page()); lights(r, 'uplink back', 'on on on on on off', 30); print(f'back after {time.time() - t:.0f} s')
t = time.time(); air(r, chan=44); check('after a channel change it follows', until(lambda: W_()['cable'] and W_()['wifi']['chan'] == 44, 90) and page(), W_()['wifi']); print(f'{time.time() - t:.0f} s'); check('own network still on its channel', f'freq={2407 + 5 * int(apc[1])}' in r.sh('/mnt/wpacli -p /run/tmp/wpa status'))
# --- the uplink stays joined, but the internet behind it is gone
# (time servers blocked, name service still reachable: that is a working internet. Both silent: it is not.)
G = lambda: re.search('==== internet check\n(.*)', w('diag')[1]['text'])[1]; until(lambda: 'answered true' in G(), 40); I.mute = True; until(lambda: 'unanswered 3' in G(), 110); time.sleep(3); print(G(), I.ntp); lights(r, 'only the time servers are silent: still green', 'on on on on on off', 20)
v.sh('ip addr del 9.9.9.9/32 dev lo; ip addr del 149.112.112.112/32 dev lo'); t = time.time(); lights(r, 'joined but no internet: orange, not green', 'on on on on off on', 110); print(f'orange after {time.time() - t:.0f} s'); print(G(), I.ntp); check('status says so, too', not S()['online'] and W_()['cable']); check('a dead internet behind a router that answers restarts nothing', 'restarting the Wi-Fi' not in r.sh('a8 log'))
v.sh('ip addr add 9.9.9.9/32 dev lo; ip addr add 149.112.112.112/32 dev lo'); I.mute = False; t = time.time(); lights(r, 'internet back: green', 'on on on on on off', 100); print(f'green after {time.time() - t:.0f} s')
# --- address ranges
for net, ok in (('192.168.1', 1), ('192.168.0', 1), ('192.168.77', 0)):
    airoff(r); provider(v, net); until(lambda: not W_()['cable'], 30); r.sh('kill -USR2 $(pidof udhcpc); true'); air(r)
    if ok: check(f'an uplink with {net}.x works', until(lambda: W_()['ip'].startswith(net + '.'), 90) and page(), W_())
    else: check(f'an uplink with {net}.x is noticed as a clash', until(lambda: W_()['clash'], 90) and not W_()['ip'], W_()); lights(r, 'clash: orange', 'on on on on off on'); check('the page still works', w('hello')[0] == 200 and w('set', {'lan.ip': '192.168.10.1/24'})[0] == 200); time.sleep(4); lease(c); w('login', {'password': PW}); check('moving the home network cures it', until(lambda: json.loads(r.sh('a8 status').split(' ', 1)[1])['wan']['ip'].startswith(net), 30)); w('set', {'lan.ip': '192.168.77.1/24'}); r.sh("a8 set '{\"lan.ip\":\"192.168.77.1/24\"}'"); time.sleep(4); lease(c); until(lambda: w('hello')[0] == 200, 20); w('login', {'password': PW})
# --- 2.4 GHz as uplink, own network then on 5 GHz; and back to the cable
airoff(r); provider(v, '198.51.100'); air(r, chan=11); check('band is a choice: 2.4 GHz in', w('set', {'uplink.band': '2'})[0] == 200 and until(lambda: W_()['cable'] and W_()['wifi']['chan'] == 11 and W_()['ip'], 90), W_()); check('own network then on 5 GHz only', until(lambda: [x['on'] for x in S()['radios']] == [False, True], 20), S()['radios'])
w('set', {'uplink.on': '0'}); check('back to the internet port', until(lambda: 'wifi' not in W_() and W_()['cable'] and W_()['ip'], 60) and page(), W_()); check('both own networks return', until(lambda: [x['on'] for x in S()['radios']] == [True, True], 20), S()['radios']); check('the client interface is gone', 'uplink' not in r.sh('ls /sys/class/net'))
w('set', {'wifi.on2': '0'}); lights(r, 'own 2.4 GHz network switched off', 'on off on on on off', 30); w('set', {'wifi.radio': '0'}); lights(r, 'radio switched off', 'on off off on on off'); check('internet lights never both on', not both, both[:3])
x = r.sh('dmesg'); check('no kernel complaint', not re.search('WARNING:|BUG:|Oops|Out of memory', x), re.findall('.*(?:WARNING:|BUG:|Oops|Out of memory).*', x)[:3]); print(r.sh('free; ps -o pid,user,rss,args | grep -v "\\["')); print('\n'.join(w('log')[1][-60:])); done()
