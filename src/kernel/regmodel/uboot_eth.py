#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Run the Ethernet start-up of the A8's stock U-Boot (from your own TP-Link download, decompressed)
in Unicorn against model.h and print every register write.
usage: uboot_eth.py 00000d4.bin libmodel.so [switch-reset-default chip-option]"""
import ctypes, sys
from unicorn import *
from unicorn.arm_const import *
BASE=0x41c00000
code=open(sys.argv[1],'rb').read()
m=ctypes.CDLL(sys.argv[2]); m.a8_read.restype=ctypes.c_uint32
m.a8_init()
if len(sys.argv)>4: m.a8_defaults(int(sys.argv[3],0),int(sys.argv[4]))
LOG=ctypes.CFUNCTYPE(None,ctypes.c_char_p)
out=[]
cb=LOG(lambda s: out.append(s.decode().rstrip('\n'))); m.a8_set_log(cb)
mu=Uc(UC_ARCH_ARM,UC_MODE_ARM)
mu.mem_map(0x40000000,0x04000000)
mu.mem_write(BASE,code)
mu.reg_write(UC_ARM_REG_SP,0x41b00000)
def rd(uc,off,size,base):
    pa=(base+off)&~3; v=m.a8_read(pa)>>(8*(off&3)); return v&((1<<(8*size))-1)
def wr(uc,off,size,val,base):
    pa=(base+off)&~3; sh=8*(off&3); mask=((1<<(8*size))-1)<<sh
    m.a8_write(pa,(val<<sh)&0xffffffff,mask)
for b,l in ((0x10000000,0x01000000),(0x11000000,0x00100000),(0x1b000000,0x00200000)):
    mu.mmio_map(b,l,rd,b,wr,b)
def cstr(p):
    s=b''
    while (c:=bytes(mu.mem_read(p,1)))!=b'\0': s+=c; p+=1
    return s.decode('latin1').replace('\n',' ')
def ret(uc,v=0):
    uc.reg_write(UC_ARM_REG_R0,v); uc.reg_write(UC_ARM_REG_PC,uc.reg_read(UC_ARM_REG_LR))
heap=[0x43000000]
def hook(uc,addr,size,_):
    o=addr-BASE; r0=uc.reg_read(UC_ARM_REG_R0); r1=uc.reg_read(UC_ARM_REG_R1)
    if o==0x1de70: out.append(f'D {r0} us'); ret(uc)
    elif o==0x1dea0: out.append(f'D {r0*1000} us'); ret(uc)
    elif o in (0x47c8,0x4798): out.append(f'# {cstr(r0)!r} r1={r1:#x}'); ret(uc)
    elif o in (0x4cc,0x1f8b8): ret(uc)      # cache flush, eth_register
    elif o==0x4ff8: p=heap[0]; heap[0]+=(r0+63)&~63; ret(uc,p)
mu.hook_add(UC_HOOK_CODE,hook,begin=BASE,end=BASE+len(code))
STOP=0x40100000; mu.mem_write(STOP,b'\xfe\xff\xff\xea')
def call(o,*a):
    for i,x in enumerate(a): mu.reg_write(UC_ARM_REG_R0+i,x)
    mu.reg_write(UC_ARM_REG_LR,STOP)
    try: mu.emu_start(BASE+o,STOP,count=200_000_000)
    except UcError as e:
        print('\n'.join(out)); sys.exit(f'{e} pc={mu.reg_read(UC_ARM_REG_PC)-BASE:#x} lr={mu.reg_read(UC_ARM_REG_LR)-BASE:#x}')
    if mu.reg_read(UC_ARM_REG_PC)!=STOP: out.append('# STOPPED EARLY pc=%#x'%(mu.reg_read(UC_ARM_REG_PC)-BASE))
dev=0x42f00000; mu.mem_write(dev+0x10,bytes.fromhex('020000000001'))
# rt2880_eth_initialize (ring pointers), then its dev->init
call(0x79c4,0)
call(0x7b9c,dev,0)
print('\n'.join(out))
