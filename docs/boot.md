# Installing, recovery, and how the router starts

**Read this to the end before you upload anything.** It describes one Archer A8 v1.6 (US). Other units may have another boot loader, and nobody has checked them.

## The parts of the flash

| Address | Content | |
|---|---|---|
| 0x000000-0x025000 | TP-Link's factory boot loader | never written by this firmware |
| 0x025000-0x3e8000 | firmware | replaced |
| 0x3e8000-0x3fe000 | settings | used by this firmware for its own settings |
| 0x3fe000-0x3ff000 | MAC address and PIN of your unit | never written |
| 0x3ff000-0x400000 | radio calibration of your unit | never written |

**The last two parts and the boot loader exist only in your router.** They cannot be downloaded anywhere. That is why the first step below is a full copy.

This firmware protects them twice: as read-only partitions, and in the driver of the flash chip, which refuses writes there.

## The recovery page

The factory boot loader has an upload page of its own. It is the way in, and the way back.

1. Connect one computer to a yellow LAN port. Unplug every other cable.
2. Switch the router off. Hold the reset button, switch it on, and keep holding for 10 seconds.
3. Open `http://192.168.0.1` in a browser.

On the tested unit this page accepts files without TP-Link's signature. The normal update page of TP-Link's firmware does not: it refused our files in a test with its own code.

If another router in your home also uses 192.168.0.1, make sure you talk to the right one.

## Installing, in this order

1. **Write down your settings.** They will be erased.
2. **Have the way back ready:** TP-Link's unchanged file for your exact router.
3. **Upload `a8-diag-page-first.bin`** on the recovery page. It starts no Linux. It opens the same upload page again, with four extra addresses:
   - `/flash.bin`: the whole flash, takes 2 to 3 minutes
   - `/unit.bin`: the last 8 KiB, with MAC address, PIN and calibration
   - `/boot.bin`: the boot loader
   - `/log.txt`: what the start-up code has seen
4. **Fetch `/flash.bin` twice and compare.** Both must be 4,194,304 bytes and identical. Keep two copies in different places, and keep them private.
5. **Upload `a8-router.bin`** on the same page.
6. After about 30 seconds the router is at `http://192.168.77.1`. It shares no internet until you have set a password and a Wi-Fi name there.

The diagnostic image contains no driver that can write flash. `src/kernel/backup/pack.sh` checks this in the finished file.

Steps 3 to 5 are the path that was taken on the real router, with earlier builds of both files. A diagnostic image built from the present sources has only been tested in an emulator.

## Going back to TP-Link's firmware

Open the recovery page with the reset button and upload TP-Link's unchanged file. On a virtual router running the tested unit's own boot loader, this worked from every state we tried, also after a power cut in the middle of writing.

## If something goes wrong

| What happens | What you see | What to do |
|---|---|---|
| The file is damaged or for another product | the page refuses it, nothing is written | upload a good file |
| Power fails while writing | recovery page at the next start, without the button | upload again |
| Linux crashes or hangs while starting | restart, then the recovery page by itself, with the crash report at `/log.txt` | upload a good file |
| Linux crashes or hangs after at least 10 good minutes | it starts again by itself, up to three times in a row; then the recovery page | read the log; upload a good file if it is at the page |
| Nothing reacts | | recovery page with the reset button |
| The boot loader itself is damaged | nothing at all | open the case; an SPI programmer and your own backup |

The third row was seen on the real router. Why a crash cannot block the way back: the factory boot loader looks at the reset button before it looks at our file.

## What happens at power-on

1. The factory boot loader sets up the memory and waits one second for a key on the serial port (115200 8N1; `tpl` stops it).
2. It looks at the reset button.
3. It checks the MD5 sum of the firmware area. A wrong sum opens the recovery page.
4. It jumps to 0x30025080, a U-Boot image header inside the firmware area, and unpacks what follows it to 0x41C00000.
5. TP-Link has a second U-Boot there. We have a small stub instead, which saves about 60 KiB.

**The stub** (`src/kernel/diag/`) copies the kernel to 0x41000000 and the device tree to 0x40F00000, checks both with CRC32, starts the watchdog, switches the memory unit and caches off, and jumps. It never writes flash.

It also leaves a mark in memory and in a register that survives a restart. Linux clears it on an orderly restart. If the mark is still there, something crashed: the stub then opens the factory's own page and adds the log of the crash, which Linux keeps in 112 KiB of memory.

**Except when the firmware has already run well.** After 10 minutes with the page and the name service running, the router marks itself as proven. A crash after that starts Linux again, so that a router far away comes back by itself. After three such restarts in a row, without 10 good minutes in between, it stops at the recovery page after all. The end of the text before the crash is in `/proc/a8_crash` and in the diagnosis file. Cutting the power clears the mark.

`src/boot/stub/` holds an older and simpler version, used by some tests.

**The network switch** connects all ports, internet and home, until somebody separates them. On the tested unit the factory boot loader keeps it in reset when it starts our file, so there is no such moment.

Facts from the tested unit's boot loader: it accepts files up to 0x3d5000 bytes, and a recovery upload erases only 0x3fa000-0x3fc000 of the settings. Our settings can therefore survive one.

## The image tool

    a8img.py build --stub S --kernel zImage --dtb D --rootfs R -o OUT
    a8img.py check FILE
    a8img.py info FILE
    a8img.py probe OFFICIAL.bin -o probe.bin

A firmware file has two MD5 sums: an outer one over the whole file with a fixed key, and an inner one with the sum and signature fields blanked. The tool refuses files that would not fit, and files that would make the loader overwrite itself.

**The harmless test.** `probe` takes TP-Link's official file, blanks the signature and corrects the sums. If the recovery page accepts it, your unit allows unsigned files, and you have simply installed TP-Link's firmware again. If not, nothing is written, and this project cannot be installed on your unit without opening it. If it is accepted, your settings are erased.

## Tests

`src/boot/tests/` runs real boot loader code in an emulator: that of an Archer C6 v4 from a public dump, and with `BOOT=a8` that of your own backup. Installing, returning to stock, power cuts and the crash page all pass on both. An emulator does not model caches or timing.
