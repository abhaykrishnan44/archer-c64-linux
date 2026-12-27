# SPDX-License-Identifier: GPL-2.0-or-later
"""Keeps the lab alive and runs Python snippets sent by test/lab (for interactive work)."""
import contextlib, io, os, socket, sys, traceback
sys.path.insert(0, '/w/src/userspace/test')
from lab import *
from net import *
from scene import *
g = dict(globals()); p = '/tmp/lab/ctl'; s = socket.socket(socket.AF_UNIX); s.bind(p); s.listen(1); print('up', flush=True)
while True:
    c, _ = s.accept(); src = b''
    while d := c.recv(65536): src += d
    o = io.StringIO()
    with contextlib.redirect_stdout(o), contextlib.redirect_stderr(o):
        try: exec(compile(src.decode(), 'cmd', 'exec'), g)
        except BaseException: traceback.print_exc()
    c.sendall(o.getvalue().encode()); c.close()
