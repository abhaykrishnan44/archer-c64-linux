# SPDX-License-Identifier: GPL-2.0-or-later
"""Test lab: a few QEMU machines on two private wires inside one container without network.
A small hub thread joins the network cards of each wire (WAN = port 5001, LAN = port 5002). Python can listen and talk on both.
Nothing here can reach the host's network."""
import gzip, hashlib, os, re, socket, struct, subprocess, threading, time
B = '/w/build/userspace'; O = B + '/out'; T = '/tmp/lab'
CPU = os.environ.get('CPU', 'cortex-a7,vfp=off,vfp-d32=off,neon=off')	# like the router's chip: no floating-point unit
KERNEL = os.environ.get('KERNEL', O + '/zImage-qemu-us')
os.makedirs(T, exist_ok=True)

def cpio(files, dev=()):
    """newc archive; files = {path: bytes | (bytes, mode) | '->target'}"""
    out, n = b'', 1
    def add(name, mode, data=b'', rdev=(0, 0)):
        nonlocal out, n
        nm = name.encode() + b'\0'
        h = '070701' + ''.join('%08X' % x for x in (n, mode, 0, 0, 1, 0, len(data), 0, 0, rdev[0], rdev[1], len(nm), 0)); n += 1
        out += h.encode() + nm; out += b'\0' * (-len(out) % 4); out += data; out += b'\0' * (-len(out) % 4)
    dirs = {'dev', 'proc', 'sys', 'run', 'tmp', 'etc'}
    for f in files:
        p = f.split('/')[:-1]
        for i in range(len(p)): dirs.add('/'.join(p[:i + 1]))
    for d in sorted(dirs): add(d, 0o040755)
    add('dev/console', 0o020600, rdev=(5, 1)); add('dev/null', 0o020666, rdev=(1, 3))
    for f, v in files.items():
        if isinstance(v, str): add(f, 0o120777, v[2:].encode())
        else: d, m = v if isinstance(v, tuple) else (v, 0o755); add(f, 0o100000 | m, d)
    add('TRAILER!!!', 0)
    return gzip.compress(out, 1)

INIT = b'''#!/bin/sh
export PATH=/bin HOME=/ PS1='# '
mount -t proc p /proc; mount -t sysfs s /sys; mount -t devtmpfs d /dev; mkdir -p /dev/pts; mount -t devpts d /dev/pts; mount -t tmpfs t /run; mount -t tmpfs t /tmp
ip link set lo up
echo 1 > /proc/sys/kernel/printk
cat > /bin/lease <<'X'
#!/bin/sh
[ "$1" = deconfig ] && ip addr flush dev $interface && ip link set $interface up
case "$1" in bound|renew) ip addr flush dev $interface; ip addr add $ip/$mask dev $interface; for r in $router; do ip route replace default via $r; done; : > /tmp/resolv; for d in $dns; do echo nameserver $d >> /tmp/resolv; done; echo "ip=$ip mask=$mask router=$router dns=$dns domain=$domain" > /tmp/lease;; esac
X
chmod +x /bin/lease
echo READY
exec setsid sh -c 'stty -echo </dev/ttyAMA0; exec sh </dev/ttyAMA0 >/dev/ttyAMA0 2>&1'
'''
rd = lambda p: open(p, 'rb').read()
APPLETS = subprocess.run(['qemu-arm-static', O + '/busybox-test', '--list'], capture_output=True, text=True).stdout.split()
def initrd(name, extra=None):
    f = {'init': INIT, 'bin/busybox': rd(O + '/busybox-test'), 'bin/sh': '->busybox', 'bin/wg': rd(O + '/wg-test'), 'etc/resolv.conf': '->/tmp/resolv', 'etc/passwd': b'root:x:0:0::/:/bin/sh\nnobody:x:99:99::/:/bin/sh\n', 'etc/group': b'root:x:0:\nnobody:x:99:\n'}
    f.update({f'bin/{a}': '->busybox' for a in APPLETS if a not in ('busybox', 'sh')}); f.update(extra or {}); p = f'{T}/{name}.cpio.gz'; open(p, 'wb').write(cpio(f)); return p

