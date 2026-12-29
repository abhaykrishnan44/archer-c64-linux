#!/usr/bin/python3 -I
# SPDX-License-Identifier: ISC
"""Runs as init inside User Mode Linux: load the radio stand-in, drive nl80211.

Kernel command line: a8.out=DIR a8.ko=FILE a8.mod=name:value,... a8.steps=probe|full
Raw nl80211 is used so that no extra tools are needed.
"""
import ctypes, fcntl, os, socket, struct, sys, time, traceback

libc = ctypes.CDLL(None, use_errno=True)


def mount(src, dst, fs):
    libc.mount(src.encode(), dst.encode(), fs.encode(), 0, None)


mount('proc', '/proc', 'proc')
mount('sysfs', '/sys', 'sysfs')
mount('debugfs', '/sys/kernel/debug', 'debugfs')
args = dict(a.split('=', 1) for a in open('/proc/cmdline').read().split() if '=' in a)
OUT = args['a8.out']


def say(*a):
    print('A8TEST', *a, flush=True)


def attr(t, data):
    if isinstance(data, int):
        data = struct.pack('<I', data)
    n = 4 + len(data)
    return struct.pack('<HH', n, t) + data + b'\0' * (-n % 4)


def u8(t, v):
    return attr(t, struct.pack('B', v))


def u16(t, v):
    return attr(t, struct.pack('<H', v))


def attrs_of(m):
    d = {}
    while len(m) >= 4:
        l, a = struct.unpack('<HH', m[:4])
        if l < 4:
            break
        d[a & 0x3fff] = m[4:l]
        m = m[(l + 3) & ~3:]
    return d


class Genl:
    def __init__(self):
        self.s = socket.socket(socket.AF_NETLINK, socket.SOCK_RAW, 16)
        self.s.bind((0, 0))
        self.seq = 0
        self.s.setsockopt(270, 11, 1)       # NETLINK_EXT_ACK: error texts
        self.s.settimeout(100)
        self.fam = struct.unpack('<H', self.call(16, 3, attr(2, b'nl80211\0'))[0][1])[0]

    def call(self, fam, cmd, attrs=b'', dump=False):
        """returns a list of {attribute: bytes}, raises OSError"""
        self.seq += 1
        body = struct.pack('<BBH', cmd, 1, 0) + attrs
        self.s.send(struct.pack('<IHHII', 16 + len(body), fam,
                                5 | (0x300 if dump else 0), self.seq, 0) + body)
        out = []
        while True:
            buf = self.s.recv(1 << 17)
            while buf:
                n, t = struct.unpack('<IH', buf[:6])
                m, buf = buf[16:n], buf[(n + 3) & ~3:]
                if t in (2, 3):
                    e = struct.unpack('<i', m[:4])[0] if t == 2 else 0
                    if e:
                        text = m[20:].split(b'\0\0')[-1] if len(m) > 40 else b''
                        raise OSError(-e, os.strerror(-e) + ' ' + repr(text))
                    return out
                out.append(attrs_of(m[4:]))

    def nl(self, name, cmd, attrs=b'', dump=False):
        try:
            r = self.call(self.fam, cmd, attrs, dump)
            say(name, 'ok')
            return r
        except OSError as e:
            say(name, 'FAILED', e)
            return None


def updown(name, up):
    word = 'up' if up else 'down'
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    try:
        r = fcntl.ioctl(s, 0x8913, struct.pack('16sH22x', name.encode(), 0))
        f = struct.unpack('16sH', r[:18])[1]
        f = f | 1 if up else f & ~1
        fcntl.ioctl(s, 0x8914, struct.pack('16sH22x', name.encode(), f))
        say(name, word, 'ok')
        return True
    except OSError as e:
        say(name, word, 'FAILED', e)
        return False


def dump(name):
    f = open('/proc/a8sim', 'rb+', buffering=0)
    f.write(b'x')
    f.seek(0)
    with open(f'{OUT}/{name}', 'wb') as o:
        while True:
            b = f.read(1 << 20)
            if not b:
                break
            o.write(b)


