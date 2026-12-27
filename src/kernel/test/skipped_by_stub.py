#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""What does the U-Boot stage do that our boot stub replaces? Boot the stock A8
image in the virtual router of src/boot and list every register that the A8's
own second U-Boot writes before it starts the stock system."""
import sys,collections
sys.path[:0]=['/w/src/boot/tests/emu','/w/src/boot/tools']
import test_chain as t, vrouter
from unicorn.arm_const import UC_ARM_REG_PC
log=[]
orig=vrouter.Router.wr
def wr(self,u,off,size,val,base):
    log.append((self.u.reg_read(UC_ARM_REG_PC),base+off,val,size)); return orig(self,u,off,size,val,base)
vrouter.Router.wr=wr
r,text,at=t.power_on(t.stock_flash()); print('ended at:',at,'writes:',len(log)); print(text[-700:])
# second stage = everything after the first write from the last "U-Boot" start
def second(pc): return 0x41c00000<=pc<0x41d00000 or 0x41e00000<=pc<0x42000000 or 0x40200000<=pc<0x40280000
marks=collections.OrderedDict()
for pc,a,v,s in log: marks.setdefault((pc>>16),[0,None,None]); m=marks[pc>>16]; m[0]+=1; m[1]=m[1] or hex(a); m[2]=hex(a)
for k,m in marks.items(): print('code at %#x0000: %d writes, first %s last %s'%(k,*m))
import pickle; pickle.dump(log,open('/w/build/backup/stage2.pkl','wb'))