class VM:
    def __init__(s, name, args, mem=64):
        s.name, s.buf, s.lock = name, '', threading.Lock()
        s.args = ['qemu-system-arm', '-M', 'virt', '-cpu', CPU, '-m', f'{mem}M', '-kernel', KERNEL, '-display', 'none', '-monitor', f'unix:{T}/{name}.mon,server,nowait', '-serial', 'stdio', '-no-reboot', '-nic', 'none', '-device', 'virtio-rng-device', *args]
        s.p = subprocess.Popen(s.args, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        threading.Thread(target=s.read, args=(s.p,), daemon=True).start()
    def read(s, p):
        f = open(f'{T}/{s.name}.log', 'ab')
        while d := os.read(p.stdout.fileno(), 65536):
            f.write(d); f.flush()
            with s.lock: s.buf += d.decode('utf8', 'replace').replace('\r', '')
    def wait(s, pat, t=60):
        end = time.time() + t
        while time.time() < end:
            with s.lock:
                if m := re.search(pat, s.buf): s.buf = s.buf[m.end():]; return m
            if s.p.poll() is not None: time.sleep(.2); 
            time.sleep(.02)
        raise TimeoutError(f'{s.name}: no {pat!r} in {t}s; last output: {s.buf[-600:]}')
    def send(s, t): s.p.stdin.write(t.encode()); s.p.stdin.flush()
    def sh(s, cmd, t=30, ok=None):
        with s.lock: s.buf = ''
        s.send(cmd + '\necho "@@"$?"@@"\n')
        end = time.time() + t
        while time.time() < end:
            with s.lock:
                if m := re.search(r'@@(\d+)@@', s.buf):
                    o = s.buf[:m.start()]; s.buf = s.buf[m.end():]; s.rc = int(m[1])
                    o = re.sub(r'^([~/#] ?)?[#$>] ?', '', o, flags=re.M)
                    return o
            time.sleep(.02)
        raise TimeoutError(f'{s.name}: {cmd!r} took over {t}s: {s.buf[-400:]}')
    def bg(s, cmd): return s.sh(f'({cmd}) >/dev/null 2>&1 &')
    def stop(s): s.p.kill(); s.p.wait()
    def rss(s): return int(re.search(r'VmRSS:\s+(\d+)', open(f'/proc/{s.p.pid}/status').read())[1])

PORTS = iter(range(20000, 30000)); HUB = {5001: {}, 5002: {}, 5003: {}}   # wire -> {udp port of a machine's network card: mac}
def nic(wire, mac):
    p = next(PORTS); HUB[wire][p] = mac; i = f'n{p}'
    return ['-netdev', f'dgram,id={i},local.type=inet,local.host=127.0.0.1,local.port={p},remote.type=inet,remote.host=127.0.0.1,remote.port={wire}', '-device', f'virtio-net-device,netdev={i},mac={mac}']
def hub(wire):
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); s.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 4 << 20); s.bind(('127.0.0.1', wire))
    while True:
        try: f, (_, frm) = s.recvfrom(70000)
        except ConnectionError: continue
        for p in list(HUB[wire]):
            if p != frm:
                try: s.sendto(f, ('127.0.0.1', p))
                except OSError: pass
for w in HUB: threading.Thread(target=hub, args=(w,), daemon=True).start()
def slirp(fwd=''): return ['-netdev', 'user,id=u0,restrict=off' + fwd, '-device', 'virtio-net-device,netdev=u0,mac=02:00:00:00:0f:01']

