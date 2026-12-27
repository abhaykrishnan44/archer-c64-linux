#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Run the A8's OWN stock web-upgrade check (upgrade_checkFirmware in TPOS build
240812) on files, inside unicorn. This is the code behind the stock web page.

  tpos_check.py FILE...

Native: MD5, header, size and RSA code. Modelled: the logger, the heap, the
partition sizes, and the
two calls that read this unit's identity (product id, version, brand).
"""
import struct, sys
from unicorn import *
from unicorn.arm_const import *
BASE = 0x40205000
TPOS = open("/w/stock/ex/000fdd8.bin", "rb").read()
STOP, FILEBUF, HEAP, STACK = 0x50000000, 0x44000000, 0x46000000, 0x43f00000
ERR = {0: "ACCEPTED", 3: "bad format", 0xa: "bad MD5", 0xf: "wrong product", 0x6f: "RSA signature check failed"}

def run(data, oem=1, trace=False):
    u = Uc(UC_ARCH_ARM, UC_MODE_ARM); u.ctl_set_cpu_model(UC_CPU_ARM_CORTEX_A7)
    u.mem_map(0x40000000, 0x8000000); u.mem_map(STOP, 0x1000)
    u.mem_write(BASE, TPOS); u.mem_write(FILEBUF, data)
    log, heap, faults = [], [HEAP], []
    R = u.reg_read
    def cstr(a):
        b = bytes(u.mem_read(a, 200)); return b.split(b"\0")[0].decode(errors="replace")
    def ret(v=0):
        u.reg_write(UC_ARM_REG_R0, v & 0xffffffff); u.reg_write(UC_ARM_REG_PC, R(UC_ARM_REG_LR))
    def model_read(*a):                                   # 0x4024b994(id, buf)
        if R(UC_ARM_REG_R0) != 0: return ret()            # other settings: all zero
        b = bytearray(0x180)
        struct.pack_into("<I", b, 0x130, 0x0C800001)      # product id
        struct.pack_into("<I", b, 0x13c, 0x5a010d0f)      # installed version
        struct.pack_into("<I", b, 0x144, oem)             # brand, selects the public key
        u.mem_write(R(UC_ARM_REG_R1), bytes(b)); ret()
    def logger(*a):
        log.append(cstr(struct.unpack("<I", u.mem_read(R(UC_ARM_REG_SP), 4))[0])); ret()
    def support(*a):                                      # checkSupportListEntry
        ret(int(struct.unpack(">I", u.mem_read(R(UC_ARM_REG_R0), 4))[0] == 0x0C800001))
    hooks = {0x4024b994: model_read, 0x402446ac: logger, 0x403712f0: support,
             # partition table lookups (static table at 0x4062d050 in the same file)
             0x4040a988: lambda *a: ret(1),
             0x4040ab5c: lambda *a: ret({0: 0x25000, 1: 0x3c3000}[R(UC_ARM_REG_R0)]),
             0x403712c0: lambda *a: ret(0x494D4730)}
    def malloc(*a):
        n = R(UC_ARM_REG_R0); p = heap[0]; heap[0] += (n + 31) & ~15; ret(p)
    def calloc(*a):
        n = R(UC_ARM_REG_R0) * R(UC_ARM_REG_R1); p = heap[0]; heap[0] += (n + 31) & ~15; ret(p)
    for a, k in HEAPFN.items(): hooks[a] = {"malloc": malloc, "calloc": calloc, "free": lambda *x: ret()}[k]
    for a, f in hooks.items(): u.hook_add(UC_HOOK_CODE, f, begin=a, end=a)
    def bad(uc, acc, addr, size, val, _):
        faults.append((hex(R(UC_ARM_REG_PC)), hex(addr), hex(R(UC_ARM_REG_LR)))); return False
    u.hook_add(UC_HOOK_MEM_INVALID, bad)
    if trace:
        u.hook_add(UC_HOOK_CODE, lambda uc, pc, n, _: struct.unpack("<I", uc.mem_read(pc, 4))[0] >> 24 == 0xeb and print(hex(pc), "bl", hex((pc + 8 + (((struct.unpack('<I', uc.mem_read(pc, 4))[0] & 0xffffff) ^ 0x800000) - 0x800000) * 4)), [hex(R(r)) for r in (UC_ARM_REG_R0, UC_ARM_REG_R1, UC_ARM_REG_R2)]), begin=trace[0], end=trace[1])
    u.reg_write(UC_ARM_REG_CPSR, 0x600001d3)              # mode first: SP is banked
    for r, v in ((UC_ARM_REG_SP, STACK), (UC_ARM_REG_LR, STOP), (UC_ARM_REG_R0, 0), (UC_ARM_REG_R1, FILEBUF),
                 (UC_ARM_REG_R2, len(data)), (UC_ARM_REG_R3, 0)): u.reg_write(r, v)
    u.mem_write(STACK, bytes(64))
    try:
        u.emu_start(0x40371784, STOP, timeout=100_000_000)
    except UcError as e:
        return None, log + [f"emulation stopped: {e} {faults} pc={R(UC_ARM_REG_PC):#x}"]
    if R(UC_ARM_REG_PC) != STOP: return None, log + [f"timeout pc={R(UC_ARM_REG_PC):#x} lr={R(UC_ARM_REG_LR):#x}"]
    return R(UC_ARM_REG_R0), log
HEAPFN = {0x404fbdb8: "malloc", 0x4057ceb4: "free"}
if __name__ == "__main__":
    tr = None
    a = sys.argv[1:]
    if a[0] == "-t": tr = (int(a[1], 16), int(a[2], 16)); a = a[3:]
    for f in a:
        rc, log = run(open(f, "rb").read(), trace=tr)
        print(f"{f}: {ERR.get(rc, rc)}  {log}")
