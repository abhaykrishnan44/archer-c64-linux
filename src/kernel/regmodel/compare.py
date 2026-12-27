#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Compare two register logs (A8 stock U-Boot, Linux): final value of every
register U-Boot writes, and what Linux leaves there."""
import re,sys
def load(f):
    d={}; order=[]
    for l in open(f,errors='replace'):
        t=l.split()
        if not t: continue
        if t[0]=='W': k,v=('W',t[1]),t[2]
        elif t[0]=='SW': k,v=('SW',t[1]),t[2]
        elif t[0]=='SDS': k,v=('SDS',t[1]),t[2]
        elif t[0]=='PHY': k,v=('PHY',t[1]+' '+t[3]),t[4]
        else: continue
        d.setdefault(k,[]).append(v)
    return d
SKIP_SW=lambda a: 0xe000<=a<0x10000 or a in(0x13c2,0x13c0) # 8051 program, unlock keys
u,x=load(sys.argv[1]),load(sys.argv[2])
same=[];diff=[];miss=[]
for k in sorted(u):
    if k[0]=='SW' and SKIP_SW(int(k[1],16)): continue
    a=u[k][-1]
    if k not in x: miss.append((k,a))
    elif x[k][-1]==a: same.append((k,a))
    else: diff.append((k,a,x[k]))
print(f'same final value: {len(same)}'); print('  '+', '.join(f'{k[0]} {k[1]}={v}' for k,v in same))
print(f'different: {len(diff)}')
for k,a,l in diff: print(f'  {k[0]} {k[1]}: U-Boot {a}  Linux {" ".join(l[-4:])}')
print(f'only U-Boot writes: {len(miss)}')
for k,a in miss: print(f'  {k[0]} {k[1]} = {a}  ({len(u[k])}x)')
