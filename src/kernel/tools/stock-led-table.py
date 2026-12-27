#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Print the LED/button event tables from the default data model of the stock image.
Input: directory with the decompressed LZMA parts of fw.bin. Record: u8 id, u8 idx, u16, u32, u32 size, data."""
import glob, struct, sys
def recs(x, rid, size, fields):
    pat = struct.pack('<I', size); i = -1
    while (i := x.find(pat, i + 1)) >= 0:
        if i >= 8 and x[i-8] == rid and x[i-6:i-4] == b'\0\0' and x[i-4:i] in (b'\0'*4, b'\x02\0\0\0'):
            yield [struct.unpack_from(f'<{fields}I', x, i + 4 + j) for j in range(0, size, fields * 4)]
for f in sorted(glob.glob(sys.argv[1] + '/*.bin')):
    x = open(f, 'rb').read()
    for name, rid, size, n, hdr in (('LED', 0x53, 0x340, 8, 'eventId mode ledNum lightMs periodMs priority extra priorityNew'),
                                    ('BUTTON', 0x54, 0x50, 4, 'buttonNum holdTimeMs eventId trigger')):
        for t in recs(x, rid, size, n):
            if any(any(r) for r in t):
                print(f.split('/')[-1], name, hdr)
                for r in t: print('   ', *r)
