# SPDX-License-Identifier: GPL-2.0-only
"""A small "virtual router" for the boot path, in unicorn.

It runs the REAL factory U-Boot binary of a sibling (TP-Link Archer C6 v4, same
MT7626 chip, same U-Boot source tree; from the public flash dump in refs/git/c6-re)
from its first instruction, with register level models of the UART, timer, watchdog,
GPIO inputs and SPI-NOR controller. Flash can only be changed the way the real chip
allows: erase sets 4K/32K/64K blocks to FF, programming clears bits.

The C6 v4 has 8 MiB and two firmware slots, the A8 has 4 MiB and one. Seven data
constants are patched so that the code uses the A8's map; no instruction that makes
a decision is touched. The A8's own factory U-Boot is not public, so this is the
nearest available evidence, not proof about the A8.

BOOT=a8 in the environment uses an A8's own factory boot loader instead: put the first
0x25000 bytes of your own flash backup at stock/own-boot.bin (tested: 4 MiB chip, one firmware slot, build of Feb 2020).
That binary runs completely unpatched.
"""
import hashlib, lzma, os, struct
from unicorn import *
from unicorn.arm_const import *

A8 = os.environ.get("BOOT") == "a8"
DUMP = "/w/stock/own-boot.bin" if A8 else "/w/refs/git/c6-re/dumped_flash/flash.bin"
CHIP = 0x400000 if A8 else 0x800000
JMP = 0x2650 if A8 else 0x26d4                       # its do_jmp code, see relocation()
LINK = 0x41E00000
RAM, RAM_SIZE = 0x40000000, 0x2000000


def factory_uboot(enforce=False):
    d = open(DUMP, "rb").read()[:0x25000]
    o = d.index(b"\x27\x05\x19\x56" + (b"\xa3\xbe" if A8 else b"\xcc\xf1"))
    n, = struct.unpack_from(">I", d, o + 12)
    b = bytearray(lzma.LZMADecompressor(format=lzma.FORMAT_ALONE).decompress(d[o + 64:o + 64 + n]))
    assert hashlib.sha256(b).hexdigest().startswith(SHA), hashlib.sha256(b).hexdigest()

    if A8:
        assert not enforce
        return bytes(b)

    def put(addr, old, new):
        assert struct.unpack_from("<I", b, addr - LINK)[0] == old, hex(addr)
        struct.pack_into("<I", b, addr - LINK, new)
    put(0x41e2a0c4 + 0, 0x30000, 0x25000)            # firmware offset
    put(0x41e2a0f4 + 4, 0x3d0000, 0x3c3000)          # firmware size
    put(0x41e2a0c4 + 40, 0x2f000, 0x7e0000)          # dual-image flag: move out of the A8's 4 MiB
    put(0x41e2192c, 0x307fe000, 0x303fe000)          # PROFILE
    put(0x41e21934, 0x0c800002, 0x0c800001)          # product id
    put(0x41e21a08, 0x307d0000, 0x303f6000)          # user config offset
    put(0x41e219e8, 0xe3a01801, 0xe3a01a06)          # user config size 0x10000 -> 0x6000
    if enforce:                                      # HYPOTHETICAL build that refuses unsigned files:
        put(0x41e21814, 0xe59f0040, 0xe3e00000)      #   mvn r0, #0
        put(0x41e21818, struct.unpack_from("<I", b, 0x21818)[0], 0xea000005)   #   b to the function's exit
    return bytes(b)


SHA = "e333ac5679f4e1e7" if A8 else "4a57f7b843325ed5"