MAC = '50:c7:bf:12:34:'   # base address stored in the fake PROFILE
PIN = '48213976'
def flash(image, profile=True, conf=None):
    """4 MiB chip: factory boot, firmware area, settings, PROFILE and RADIO with recognisable content"""
    b = bytearray(b'\xff' * 0x400000)
    b[:0x25000] = b'FACTORYBOOT!' * (0x25000 // 12) + b'FACT'[:0x25000 % 12]
    b[0x25000:0x25000 + len(image)] = image
    if profile: b[0x3fe000:0x3fe018] = bytes.fromhex(MAC.replace(':', '') + '10') + b'\0\0' + bytes.fromhex(MAC.replace(':', '') + '11') + b'\0\0' + PIN.encode()
    b[0x3ff000:] = b'RADIOCAL' * 512
    if conf: b[0x3e8000:0x3e8000 + len(conf)] = conf
    return b
def wrap(root, version='0.1', key=None, tool='/w/src/boot/tools/a8img.py'):
    """complete firmware file made by the packer in src/boot with a dummy stub and kernel"""
    d = f'{T}/w'; os.makedirs(d, exist_ok=True)
    if not os.path.exists(d + '/k'):
        z = bytearray(hashlib.shake_256(b'k').digest(1477016)); z[0x24:0x2c] = struct.pack('<II', 0x016f2818, 0); z[0x2c:0x30] = struct.pack('<I', len(z)); open(d + '/k', 'wb').write(z)
    return d
SLOW = os.environ.get('SLOW', '')   # e.g. ',throttling.iops-write=150': the real flash chip needs a minute or more for an update
class Router(VM):
    def __init__(s, flashfile, rootoff, rootlen, cmd='', mem=32, tools=None, extra=()):
        s.file = flashfile; s.offs = (rootoff, rootlen)
        parts = f'mtdparts=spi0:0x25000(boot)ro,0x3c3000(firmware),0x16000(config),0x1000(profile)ro,0x1000(radio)ro,{rootlen:#x}@{rootoff:#x}(rootfs)ro'
        a = [*extra, *nic(5002, '02:00:00:00:00:a2'), *nic(5001, '02:00:00:00:00:a1')]
        if tools: a += ['-drive', f'file={tools},if=none,id=t,format=raw,readonly=on', '-device', 'virtio-blk-device,drive=t']
        # root is read through a second window onto the same file: block2mtd + mtdblock can deadlock (nested requests)
        a += ['-drive', f'driver=raw,offset={rootoff},size={rootlen},file.driver=file,file.filename={flashfile},file.locking=off,if=none,id=r,readonly=on', '-device', 'virtio-blk-device,drive=r']
        a += ['-drive', f'file={flashfile},file.locking=off,if=none,id=f,format=raw,cache=writethrough{SLOW}', '-device', 'virtio-blk-device,drive=f,serial=flash']
        a += ['-append', f'console=ttyAMA0 quiet panic=5 block2mtd.block2mtd=/dev/vda,4096,spi0 {parts} root=/dev/vdb ro rootfstype=squashfs init=/sbin/init mac80211_hwsim.radios=0 {cmd}']
        super().__init__('router', a, mem)

L = os.environ.get('LABDIR', B + '/lab')
ROOT = (0x25000 + 0, 0)
def make_flash(path, n=1, **kw):
    img = rd(f'{L}/fw{n}.bin')[20:]; open(path, 'wb').write(flash(img, **kw))
    off, ln = struct.unpack('>II', img[64:72]); return 0x25000 + off, (ln + 4095) & ~4095
def router(path=T + '/flash.bin', fresh=True, cmd='', tools=True, **kw):
    global ROOT
    if fresh: ROOT = make_flash(path)
    r = Router(path, *ROOT, cmd=cmd, tools=L + '/tools.sq' if tools else None, **kw)
    return r
def shell(r, t=60):
    """wait for the router's console shell and make the test programs available as /mnt/*"""
    r.wait(r'# $', t); r.send('mount -t squashfs /dev/vdc /mnt; /mnt/busybox stty -echo\n'); time.sleep(.5); r.sh(':'); return r
