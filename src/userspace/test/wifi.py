# SPDX-License-Identifier: GPL-2.0-or-later
"""Wi-Fi with simulated radios (mac80211_hwsim): set-up network, WPA2/WPA3, guest, and what happens without a radio.
The station lives in the router machine itself (radio 3), because simulated radios cannot cross machines."""
import sys; sys.path.insert(0, '/w/src/userspace/test')
from scene import *
s = Scene(); s.lan = Wire(5002, '02:00:00:00:00:98'); r = router(cmd='mac80211_hwsim.radios=3'); c = client_vm(); client_up(c); shell(r); lease(c); w = Web()
until(lambda: w('hello')[0] == 200, 20)
S = lambda: json.loads(r.sh('a8 status').split(' ', 1)[1])
def sta(net, freq=None, t=25, get=''):
    """join as a client; returns wpa_supplicant's status text"""
    r.sh('kill $(cat /run/tmp/wp) 2>/dev/null; sleep 1; rm -f /run/tmp/wp')
    conf = 'ctrl_interface=/run/tmp/wpa\nsae_pwe=2\ncountry=US\nnetwork={\n' + '\n'.join(net) + '\n}\n'
    r.sh("cat > /run/tmp/w.conf <<'X'\n" + conf + 'X'); r.sh('/mnt/wpas -B -P /run/tmp/wp -i wlan2 -c /run/tmp/w.conf >/run/tmp/wlog 2>&1')
    return until(lambda: (lambda o: o if 'wpa_state=COMPLETED' in o else None)(r.sh('/mnt/wpacli -p /run/tmp/wpa status')), t) or r.sh('tail -n 6 /run/tmp/wlog; /mnt/wpacli -p /run/tmp/wpa status')
def dhcp(): return r.sh('/mnt/busybox timeout 14 udhcpc -i wlan2 -n -q -t 5 -T 2 -s /bin/true 2>&1 | tail -n 2', 40)
print(r.sh('a8 log')[-900:]); j = S(); print(j['radios'], j['wifi'])
check('both bands found', [x['five'] for x in j['radios']] == [False, True], j['radios'])
check('before set-up only the 2.4 GHz set-up network is on', until(lambda: [x['on'] for x in S()['radios']] == [True, False], 15))
conf = r.sh('cat /run/a8/ap-wlan0.conf'); ssid = bytes.fromhex(re.search(r'ssid2=(\w+)', conf)[1]).decode(); print(ssid)
check('set-up network is WPA3 only', 'wpa_key_mgmt=SAE\n' in conf and 'ieee80211w=2' in conf)
o = sta([f'ssid="{ssid}"', 'key_mgmt=SAE', f'sae_password="{PIN}"', 'ieee80211w=2']); check('join set-up network with the PIN (WPA3-SAE)', 'key_mgmt=SAE' in o and 'pmf=2' in o, o)
check('and get an address', 'lease of 192.168.77.' in dhcp())
o = sta([f'ssid="{ssid}"', 'key_mgmt=SAE', 'sae_password="00000000"', 'ieee80211w=2'], t=8); check('wrong PIN refused', 'COMPLETED' not in o)
o = sta([f'ssid="{ssid}"', 'key_mgmt=WPA-PSK', f'psk="{PIN}"'], t=6); check('no WPA2 on the set-up network', 'COMPLETED' not in o)
check('set-up done', w('setup', {'password': PW, 'ssid': 'Haus "é"', 'key': KEY})[0] == 200)
check('both radios on after set-up', until(lambda: all(x['on'] for x in S()['radios']), 25), S()['radios'])
hx = 'Haus "é"'.encode().hex()
o = sta([f'ssid={hx}', 'key_mgmt=SAE', f'sae_password="{KEY}"', 'ieee80211w=2', 'freq_list=2412 2417 2422 2427 2432 2437 2442 2447 2452 2457 2462']); check('WPA3 on 2.4 GHz', 'key_mgmt=SAE' in o and 'freq=24' in o, o); check('address over Wi-Fi', 'lease of 192.168.77.' in dhcp())
d = w('devices')[1]; check('device list shows the station with signal', any(x['signal'] for x in d), d)
o = sta([f'ssid={hx}', 'key_mgmt=WPA-PSK', f'psk="{KEY}"', 'freq_list=2412 2417 2422 2427 2432 2437 2442 2447 2452 2457 2462']); check('WPA2 in mixed mode', 'WPA2-PSK' in o, o)
o = sta([f'ssid={hx}', 'key_mgmt=SAE', f'sae_password="{KEY}"', 'ieee80211w=2', 'freq_list=5180']); check('WPA3 on 5 GHz channel 36', 'freq=5180' in o, o); check('address over 5 GHz', 'lease of 192.168.77.' in dhcp())
check('80 MHz wide', 'secondary' in r.sh('/mnt/wpacli -p /run/tmp/wpa signal_poll') or 'WIDTH=80' in r.sh('/mnt/wpacli -p /run/tmp/wpa signal_poll'), r.sh('/mnt/wpacli -p /run/tmp/wpa signal_poll'))
for ch in ('52', '100', '144'): check(f'radar channel {ch} refused', w('set', {'wifi.chan5': ch})[0] == 400)
for ch in ('12', '13', '14'): check(f'2.4 GHz channel {ch} refused', w('set', {'wifi.chan2': ch})[0] == 400)
check('channel 149 and WPA3 only', w('set', {'wifi.chan5': '149', 'wifi.sec': 'wpa3', 'guest.on': '1', 'guest.ssid': 'Gast', 'guest.key': 'gast zugang 1'})[0] == 200); time.sleep(6)
o = sta([f'ssid={hx}', 'key_mgmt=SAE', f'sae_password="{KEY}"', 'ieee80211w=2', 'freq_list=5745']); check('WPA3 on channel 149', 'freq=5745' in o, o)
o = sta([f'ssid={hx}', 'key_mgmt=WPA-PSK', f'psk="{KEY}"'], t=8); check('WPA2 refused in WPA3-only mode', 'COMPLETED' not in o)
o = sta(['ssid="Gast"', 'key_mgmt=SAE', 'sae_password="gast zugang 1"', 'ieee80211w=2']); check('guest network joins', 'ssid=Gast' in o, o); check('guest gets a guest address', 'lease of 192.168.50.' in dhcp())
x = r.sh('cat /sys/class/net/wlan0-guest/brport/isolated /sys/class/net/wlan1-guest/brport/isolated').split(); check('guest ports of both bands are isolated from each other', x[:2] == ['1', '1'], x)
print(r.sh('free; ps -o pid,user,rss,args | grep -v "\\["')); print(r.sh('a8 log')[-1500:])
# "automatic" listens first: with a neighbour on the air it must stay away from it
def neighbour(ch, mode):
    r.sh('kill $(cat /run/tmp/wp /run/tmp/nb) 2>/dev/null; sleep 1; rm -f /run/tmp/wp /run/tmp/nb')
    r.sh(f"printf 'interface=wlan2\ndriver=nl80211\nssid=Neighbour\ncountry_code=US\nhw_mode={mode}\nchannel={ch}\nieee80211n=1\nwmm_enabled=1\n' > /run/tmp/nb.conf"); r.sh('hostapd -B -P /run/tmp/nb /run/tmp/nb.conf >/run/tmp/nb.log 2>&1'); time.sleep(1)
