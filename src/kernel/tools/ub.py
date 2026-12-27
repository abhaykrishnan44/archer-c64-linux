#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Find who refers to a string in the A8's stock U-Boot (decompressed), and list function starts."""
import struct,sys
from capstone import *
d=open(sys.argv[1],'rb').read(); base=int(sys.argv[2],16)
w=[struct.unpack_from('<I',d,i)[0] for i in range(0,len(d)-3,4)]
def refs(v):
    return [i*4 for i,x in enumerate(w) if x==v]
md=Cs(CS_ARCH_ARM,CS_MODE_ARM)
def func_start(o):
    while o>0:
        x=w[o//4]
        if (x&0xffff4000)==0xe92d4000 or x==0xe52de004: return o   # push {..lr} / str lr
        o-=4
    return 0
for s in sys.argv[3:]:
    p=-1
    while (p:=d.find(s.encode(),p+1))>=0:
        for lit in refs(p+base):
            users=[o for o in range(max(0,lit-4096),lit,4) if (w[o//4]&0x0f7f0000)==0x051f0000 and (o+8+((w[o//4]&0xfff) if w[o//4]&(1<<23) else -(w[o//4]&0xfff)))==lit]
            print(s[:30],'str',hex(p),'lit',hex(lit),'used',[hex(u) for u in users],'func',[hex(func_start(u)) for u in users])
