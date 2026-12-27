#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Turn two register logs of the A8's stock U-Boot (reset defaults 0000 and ffff)
into the replay table of drivers/soc/mediatek/a8_bringup.c. A bit that follows
the default is one U-Boot preserves, so the table carries value and mask.
usage: gen-replay.py log0 log1 out.bin
Record, 8 bytes little endian: op, unit, address, value, mask
  op 0 switch register, 1 SerDes (unit = page), 2 PHY OCP (unit = port),
  op 3 wait (value + mask << 16) microseconds"""
import struct,sys
def ops(f):
    o=[];on=False
    for l in open(f,errors='replace'):
        t=l.split()
        if not t: continue
        if t[0]=='W':
            if t[1]=='1b1280e8': on=True     # MAC side done, the switch follows
            elif on: sys.exit(f'{f}: SoC write after the MAC phase: {l}')
        if not on: continue
        if t[0]=='SW': o.append((0,0,int(t[1],16),int(t[2],16)))
        elif t[0]=='SDS': p,r=t[1].split(':'); o.append((1,int(p,16),int(r,16),int(t[2],16)))
        elif t[0]=='PHY': o.append((2,int(t[1][1:]),int(t[3],16),int(t[4],16)))
        elif t[0]=='D' and int(t[1])>=100: o.append((3,0,0,int(t[1])))
        elif 'EARLY' in l: sys.exit(f'{f}: {l}')
    return o
a,b=ops(sys.argv[1]),ops(sys.argv[2])
if len(a)!=len(b) or any(x[:3]!=y[:3] for x,y in zip(a,b)):
    for i,(x,y) in enumerate(zip(a,b)):
        if x[:3]!=y[:3]: print('first difference',i,x,y); break
    sys.exit(f'sequences differ: {len(a)} {len(b)}')
out=b'';part=0
for x,y in zip(a,b):
    if x[0]==3: v,m=x[3]&0xffff,x[3]>>16
    else:
        v,m=x[3],~(x[3]^y[3])&0xffff; v&=m
        if m!=0xffff: part+=1; print('keeps other bits: op%d %d %04x value %04x mask %04x'%(x[0],x[1],x[2],v,m))
    out+=struct.pack('<BBHHH',x[0],x[1],x[2],v,m)
open(sys.argv[3],'wb').write(out)
print(len(a),'operations,',part,'with a mask,',len(out),'bytes')