def start_ap(g, name, band):
    """AP, one station, keys, a few data frames. band 0 = 2.4 GHz, 1 = 5 GHz"""
    idx = socket.if_nametoindex(name)
    if band == 0:
        chan = attr(38, 2437) + attr(159, 1) + attr(160, 2437)      # HT20
        rates = bytes([0x82, 0x84, 0x8b, 0x96, 12, 18, 24, 36])
    else:
        chan = attr(38, 5180) + attr(159, 3) + attr(160, 5210)      # VHT80
        rates = bytes([0x8c, 18, 0x98, 36, 0xb0, 72, 96, 108])
    mac = bytes.fromhex(open(f'/sys/class/net/{name}/address').read().strip().replace(':', ''))
    ssid = b'a8test'
    head = (b'\x80\0\0\0' + b'\xff' * 6 + mac + mac + b'\0\0' + b'\0' * 8 +
            struct.pack('<HH', 100, 0x0401) + bytes([0, len(ssid)]) + ssid +
            bytes([1, len(rates)]) + rates)
    if band == 0:
        head += b'\x03\x01\x06'
    tail = b'\x2d\x1a\xef\x01\x17\xff\xff\xff' + b'\0' * 20         # HT caps
    if g.nl(f'{name} start AP', 15, attr(3, idx) + attr(12, 100) + attr(13, 2) +
            attr(14, head) + attr(15, tail) + attr(52, ssid) + attr(126, 0) + chan) is None:
        return
    sta = bytes([2, 0, 0, 0, 0, 0x10 + band])
    a = (attr(3, idx) + attr(6, sta) + attr(19, rates) + u16(18, 10) + u16(16, 1) +
         attr(67, struct.pack('<II', 0xaa, 0xaa)) + attr(31, bytes.fromhex('ef0117ffffff') + b'\0' * 20))
    if band:
        a += attr(157, bytes.fromhex('b2f88133eaff0000eaff0000'))
    g.nl(f'{name} new station', 19, a)
    key = bytes(range(16))
    g.nl(f'{name} pairwise key', 11, attr(3, idx) + attr(6, sta) + attr(7, key) +
         u8(8, 0) + attr(9, 0x000fac04) + attr(55, 1))
    g.nl(f'{name} group key', 11, attr(3, idx) + attr(7, key[::-1]) + u8(8, 1) +
         attr(9, 0x000fac04) + attr(55, 0))
    s = socket.socket(socket.AF_PACKET, socket.SOCK_RAW, 0)
    s.bind((name, 0x88b5))
    for n in range(4):
        s.send(sta + mac + b'\x88\xb5' + bytes([n]) * 60)
    s.send(b'\xff' * 6 + mac + b'\x88\xb5' + b'B' * 60)
    time.sleep(0.5)
    g.nl(f'{name} remove station', 20, attr(3, idx) + attr(6, sta))


def channels(g, i):
    out = []
    for d in g.call(g.fam, 1, attr(1, i) + attr(174, b''), dump=True):
        for band in attrs_of(d.get(22, b'')).values():
            for f in attrs_of(attrs_of(band).get(1, b'')).values():
                a = attrs_of(f)
                out.append('%d:%s%s%s%.0f' % (struct.unpack('<I', a[1])[0],
                           'off,' if 2 in a else '', 'noir,' if 3 in a else '',
                           'radar,' if 5 in a else '', struct.unpack('<I', a.get(6, b'\0' * 4))[0] / 100))
    return ' '.join(out)


def full():
    g = Genl()
    g.nl('reload regulatory.db', 126)
    g.nl('set country US', 27, attr(33, b'US\0'))
    time.sleep(0.5)
    phys = {}
    for d in g.nl('list radios', 1, attr(174, b''), dump=True) or []:
        i = struct.unpack('<I', d[1])[0]
        phys.setdefault(i, set()).update(attrs_of(d.get(22, b'')))
        if 267 in d:
            say('radio', i, 'transmit queue limit', struct.unpack('<I', d[267])[0], 'bytes')
    say('radios', {i: ['2.4 GHz' if b == 0 else '5 GHz' for b in sorted(v)] for i, v in phys.items()})
    for i in phys:
        say('radio', i, 'channels (MHz:flags,dBm)', channels(g, i))
    plan = []
    for i in sorted(phys):
        name = f'ap{i}'
        if g.nl(f'new AP interface {name}', 7, attr(1, i) + attr(4, name.encode() + b'\0') +
                attr(5, 3)) is not None:
            plan.append((i, name, 0 if 0 in phys[i] else 1))
    for i, name, band in plan:
        if updown(name, True):
            start_ap(g, name, band)
    for i, name, band in plan:
        if band:        # DFS AP: beaconing before CAC is refused; CAC can start
            idx = socket.if_nametoindex(name)
            g.nl(f'{name} stop AP', 16, attr(3, idx))
            g.nl(f'{name} channel 52 (radar) before CAC, refusal expected', 65,
                 attr(3, idx) + attr(38, 5260) + attr(159, 1) + attr(160, 5260))
            g.nl(f'{name} start CAC on channel 52', 94,
                 attr(3, idx) + attr(38, 5260) + attr(159, 1) + attr(160, 5260))
    return [name for i, name, band in plan]


