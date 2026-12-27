# SPDX-License-Identifier: GPL-2.0-or-later
"""Settings storage, backup, firmware update and its guards, power cuts, factory reset, hostile page visitors."""
import sys; sys.path.insert(0, '/w/src/userspace/test')
from scene import *
import random
F = T + '/flash.bin'; s = scene(); r, c, w = s.r, s.c, s.w
def parts(): b = rd(F); return {'boot': b[:0x25000], 'profile': b[0x3fe000:0x3ff000], 'radio': b[0x3ff000:]}
P0 = parts(); same = lambda: parts() == P0; fwarea = lambda: rd(F)[0x25000:0x3e8000]
# --- backup and restore
w('set', {'sys.name': 'keller', 'fwd.0': '1|web|tcp|8000|192.168.77.10|80'}); st, b = w('backup', {'password': 'backup secret 1'}); check('backup', st == 200 and KEY not in b['data'] and 'A8BACKUP1' in b['data'])
w('set', {'sys.name': 'other', 'fwd.0': ''}); check('restore needs the right password', w('restore', {'data': b['data'], 'password': 'backup secret 2'})[0] == 400)
x = list(b['data']); x[60] = 'A' if x[60] != 'A' else 'B'; check('damaged backup refused', w('restore', {'data': ''.join(x), 'password': 'backup secret 1'})[0] == 400)
check('short backup password refused', w('backup', {'password': 'short'})[0] == 400)
check('restore', w('restore', {'data': b['data'], 'password': 'backup secret 1'})[0] == 200); check('restore logs everyone out', w('status')[0] == 401); time.sleep(4); until(lambda: w('hello')[0] == 200, 20)
check('log in again', w('login', {'password': PW})[0] == 200); k = w('config')[1]; check('settings are back', k['sys.name'] == 'keller' and '8000' in k.get('fwd.0', ''), k.get('fwd.0'))
# --- hostile visitors
def raw(q, t=4):
    k = socket.create_connection(('127.0.0.1', 8080), t); k.settimeout(t); b = b''
    try:
        k.sendall(q.replace('\\r', '\r').replace('\\n', '\n').replace('\\377\\376\\000\\001', '\xff\xfe\0\1').encode('latin1'))
        while len(b) < 300 and (d := k.recv(300)): b += d
    except OSError: pass
    k.close(); return b.decode('latin1')
for n, q in {'huge header': 'GET / HTTP/1.1\\r\\nHost: 192.168.77.1\\r\\nX: ' + 'a' * 9000, 'no such length': 'POST /api/login HTTP/1.1\\r\\nHost: 192.168.77.1\\r\\nX-A8: 1\\r\\nContent-Length: 99999999999999999999\\r\\n\\r\\n', 'negative length': 'POST /api/login HTTP/1.1\\r\\nHost: 192.168.77.1\\r\\nX-A8: 1\\r\\nContent-Length: -1\\r\\n\\r\\n', 'chunked': 'POST /api/login HTTP/1.1\\r\\nHost: 192.168.77.1\\r\\nX-A8: 1\\r\\nTransfer-Encoding: chunked\\r\\n\\r\\n0\\r\\n\\r\\n', 'two lengths': 'POST /api/login HTTP/1.1\\r\\nHost: 192.168.77.1\\r\\nX-A8: 1\\r\\nContent-Length: 2\\r\\nContent-Length: 40\\r\\n\\r\\n{}', 'path tricks': 'GET /../../etc/passwd HTTP/1.1\\r\\nHost: 192.168.77.1\\r\\n\\r\\n', 'binary': '\\377\\376\\000\\001\\n\\n'}.items():
    o = raw(q); check(f'refused: {n}', ' 200 ' not in o and 'root:' not in o, o[:60])
c.sh('for i in $(seq 60); do (sleep 25 | nc 192.168.77.1 80 >/dev/null 2>&1 &) ; done'); time.sleep(2); t0 = time.time(); ok = until(lambda: w('hello', t=5)[0] == 200, 40); check('60 silent connections do not block the page for long', ok and time.time() - t0 < 35, f'{time.time() - t0:.1f} s')
time.sleep(12); check('page process did not restart', w('status')[1]['svc']['web'] >= 1); print(r.sh('ps -o user,rss,args | grep "a8 "; dmesg | grep -i -E "oom|killed" | tail -n 3'))
# --- firmware files
up = lambda b: w('upload', b, t=60); good = rd(L + '/fw2-signed.bin'); before = fwarea()
bad = {'empty': b'', 'text': b'hello' * 5000, 'cut short': good[:-70000], 'one bit changed': good[:900000] + bytes([good[900000] ^ 1]) + good[900001:], 'too big': good + b'\0' * 0x200000, 'other device': good[:20] + b'\0' * 64 + good[84:]}
for n, b in bad.items():
    a = up(b); i = a[0]; f = w('flash', {'password': PW, 'unsigned': '1'})[0]; check(f'refused: {n}', i in (400, 413) and f == 400, (a, i, f))