class Router:
    def __init__(self, flash, button=False, nonrst2=0, enforce=False, switch_held=False):
        self.enforce = enforce
        self.flash = bytearray(flash) + b"\xff" * (CHIP - len(flash))
        self.button, self.regs, self.uart, self.flash_ops = button, {0x10212024: nonrst2}, bytearray(), []
        # GPIO 60 = switch reset. switch_held: the worst case of a warm restart, where the
        # chip keeps the pin driven low (whether it really does is UNKNOWN).
        self.sw, self.gpio_log = [], []
        if switch_held: self.regs[0x10217010] = 1 << 28
        self.ticks, self.resets, self.log_mark = 0, 0, 0
        self.cold_start()

    # ------------------------------------------------------------ machine
    def cold_start(self):
        u = self.u = Uc(UC_ARCH_ARM, UC_MODE_ARM)
        u.ctl_set_cpu_model(UC_CPU_ARM_CORTEX_A7)
        u.mem_map(RAM, RAM_SIZE)
        u.mem_map(0, 0x10000)                        # boot ROM window: readable on the chip
        u.mem_map(0x30000000, CHIP)
        u.mem_write(0x30000000, bytes(self.flash))
        u.mem_write(LINK, factory_uboot(self.enforce))
        for base, size in ((0x10000000, 0x2000000), (0x1A000000, 0x2000000)):
            u.mmio_map(base, size, self.rd, base, self.wr, base)
        self.invalid = []
        u.hook_add(UC_HOOK_MEM_INVALID, self.bad)
        u.hook_add(UC_HOOK_MEM_WRITE, self.rom_write, begin=0x30000000, end=0x307fffff)
        u.reg_write(UC_ARM_REG_CPSR, 0xD3)
        u.reg_write(UC_ARM_REG_SP, 0x41000000)
        self.stop_reason = None
        self.regs[0x10212000] = 0x5D                 # watchdog as the SPL leaves it, but running
        self.sf = {"prg": [0] * 6, "shreg": [0] * 11, "radr": [0] * 4, "wbuf": bytearray(), "wel": 0, "sr": 0}

    def bad(self, u, acc, addr, size, val, _):
        self.invalid.append((acc, hex(addr), hex(u.reg_read(UC_ARM_REG_PC)))); return False

    def rom_write(self, u, acc, addr, size, val, _):
        self.invalid.append(("store into NOR window", hex(addr), hex(u.reg_read(UC_ARM_REG_PC)))); u.emu_stop()

    def stop(self, why):
        self.stop_reason = why; self.u.emu_stop()

    def hook(self, addr, fn):
        self.u.hook_add(UC_HOOK_CODE, lambda u, pc, n, _: fn(), begin=addr, end=addr)

    def run(self, pc, seconds=60, until=0x50000000):
        self.stop_reason = None
        try:
            self.u.emu_start(pc, until, timeout=int(seconds * 1e6))
        except UcError as e:
            self.stop_reason = f"{e} {self.invalid[-2:]}"
        if not self.stop_reason and self.reg(15) != until:
            self.stop_reason = f"timeout pc={self.reg(15):#x} lr={self.reg(14):#x}"
        return self.stop_reason

    def reg(self, n):
        return self.u.reg_read({13: UC_ARM_REG_SP, 14: UC_ARM_REG_LR, 15: UC_ARM_REG_PC}.get(n, UC_ARM_REG_R0 + n))

    def text(self):
        t = self.uart[self.log_mark:].decode(errors="replace").replace("\r", ""); self.log_mark = len(self.uart)
        return t

    # -------------------------------------------------------- peripherals
    def rd(self, u, off, size, base):
        a = base + off
        if a == 0x11002014: return 0x60                                   # UART: ready, no input
        if 0x10004000 <= a < 0x10005000: self.ticks += 400; return self.ticks & 0xffffffff
        if 0x10217200 <= a < 0x10217280:                                  # GPIO inputs, buttons active low
            return 0xffffffff & ~((1 << 21) if self.button and a == 0x10217210 else 0)
        if 0x11014000 <= a < 0x11015000: return self.sf_read(a - 0x11014000)
        if a == 0x1B110004: return self.regs.get(a, 0) & 0x7fffffff       # MDIO: never busy, no PHYs
        return self.regs.get(a & ~3, 0) >> (8 * (a & 3))

    def wr(self, u, off, size, val, base):
        a = base + off
        if a == 0x11002000:
            self.uart.append(val & 255); return
        if 0x11014000 <= a < 0x11015000: return self.sf_write(a - 0x11014000, val)
        if 0x10217000 <= a < 0x10217400:
            reg = a & 0xF
            if a < 0x10217200 and reg in (4, 8):                          # set / clear registers
                old = self.regs.get(a - reg, 0)
                self.regs[a - reg] = old | val if reg == 4 else old & ~val
            else: self.regs[a & ~3] = val
            pc = u.reg_read(UC_ARM_REG_PC)
            self.gpio_log.append((pc, a, val))
            if self.switch_reset() != (self.sw[-1][2] if self.sw else None):
                self.sw.append((self.ticks, pc, self.switch_reset()))
            return
        self.regs[a & ~3] = val
        if a == 0x10212014 and val == 0x1209:
            self.resets += 1; self.stop("RESET")

    def switch_reset(self):
        """Level on GPIO 60: 0 = switch held in reset, 1 = released, 'z' = not driven by the GPIO block."""
        r = lambda a: self.regs.get(a, 0)
        if r(0x10217370) >> 16 & 15 or not r(0x10217010) >> 28 & 1: return "z"
        return r(0x10217110) >> 28 & 1

    def sf_read(self, r):
        s = self.sf
        if r == 0x08: return s["sr"]
        if 0x38 <= r <= 0x5C: return s["shreg"][(r - 0x38) // 4]
        if r in (0x00, 0x718): return 0
        return self.regs.get(0x11014000 + r, 0)

    def sf_write(self, r, v):
        s = self.sf
        self.regs[0x11014000 + r] = v
        if 0x20 <= r <= 0x34: s["prg"][(r - 0x20) // 4] = v & 255
        elif 0x10 <= r <= 0x18: s["radr"][(r - 0x10) // 4] = v & 255
        elif r == 0xC8: s["radr"][3] = v & 255
        elif r == 0x98: s["wbuf"] += struct.pack("<I", v)
        elif r == 0x718 and v & 1:                                        # DMA read
            src, dst, end = (self.regs[0x11014000 + k] for k in (0x71C, 0x720, 0x724))
            self.u.mem_write(dst, bytes(self.flash[src:src + end - dst]))
        elif r == 0x00: self.sf_command(v)

    def sf_command(self, c):
        s = self.sf
        if c & 4:                                                         # shift out PRGDATA5..0
            op, arg = s["prg"][5], s["prg"][4::-1]
            if op == 0x06: s["wel"] = 1
            elif op == 0x9F: s["shreg"][:3] = [0x16, 0x40, 0xC8] if A8 else [0x17, 0x70, 0x1C]   # GD25Q32, EN25QH64
            elif op in (0x20, 0x52, 0xD8):
                n = {0x20: 0x1000, 0x52: 0x8000, 0xD8: 0x10000}[op]
                a = (arg[0] << 16 | arg[1] << 8 | arg[2]) & ~(n - 1)
                self.program(a, None, n)
            elif op == 0xC7: raise AssertionError("chip erase")
        if c & 0x10:                                                      # page / byte program
            a = s["radr"][0] | s["radr"][1] << 8 | s["radr"][2] << 16
            buffered = self.regs.get(0x11014064, 0) & 1
            data = bytes(s["wbuf"]) if buffered else bytes([self.regs.get(0x1101401C, 0) & 255])
            s["wbuf"].clear(); self.program(a, data, len(data))
            if not buffered:
                a += 1; s["radr"][:3] = [a & 255, a >> 8 & 255, a >> 16 & 255]

    def program(self, a, data, n):
        assert self.sf["wel"], "write without WREN"
        self.sf["wel"] = 0
        if data is None: self.flash[a:a + n] = b"\xff" * n
        else:
            assert (a & 255) + n <= 256, "page wrap"
            self.flash[a:a + n] = bytes(x & y for x, y in zip(self.flash[a:a + n], data))
        self.u.mem_write(a + 0x30000000, bytes(self.flash[a:a + n]))
        self.flash_ops.append(("erase" if data is None else "program", a, n))

    # ------------------------------------------------------- conveniences
    def relocation(self):
        """Where U-Boot moved itself: found by its do_jmp code."""
        code = factory_uboot()[JMP:JMP + 20]
        ram = bytes(self.u.mem_read(RAM, RAM_SIZE))
        p = ram.find(code); last = None
        while p >= 0: last = p; p = ram.find(code, p + 4)
        return RAM + last - JMP - LINK

    def call(self, link_addr, *args, seconds=100):
        """Call a U-Boot function (address as linked) in its relocated copy."""
        for i, v in enumerate(args): self.u.reg_write(UC_ARM_REG_R0 + i, v)
        self.u.reg_write(UC_ARM_REG_LR, 0x50000000)
        why = self.run(link_addr + self.relocation(), seconds)
        r = self.reg(0)
        return (r - (1 << 32) if r >> 31 else r) if why is None else why