def client(g, i, name, five=True):
    """station on 5 GHz: scan, join the stand-in's access point, keys, data"""
    if g.nl(f'new client interface {name}', 7, attr(1, i) + attr(4, name.encode() + b'\0') + attr(5, 2)) is None:
        return
    if not updown(name, True):
        return
    idx = socket.if_nametoindex(name)
    g.nl(f'{name} power save off', 61, attr(3, idx) + attr(93, 0))
    g.nl(f'{name} scan', 33, attr(3, idx) + attr(45, attr(1, b'uplink')) + attr(44, attr(1, 5785)))
    time.sleep(1.5)
    r = g.nl(f'{name} scan results', 32, attr(3, idx), dump=True) or []
    say('found', [struct.unpack('<I', attrs_of(b[47])[2])[0] for b in r if 47 in b])
    g.nl(f'{name} connect', 46, attr(3, idx) + attr(52, b'uplink') + attr(6, bytes([2, 0, 0, 0, 0x0a, 0x57])) + attr(38, 5785) + attr(53, 0))
    for n in range(80):
        c = open(f'/sys/class/net/{name}/carrier').read().strip()
        if c == '1':
            break
        time.sleep(0.1)
    say(name, 'joined' if c == '1' else 'NOT JOINED')
    for d in g.nl(f'{name} link', 17, attr(3, idx), dump=True) or []:
        a = attrs_of(d[21])
        say(name, 'signal', struct.unpack('b', a[7][:1])[0] if 7 in a else None)
    key = bytes(range(16))
    g.nl(f'{name} pairwise key', 11, attr(3, idx) + attr(6, bytes([2, 0, 0, 0, 0x0a, 0x57])) + attr(7, key) + u8(8, 0) + attr(9, 0x000fac04) + attr(55, 1))
    g.nl(f'{name} group key', 11, attr(3, idx) + attr(7, key[::-1]) + u8(8, 1) + attr(9, 0x000fac04) + attr(55, 0))
    s = socket.socket(socket.AF_PACKET, socket.SOCK_RAW, 0)
    s.bind((name, 0x88b5))
    mac = bytes.fromhex(open(f'/sys/class/net/{name}/address').read().strip().replace(':', ''))
    for n in range(4):
        s.send(bytes([2, 0, 0, 0, 0x0a, 0x57]) + mac + b'\x88\xb5' + bytes([n]) * 60)
    time.sleep(0.5)


def both():
    """our own network on 2.4 GHz and a client on 5 GHz at the same time"""
    g = Genl()
    g.nl('reload regulatory.db', 126)
    g.nl('set country US', 27, attr(33, b'US\0'))
    time.sleep(0.5)
    g.nl('new AP interface ap0', 7, attr(1, 0) + attr(4, b'ap0\0') + attr(5, 3))
    knob = lambda v: open('/sys/module/a8sim/parameters/silent', 'w').write(str(v))
    when = args.get('a8.silent', '')
    t = time.time()
    if when == 'band1':
        knob(1)
    client(g, 1, 'uplink')
    say('client steps took', round(time.time() - t), 's')
    t = time.time()
    if updown('ap0', True):
        start_ap(g, 'ap0', 0)
    say('access point steps took', round(time.time() - t), 's')
    if when == 'later':
        knob(2)
        t = time.time()
        g.nl('station for a dead firmware', 19, attr(3, socket.if_nametoindex('ap0')) + attr(6, bytes([2, 0, 0, 0, 0, 0x30])) + attr(19, bytes([0x82, 0x84])) + u16(18, 10) + u16(16, 2) + attr(67, struct.pack('<II', 0xaa, 0xaa)))
        g.nl('leave', 48, attr(3, socket.if_nametoindex('uplink')) + u16(54, 3))
        say('dead firmware: held up for', round(time.time() - t), 's')
        time.sleep(4)
        say('interfaces up:',
            [n for n in ('ap0', 'uplink') if int(open(f'/sys/class/net/{n}/flags').read(), 16) & 1])
    return ['ap0', 'uplink']


try:
    ko = open(args['a8.ko'], 'rb')
    params = args.get('a8.mod', '').replace(',', ' ').replace(':', '=')
    r = libc.syscall(313, ko.fileno(), params.encode(), 0)
    say('stand-in load', r, os.strerror(ctypes.get_errno()) if r else '')
    time.sleep(3)
    phy = '/sys/class/ieee80211'
    names = sorted(os.listdir(phy)) if os.path.isdir(phy) else []
    say('phys', names)
    ups = []
    if names and args.get('a8.steps') == 'both':
        ups = both()
    elif names and args.get('a8.steps') == 'full':
        ups = full()
    elif names:
        updown('wlan0', True)
    dump('trace.bin')
    for name in ups or (['wlan0'] if names else []):
        updown(name, False)
    ko.close()
    r = libc.syscall(176, b'a8sim', 0)
    say('stand-in unload', r, os.strerror(ctypes.get_errno()) if r else '')
except Exception as e:
    traceback.print_exc()
    say('EXCEPTION', e)
say('done')
os.sync()
libc.syscall(169, 0xfee1dead, 672274793, 0x4321fedc, 0)