i = up(rd(L + '/fw2-otherkey.bin')); check('signature by a foreign key is refused', i[0] == 400 and w('flash', {'password': PW, 'unsigned': '1'})[0] == 400, i)
i = up(rd(L + '/fw2.bin')); check('unsigned file is recognised as such and needs an explicit choice', i[1].get('signed') is False and w('flash', {'password': PW})[0] == 400, i)
i = up(good)[1]; check('signed file recognised', i.get('signed') is True and '0.2-test' in i.get('version', ''), i); check('update needs the password', w('flash', {'password': 'wrong one here'})[0] == 401)
check('flash untouched so far', fwarea() == before and same())
a = Web(); check('image check without login', a('image')[0] in (400, 401)); check('no upload without login', a('upload', b'x' * 1000)[0] == 401)
print(r.sh('free')); n0 = len(r.buf); got = strangers(c, s.L['ip']); check('somebody guesses passwords from many addresses, new ones are stopped', 429 in got, got)
t = time.time(); fr = w('flash', {'password': PW}); check('update starts all the same', fr[0] == 200, fr)
r.wait('firmware written, restarting', 200) if hasattr(r, 'wait') else 0; print(f'written in {time.time() - t:.0f} s'); time.sleep(3); r.stop()
check('boot loader, PROFILE and RADIO unchanged byte for byte', same()); img = rd(L + '/fw2.bin')[20:]; f2 = fwarea()
diff = [i for i in range(len(img)) if img[i] != f2[i]]; check('new firmware is in flash', len(diff) <= 160 and all(d < 0x200 for d in diff), (len(diff), diff[:3]))
import hashlib
hd = bytearray(f2[:len(img)]); print('header differs at', [hex(diff[0]), hex(diff[-1])] if diff else None)
import lab; off, ln = struct.unpack('>II', img[64:72]); lab.ROOT = (0x25000 + off, (ln + 4095) & ~4095)
def boot(): global r; r = router(fresh=False); shell(r); until(lambda: w('hello')[0] == 200, 30); return r
boot(); check('new version runs', 'second version' in r.sh('cat /etc/v2')); check('settings survived the update', w('login', {'password': PW})[0] == 200 and w('config')[1]['sys.name'] == 'keller')
# --- power cuts while saving: the settings must always be one complete version, old or new
def cutset(n):
    try: w('set', {'wifi.ssid': f'cut-{n}-x', 'guest.ssid': f'cut-{n}-xg'}, t=2)
    except Exception: pass
seen, wrong = set(), 0; random.seed(5)
for n in range(16):
    try:
        for m in range(random.randint(1, 4)): assert w('set', {'wifi.ssid': f'cut-{n}-{m}', 'guest.ssid': f'cut-{n}-{m}g', 'fwd.5': f'1|{"x" * 30}|tcp|{8000 + n * 10 + m}|192.168.77.9|80'}, t=5)[0] == 200; last = f'cut-{n}-{m}'
        threading.Thread(target=lambda: cutset(n), daemon=True).start(); time.sleep(random.random() * .06)
    except Exception as e: print('cut', e)
    r.stop(); boot(); st = w('login', {'password': PW})[0]; k = w('config')[1] if st == 200 else {}; a, b = k.get('wifi.ssid'), (k.get('guest.ssid') or ' ')[:-1]; seen.add(a)
    if a != b or a not in (last, f'cut-{n}-x'): wrong += 1; print('bad', a, b, last)
check('16 power cuts while saving: always a complete, current setting', wrong == 0, seen)
# --- one damaged copy, then both
r.stop(); d = bytearray(rd(F)); cfg = d[0x3e8000:0x3fe000]; used = [i for i in range(0, 0x16000, 0x1000) if cfg[i:i + 16] != b'\xff' * 16]; print('blocks used', [hex(i) for i in used])
half = 0x16000 // 2; x = bytearray(d); a = 0x3e8000 + used[0] + 40; x[a:a + 8] = b'\0' * 8; open(F, 'wb').write(x); boot(); check('one damaged copy: still configured', w('hello')[1]['setup'] is True)
r.stop(); x = bytearray(d)
for i in used: x[0x3e8000 + i + 40:0x3e8000 + i + 48] = b'\0' * 8
open(F, 'wb').write(x); boot(); check('both copies damaged: safe first-boot state, sharing off', w('hello')[1]['setup'] is False and r.sh('cat /proc/sys/net/ipv4/ip_forward').strip().startswith('0'))
# --- factory reset
r.stop(); open(F, 'wb').write(d); boot(); w('login', {'password': PW}); check('factory reset needs the password', w('factory', {'password': 'nope nope nope'})[0] == 401); w('factory', {'password': PW}); r.wait('settings erased', 30); time.sleep(3); r.stop()
check('secrets are gone from flash', KEY.encode() not in rd(F) and rd(F)[0x3e8000:0x3fe000].count(b'\xff') > 0x15000, rd(F)[0x3e8000:0x3fe000].count(b'\xff')); boot(); check('back to first boot', w('hello')[1]['setup'] is False); check('boot, PROFILE, RADIO still unchanged', same())
print(f'{sum(x[1] for x in res)} of {len(res)} passed; failed: {[n for n, ok in res if not ok]}')
