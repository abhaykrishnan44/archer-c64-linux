#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Boot a real Linux zImage through the stub under QEMU (virt, Cortex-A7).
Same stub source; only the UART and the address of the "flash" window differ,
because QEMU has no MT7626. Run in the container."""
import argparse, lzma, os, subprocess, sys
H = os.path.dirname(os.path.abspath(__file__)); O = "/w/build/boot"
sys.path.insert(0, H + "/../../tools")
import a8img
def sh(*c, **k): return subprocess.run(c, check=True, **k)
sh("arm-linux-gnueabi-gcc", "-nostdlib", "-static", "-Wl,-Ttext=0x4d000000", "-Wl,--build-id=none", "-o", O + "/shim.elf", H + "/shim.S")
sh("arm-linux-gnueabi-objcopy", "-O", "binary", "-j", ".text", O + "/shim.elf", O + "/shim.bin")
Q = ["qemu-system-arm", "-M", "virt,gic-version=2", "-cpu", "cortex-a7", "-m", "256", "-nographic", "-no-reboot", "-nic", "none"]
sh(*[a + ",dumpdtb=" + O + "/virt.dtb" if a.startswith("virt") else a for a in Q], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
sh("fdtput", "-t", "s", O + "/virt.dtb", "/chosen", "bootargs", "console=ttyAMA0 panic=-1 " + " ".join(sys.argv[1:]))
a8img.FLASH_BASE = 0x48000000
a8img.build(argparse.Namespace(stub=O + "/stub-qemu.bin", kernel=O + "/qemu-zImage", dtb=O + "/virt.dtb", rootfs=None,
    any_rootfs=False, version=1, watchdog=0, attempts=0, output=O + "/qemu-image.bin"))
img = open(O + "/qemu-image.bin", "rb").read()[20:]
open(O + "/qemu-flash.bin", "wb").write(img)
size = int.from_bytes(img[0x80 + 12:0x80 + 16], "big")
open(O + "/qemu-stub-run.bin", "wb").write(lzma.LZMADecompressor(format=lzma.FORMAT_ALONE).decompress(img[0xc0:0xc0 + size]))
try:
    r = subprocess.run(Q + ["-device", f"loader,file={O}/qemu-flash.bin,addr=0x48025000,force-raw=on",
        "-device", f"loader,file={O}/qemu-stub-run.bin,addr=0x41c00000,force-raw=on",
        "-device", f"loader,file={O}/shim.bin,addr=0x4d000000,force-raw=on,cpu-num=0"],
        stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=60).stdout
except subprocess.TimeoutExpired as e:
    r = e.stdout or b""
open(O + "/qemu-boot.log", "wb").write(r)
t = r.decode(errors="replace"); print(t[:1500]); print("..."); print(t[-500:])
ok = "A8: starting Linux" in t and "A8-BOOT-TEST: userspace reached" in t
print("PASS" if ok else "FAIL"); sys.exit(not ok)
