# SPDX-License-Identifier: GPL-2.0-or-later
"""Test firmware (a8.test=SECONDS): back to the upload page if nobody opens the router's page in time, and only then."""
import sys; sys.path.insert(0, '/w/src/userspace/test')
from scene import *
which = sys.argv[1]
if which == 'nobody':
    r = router(cmd='a8.test=25'); shell(r); t = time.time()
    try: r.wait('reboot: Restarting system', 60); ok = True
    except TimeoutError: ok = False
    check('restarts when nobody came', ok, f'{time.time() - t:.0f} s')
else:
    s = scene(setup=False, isp=False, cmd='a8.test=25'); time.sleep(40)
    check('stays up after one visit', s.w('hello')[0] == 200 and int(float(s.r.sh('cat /proc/uptime').split()[0])) > 30, s.r.sh('cat /proc/uptime').strip()); s.r.stop()
    r = router(cmd=''); shell(r); time.sleep(40); check('ordinary firmware never does this', r.p.poll() is None and 'root' in r.sh('ls /'))
print(f'{sum(x[1] for x in res)} of {len(res)} passed; failed: {[n for n, ok in res if not ok]}')