def logl(): return json.loads(r.sh('a8 log').split(' ', 1)[1])
def auto(band, fixed):
    w('set', {f'wifi.chan{band}': fixed}); time.sleep(4); L = lambda: [x.split(' ', 1)[1] for x in logl() if 'automatic channel' in x and ('5 GHz' if band == 5 else '2.4 GHz') in x]; n = len(L()); t = time.time(); w('set', {f'wifi.chan{band}': '0'}); time.sleep(.7)
    x = [x for x in S()['radios'] if x['five'] == (band == 5)][0]; check('says that it is listening', not x['on'] and 'listening' in x.get('why', ''), x)
    until(lambda: len(L()) > n, 20); l = L()[-1]; print(l); ok = until(lambda: [x['on'] for x in S()['radios'] if x['five'] == (band == 5)][0], 15); print(f'{time.time() - t:.0f} s'); return int(re.search(r'automatic channel (\d+)', l)[1]), ok, l
neighbour(5, 'g'); c, ok, l = auto(2, '1'); check('2.4 GHz: away from the neighbour on 5', 9 <= c <= 11 and ok, l); check('the network is really there', f'channel={c}' in r.sh('cat /run/a8/ap-wlan0.conf').split('\n'), c)
neighbour(11, 'g'); c, ok, l = auto(2, '1'); check('2.4 GHz: away from the neighbour on 11, not 1 to 3', 4 <= c <= 6 and ok, l)
neighbour(40, 'a'); c, ok, l = auto(5, '149'); check('5 GHz: other block than the neighbour', c >= 149 and ok, l)
neighbour(153, 'a'); c, ok, l = auto(5, '149'); check('5 GHz: and back', c < 149 and ok, l)
w('set', {'wifi.chan2': '1'}); time.sleep(3); w('set', {'wifi.chan2': '0'}); time.sleep(1); w('set', {'wifi.chan2': '8'}); check('a fixed channel chosen while listening wins', until(lambda: S()['radios'][0]['on'], 12) and 'channel=8' in r.sh('cat /run/a8/ap-wlan0.conf').split('\n')); time.sleep(6); check('and stays', S()['radios'][0]['on'] and not r.sh('ps -o args | grep "[a]8 channel"').strip(), S()['radios'])
w('set', {'wifi.chan2': '0'}); time.sleep(1.5); print(r.sh('for p in /proc/[0-9]*; do read -r l < $p/cmdline; case "$l" in *a8*channel*wlan0*) kill -STOP ${p#/proc/}; echo stopped ${p#/proc/};; esac; done 2>/dev/null'))
t = time.time(); x = until(lambda: S()['radios'][0]['on'], 45); print(f'{time.time() - t:.0f} s', logl()[-6:]); check('listening hangs: starts on the usual channel after 25 s', x and any('could not be measured' in x for x in logl()))
w('set', {'wifi.on2': '0', 'wifi.on5': '0'}); check('Wi-Fi can be switched off', until(lambda: not any(x['on'] for x in S()['radios']), 15))
print(f'{sum(x[1] for x in res)} of {len(res)} passed; failed: {[n for n, ok in res if not ok]}')
