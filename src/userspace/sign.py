#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-or-later
"""Sign a firmware file made by src/boot/tools/a8img.py.
  sign.py newkey KEY.pem            make a key pair, print the public half (build.sh: build/userspace/keys/update.pub)
  sign.py sign KEY.pem VERSION IN OUT
Keep KEY.pem private and backed up: whoever has it can make updates the router calls "signed"."""
import os, struct, subprocess, sys, tempfile
def ssl(*a): return subprocess.run(['openssl', *a], check=True, capture_output=True).stdout
if sys.argv[1] == 'newkey':
    if os.path.exists(sys.argv[2]): sys.exit('that key already exists')
    os.umask(0o077); ssl('genpkey', '-algorithm', 'ed25519', '-out', sys.argv[2])
    print(ssl('pkey', '-in', sys.argv[2], '-pubout', '-outform', 'DER')[-32:].hex())
elif sys.argv[1] == 'sign':
    _, _, key, ver, src, dst = sys.argv
    b = open(src, 'rb').read(); s = 20 if b[20:24] == b'IMG0' else 0
    n = struct.unpack('>I', b[s + 4:s + 8])[0]; b = b[:s + n]
    t = (b'A8FWSIG1' + ver.encode()[:24].ljust(24, b'\0')).ljust(64, b'\0')
    with tempfile.NamedTemporaryFile() as m:
        m.write(b[s:] + t); m.flush()
        sig = ssl('pkeyutl', '-sign', '-inkey', key, '-rawin', '-in', m.name)
    open(dst, 'wb').write(b + t + sig); print(f'{dst}: {len(b) + 128} bytes, version {ver}')
else: sys.exit(__doc__)
