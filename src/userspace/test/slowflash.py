# SPDX-License-Identifier: GPL-2.0-or-later
"""An update on a slow flash chip must not be cut off by the watchdog. Run with SLOW=,throttling.iops-write=N (see lab.py).
The emulated watchdog bites after 9 s; the write has to take several times longer, or the test proves nothing."""
import sys; sys.path.insert(0, '/w/src/userspace/test')
from scene import *
F = T + '/flash.bin'
s = scene(isp=False, cmd='softdog.soft_margin=9'); r, w = s.r, s.w
time.sleep(4); check('page is back after set-up', until(lambda: w('status')[0] == 200, 25))
check('upload', w('upload', rd(L + '/fw2-signed.bin'), t=60)[1].get('signed') is True)
# the emulated disk hides its slowness in the page cache and then blocks once for long; the real chip is slow in every small step
r.sh('echo 32768 > /proc/sys/vm/dirty_background_bytes; echo 65536 > /proc/sys/vm/dirty_bytes')
t = time.time(); check('update starts', w('flash', {'password': PW})[0] == 200)
end = time.time() + 85; ok = False
while time.time() < end and not ok:
    try: r.wait('firmware written, restarting', 1); ok = True
    except TimeoutError:
        if r.p.poll() is not None: break
fired = r.p.poll() is not None and not ok; print('  machine restarted by the watchdog' if fired else '  machine did not restart early', repr(r.buf[-160:]))
d = time.time() - t; check('update runs to the end', ok, f'{d:.0f} s'); check('the write took more than twice as long as the watchdog allows', d > 18, f'{d:.0f} s'); time.sleep(2); r.stop()
img = rd(L + '/fw2.bin')[20:]; f = rd(F)[0x25000:0x25000 + len(img)]
diff = [i for i in range(len(img)) if img[i] != f[i]]; check('flash holds the complete new firmware', len(diff) <= 160 and all(x < 0x200 for x in diff), len(diff))
print(f'{sum(x[1] for x in res)} of {len(res)} passed; failed: {[n for n, ok in res if not ok]}')
