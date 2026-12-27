#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""The router system from the finished image, on a kernel with the real MT7626 network and switch drivers and a
register model of the hardware, 32 MiB, CPU without FPU. No packets cross the modelled switch; a virtio card
stands in as nothing but a loose device. Reads the kept RAM afterwards, as the boot stub would.
usage (container): wired.py IMAGE.bin CASE    CASE = up | lonely | panic | fill | flash (two minutes: real chip times)
DT=uplink: the image with Wi-Fi (KDIR = its test kernel), with the start options of its own device tree; more cases:
  cable     set-up, uplink settings, diagnosis and speed test over the cable at 192.168.77.1, then "reboot with page=1"
  asleep | spin | oops   the radio driver hangs, blocks the processor or crashes at its first access"""
import os, re, struct, subprocess, sys, time
sys.path[:0] = ['/w/src/boot/tools']
import a8img
image, case = sys.argv[1:3]; X = os.environ.get('KDIR', '/w/build/out/kernel/wiredtest'); D = f'/tmp/wired-{case}'; os.makedirs(D, exist_ok=True)
img = open(image, 'rb').read()[20:]
sys.stdout.reconfigure(line_buffering=True)
f = bytearray(b'\xff' * 0x400000); f[0x25000:0x25000 + len(img)] = img; f[0x3fe000:0x3fe018] = bytes.fromhex('50c7bf123410 0000 50c7bf123411 0000') + b'48213976'
open(D + '/flash', 'wb').write(f)
limit = {'lonely': 30}.get(case, 600); DT = os.environ.get('DT', 'wired'); NET = case in ('flash', 'cable', 'asleep', 'spin', 'oops')
args = ('earlycon=a8ram,mmio,0x41a04000,0x1c000 keep_bootcon a8.test=%d console=ttyAMA0 loglevel=7 softdog.soft_margin=31 a8nor=%s/flash '
        'root=/dev/mtdblock2 rootfstype=squashfs ro clk_ignore_unused' % (limit, D))       # the last four as in the router's kernel
if DT != 'wired':
    own = subprocess.run(['fdtget', X + f'/mt7626-tplink-archer-a8-v1-{DT}.dtb', '/chosen', 'bootargs'], capture_output=True, text=True, check=True).stdout.strip(); own = re.sub('a8.test=[0-9]+', f'a8.test={limit}', own)
    if os.environ.get('NODOG'): own = own.replace('watchdog.stop_on_reboot=0', '')
    args = own + args[args.index(' console=ttyAMA0'):] + {'asleep': ' mt7615e.a8_stuck=1', 'spin': ' mt7615e.a8_stuck=2', 'oops': ' mt7615e.a8_stuck=3'}.get(case, '')
if case == 'panic': args = args.replace('mtdblock2', 'mtdblock9')
open(D + '/shim.S', 'w').write('.arm\nmov r0,#0\nmvn r1,#0\nldr r2,=0x40f00000\nldr pc,=0x41000000\n')
subprocess.run(f'arm-linux-gnueabi-gcc -nostdlib -static -Wl,-Ttext=0x40e00000 -Wl,--build-id=none -o {D}/shim.elf {D}/shim.S 2>/dev/null; arm-linux-gnueabi-objcopy -O binary -j .text {D}/shim.elf {D}/shim', shell=True, check=True)
open(D + '/marker', 'wb').write(struct.pack('<4I', 0xa8d1a600, 2, ~2 & 0xffffffff, 0))          # what the boot stub leaves behind
def boot(name='raw'):
    """start the machine with whatever is on the flash chip"""
    global q, rawf; rawf = f'{D}/{name}'
    h = open(D + '/flash', 'rb').read()[0x25000:0x25080]; ro, rn = struct.unpack('>II', h[64:72]); rn4 = (rn + 4095) & ~4095
    subprocess.run(['cp', X + f'/mt7626-a8-{DT}-qemu.dtb', D + '/dtb'], check=True); subprocess.run(['fdtput', '-t', 's', D + '/dtb', '/chosen', 'bootargs', args], check=True)
    P = '/soc/spi@11014000/flash@0/partitions/partition@1e5000'
    subprocess.run(['fdtput', '-t', 'x', D + '/dtb', P, 'reg', '%x' % (0x25000 + ro), '%x' % rn4], check=True)      # as the image packer does
    q = subprocess.Popen(['qemu-system-arm', '-M', 'virt,gic-version=2', '-cpu', 'cortex-a7,vfp=off,vfp-d32=off,neon=off', '-m', '32M', '-display', 'none', '-global', 'virtio-mmio.force-legacy=false',
        '-no-reboot', '-no-shutdown', '-monitor', f'unix:{D}/mon,server,nowait', '-serial', 'stdio', '-semihosting-config', 'enable=on,target=native',
        *(['-netdev', 'user,id=n,net=192.168.77.0/24,host=192.168.77.250,dns=192.168.77.251,dhcpstart=192.168.77.240,hostfwd=tcp:127.0.0.1:8080-192.168.77.1:80', '-device', 'virtio-net-device,bus=virtio-mmio-bus.0,netdev=n,mac=02:00:00:00:00:c1'] if NET else ['-nic', 'none']),
        '-device', f'loader,file={X}/zImage,addr=0x41000000,force-raw=on', '-device', f'loader,file={D}/dtb,addr=0x40f00000,force-raw=on', '-device', f'loader,file={D}/marker,addr=0x41a00000,force-raw=on',
        '-device', f'loader,file={D}/shim,addr=0x40e00000,force-raw=on,cpu-num=0'], stdin=subprocess.PIPE, stdout=open(rawf, 'wb'), stderr=subprocess.STDOUT)
boot()
raw = lambda: re.sub(r'(<\d+>)?\[ *\d+\.\d+\] @[^\n]*\n', '', open(rawf, 'rb').read().decode('latin1').replace('\r', ''))
def wait(p, t):
    e = time.time() + t
    while time.time() < e:
        if re.search(p, raw()): return True
        if q.poll() is not None: return bool(re.search(p, raw()))
        time.sleep(.3)
    return False
def sh(c, t=25):
    n = len(raw()); q.stdin.write((c + '; echo "@@"END"@@"\n').encode()); q.stdin.flush(); e = time.time() + t
    while time.time() < e and '@@END@@' not in raw()[n:]: time.sleep(.2)
    return '\n'.join(l for l in raw()[n:].split('@@END@@')[0].splitlines() if not l.startswith('@') and 'regmodel' not in l and c[:20] not in l)
import socket
def mon(c):
    s = socket.socket(socket.AF_UNIX); s.connect(D + '/mon'); s.settimeout(3); s.sendall(c.encode() + b'\n'); time.sleep(1.2); s.close()
def ram():
    mon(f'pmemsave 0x41a00000 0x20000 "{D}/ram"'); b = open(D + '/ram', 'rb').read(); return struct.unpack('<3I', b[:12]), b[0x4000:].rstrip(b'\0').decode('latin1')
bad = 0
def check(n, ok, info=''):
    global bad; bad += not ok; print(('PASS ' if ok else 'FAIL ') + n + (f'   [{info}]' if info != '' else ''))
if case == 'panic':
    check('a kernel that cannot go on panics', wait('Kernel panic - not syncing', 60)); wait('Rebooting in|Restarting system', 5); time.sleep(12); m, log = ram()
    check('the marker is still set, so the next start is the page', m[0] == 0xa8d1a600 and m[1] == 2, hex(m[0])); check('the panic text is in the kept RAM', 'Kernel panic - not syncing' in log, re.findall('Kernel panic[^\\n]*', log)[:1])
    q.kill(); print(f'{case}: {"FAILED " + str(bad) if bad else "all passed"}'); sys.exit(bad)
check('starts the router program from the image', wait(r'(\n|^)[~/]? ?# ?$|# $' if case not in ('spin', 'oops') else 'firmware .* started|step 1|a8: ', 45), re.findall(r'Memory: [^(]*', raw())[:1])
if bad: print(raw()[-3000:]); q.kill(); sys.exit(1)
if case == 'up':
    time.sleep(6); o = sh('a8 status; a8 log')
    member = lambda p: 'is-member' in sh(f'[ -e /sys/class/net/br-lan/brif/{p} ] && echo is-"member"').replace('is-"member"', '')
    got = [p for p in ('lan1', 'lan2', 'lan3', 'lan4', 'wan', 'eth0') if member(p)]; ports = sh('cat /sys/class/net/wan/address /sys/class/net/br-lan/address')
    check('the four LAN ports are in the home bridge, the internet port is not', got == ['lan1', 'lan2', 'lan3', 'lan4'], got)
    check('addresses come from the unit\'s PROFILE', '50:c7:bf:12:34:11' in ports and '50:c7:bf:12:34:10' in ports)
    check('no complaint about ports or network set-up', not re.search('network ports:|network set-up problem|FIREWALL|hardware address', o), '; '.join(l for l in o.splitlines() if 'problem' in l or 'ports:' in l)[:200])
    check('firewall loaded', '"firewall":true' in o); check('no failed settings store', '"saved":true' in o)
    check('Wi-Fi is off and says why', ('missing from the hardware' if DT == 'wired' else 'need 20800000') in o or 'Wi-Fi did not start' in o, ''.join(re.findall(r'Wi-Fi did not start[^"\n]*', o)[:1]))
    check('sharing is off before the first set-up', sh('cat /proc/sys/net/ipv4/ip_forward').strip().endswith('0'))
    fr = sh('free; ps -o rss,args | grep "a8 "'); print(fr); k = raw()
    print('\n'.join(l for l in k.splitlines() if re.search('before set-up|found an RTL|WARN|BUG:|Oops', l) and l[0] != '@')); check('no kernel warnings', not re.search(r'WARNING:|BUG:|Oops|Division by zero|assuming 10 MHz', k), ''.join(re.findall('spi frequency.*', k)[:1]))
    m, log = ram(); check('the marker is still set while Linux runs', m[0] == 0xa8d1a600 and m[1] == 2); check('kernel text is in the kept RAM from its first line', 'Linux version' in log[:300], len(log))
    sh('reboot', 3); check('restarts when asked to', wait('Restarting system|restart on purpose', 25)); time.sleep(3); m, log = ram(); check('an orderly restart clears the marker', m[0] == 0 and 'restart on purpose' in log, hex(m[0]))
if case == 'lonely':
    check('gives up when nobody opens the page', wait('next start shows the page', 60)); time.sleep(3); m, log = ram(); check('and leaves the marker, so the next start is the page', m[0] == 0xa8d1a600 and m[1] == 2)
if case == 'fill':
    sh('i=0; while [ $i -lt 1500 ]; do echo "<4>filler line $i 0123456789012345678901234567890123456789012345678901234567890123456789" > /dev/kmsg; i=$((i+1)); done', 100)
    m, log = ram(); check('start-up text survives a full log', 'Linux version' in log[:300]); i = log.find('<<<< newest'); check('newest text is there, with the end marked', i > 0 and 'filler line 1499' in log[:i][-400:], log[:i][-120:].strip()[:110]); check('nothing written outside the area', len(log) <= 0x1c000)
if case in ('cable', 'asleep', 'spin', 'oops'):
    sys.path[:0] = ['/w/src/userspace/test']
    from scene import Web, until, PW, KEY
    cable = 'for i in /sys/class/net/*; do [ "$(cat $i/address)" = 02:00:00:00:00:c1 ] && ip link set ${i##*/} master br-lan up; done'
    w = Web(); lamps = lambda: sh('for n in green:power green:wlan2g green:wlan5g green:lan green:wan orange:wan; do echo $(cat /sys/class/leds/$n/brightness)$(cat /sys/class/leds/$n/delay_on 2>/dev/null); done').split()[-6:]
if case in ('spin', 'oops'): # the machine dies while the radio starts: the page must come by itself, and the start after that must leave the radio off
    if case == 'spin': # the test's watchdog is software and cannot bite with interrupts off; the chip's own one can (seen on the real unit)
        time.sleep(6); n = len(raw()); time.sleep(4); check('the radio start blocks the processor for good', 'step 1' in raw() and len(raw()) == n)
    else: check('the radio start takes the machine down', wait('Kernel panic - not syncing|Internal error: Oops', 60))
    if case == 'oops': wait('Restarting system|Rebooting in|softdog: Initiating', 45)
    time.sleep(8 if case == 'oops' else 1); m, log = ram()
    check('the marker is still set, so the upload page comes by itself', m[0] == 0xa8d1a600 and m[1] == 2, hex(m[0])); check('the kept log shows how far the radio start got', 'step 1' in log or '8000000' in log or 'Oops' in log or 'wmac' in log, log.strip()[-160:])
    three = open(D + '/flash', 'rb').read(); check('the note was on the chip before the driver started', b'radio.state=try ' in three[0x3e8000:0x3fe000]); q.kill(); q.wait(); boot('raw2')
    check('the next start works', wait(r'(\n|^)[~/]? ?# ?$|# $', 45)); time.sleep(4); sh(cable); w = Web(); check('page over the cable at 192.168.77.1', until(lambda: w('hello')[0] == 200, 20)); check('and leaves the radio off', 'last start of the radio ended in a restart' in sh('a8 log')); check('set-up works', w('setup', {'password': PW, 'ssid': 'A8-test', 'key': KEY})[0] == 200)
    time.sleep(3); sh(cable); j = until(lambda: w('status')[0] == 200 and w('status')[1], 20) or {}; check('the page says so', 'kept off' in j.get('wifi', ''), j.get('wifi')); check('settings are saved', j.get('saved') is True)
if case in ('cable', 'asleep'):
    sh(cable); check('page over the cable at 192.168.77.1', until(lambda: w('hello')[0] == 200, 20)); check('set-up', w('setup', {'password': PW, 'ssid': 'A8-test', 'key': KEY})[0] == 200); time.sleep(4); sh(cable); until(lambda: w('status')[0] == 200, 25)
    st = w('set', {'uplink.on': '1', 'uplink.ssid': 'some network', 'uplink.key': 'some password'}); check('uplink settings are accepted', st[0] == 200, st); time.sleep(4); sh(cable)
    j = until(lambda: w('status')[0] == 200 and w('status')[1], 25) or {}; check('page still there afterwards', bool(j)); print('     Wi-Fi:', j.get('wifi'), '| uplink:', (j.get('wan') or {}).get('wifi'))
    if case == 'asleep': check('after a minute the page says that the driver does not answer', until(lambda: 'does not answer' in w('status')[1].get('wifi', ''), 70), w('status')[1].get('wifi')); check('the note stays, so that the next start leaves the radio off', b'radio.state=try ' in open(D + '/flash', 'rb').read()[0x3e8000:0x3fe000])
    else: check('the radio is refused with the reason', ', need ' in j.get('wifi', ''), j.get('wifi'))
    if DT != 'wired': check('front lights: power on, no radio', until(lambda: (lambda l: len(l) == 6 and l[0] == '1' and l[1] == l[2] == '0')(lamps()), 8), lamps())
    d = w('diag', t=30); t = d[1].get('text', ''); check('logs and measurements over the cable', d[0] == 200 and all(x in t for x in ('==== kernel', 'Linux version', '==== softirqs', '==== interrupts', '==== log', 'wmac')) and 'some password' not in t and KEY not in t, len(t))
    print('\n'.join('     ' + l for l in t.split('==== kernel')[1].splitlines() if 'wmac' in l or '.wifi' in l or 'mt76' in l or 'pinctrl' in l)[:2500])
    o = w.raw('POST', '/api/blast', b'{"mb":"4"}', t=90); check('speed test over the cable', o[0] == 200 and len(o[1]) == 4 << 20)
    check('"reboot with page=1" is accepted', w('reboot', {'page': '1'})[0] == 200); t0 = time.time(); ok = wait('Restarting system|softdog: Initiating system reboot', 75); check('and the machine restarts' + (' although the driver hangs' if case == 'asleep' else ''), ok, f'{time.time() - t0:.0f} s'); time.sleep(4); m, log = ram()
    check('the marker is set: the upload page comes without the button', m[0] == 0xa8d1a600 and m[1] == 2, hex(m[0]))
if case == 'flash':
    sys.path[:0] = ['/w/src/userspace/test']
    from scene import Web, until, PW, KEY
    cable = 'for i in /sys/class/net/*; do [ "$(cat $i/address)" = 02:00:00:00:00:c1 ] && ip link set ${i##*/} master br-lan up; done'
    chip = lambda: open(D + '/flash', 'rb').read()
    w = Web(); sh(cable); check('the page answers', until(lambda: w('hello')[0] == 200, 20)); one = chip()
    st = w('setup', {'password': PW, 'ssid': 'Haus', 'key': KEY}); check('first-time set-up', st[0] == 200, st)
    time.sleep(5); sh(cable); s1 = until(lambda: w('status')[0] == 200 and w('status')[1], 25) or {}; check('page is back after set-up, settings reported as saved', s1.get('saved') is True, s1.get('saved'))
    two = chip(); check('the settings are on the chip', two[0x3e8000:0x3fe000] != one[0x3e8000:0x3fe000]); check('nothing else changed on the chip', two[:0x3e8000] == one[:0x3e8000] and two[0x3fe000:] == one[0x3fe000:])
    fw = open('/w/build/userspace/lab/fw2.bin', 'rb').read(); u = w('upload', fw, t=60); check('another firmware is accepted for upload', u[0] == 200, u)
    t = time.time(); check('update starts', w('flash', {'password': PW, 'unsigned': '1'})[0] == 200)
    ok = wait('firmware written, restarting', 100); d = time.time() - t; check('update runs to the end', ok, f'{d:.0f} s; the watchdog allows 31 s without a sign of life'); time.sleep(2)
    three = chip(); n = len(fw) - 20; diff = [i for i in range(n) if fw[20 + i] != three[0x25000 + i]]
    check('the chip holds the complete new firmware', ok and len(diff) <= 160 and all(i < 0x200 for i in diff), len(diff)); print('     changed 4K blocks outside the firmware:', [hex(x) for x in range(0, len(two), 4096) if (x < 0x25000 or x >= 0x3e8000) and two[x:x+4096] != three[x:x+4096]])
    check('boot loader, PROFILE and RADIO untouched by the update', three[0x3fe000:] == two[0x3fe000:] and three[:0x25000] == two[:0x25000])
    log1 = open(rawf, 'rb').read().decode('latin1'); q.kill(); q.wait(); boot('raw2')
    check('the new firmware starts from the chip', wait(r'(\n|^)[~/]? ?# ?$|# $', 45)); time.sleep(3); sh(cable); w = Web()
    hello = until(lambda: w('hello')[0] == 200 and w('hello')[1], 25); check('it still knows it was set up', hello and hello.get('setup') is True, hello); check('and still knows the password', w('login', {'password': PW})[0] == 200 and w('status')[0] == 200)
    log2 = open(rawf, 'rb').read().decode('latin1'); nb = sorted(set(re.findall('NORBAD[^\r\n]*', log1 + log2))); check('the flash chip was only used in legal ways', not nb, (nb[:3], f"{(log1 + log2).count('NOR erase')} erases"))
    check('no kernel warnings', not re.search(r'WARNING:|BUG:|Oops|Division by zero|dma read timeout|command . timeout', log1 + log2), [l[:160] for l in (log1 + log2).splitlines() if re.search(r'WARNING:|BUG:|Oops|Division by zero|dma read timeout|command . timeout', l)][:4])
    q.kill(); print(f'{case}: {"FAILED " + str(bad) if bad else "all passed"}'); sys.exit(bad)
rawlog = open(rawf, 'rb').read().decode('latin1')
check('the flash chip was only used in legal ways', 'NORBAD' not in rawlog, (sorted(set(re.findall('NORBAD[^\r\n]*', rawlog)))[:3], f"{rawlog.count('NOR erase')} erases"))
g = open(D + '/flash', 'rb').read(); check('boot loader, firmware, PROFILE and RADIO are unchanged on the chip', g[:0x3e8000] == bytes(f[:0x3e8000]) and g[0x3fe000:] == bytes(f[0x3fe000:]))
q.kill(); print(f'{case}: {"FAILED " + str(bad) if bad else "all passed"}')
