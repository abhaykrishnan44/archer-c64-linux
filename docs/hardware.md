# The hardware

"Seen" means seen on the one Archer A8 v1.6 (US) this was developed on. Everything else names its source.

## Overview

| Part | What | Basis |
|---|---|---|
| Chip | MediaTek MT7626 (marked TP1900BN on FCC photos), one ARM Cortex-A7 | seen; photos |
| Floating-point unit | **none.** Programs must be built without it | seen |
| Memory | 32 MiB, inside the chip. TP-Link's U-Boot has the size built in | U-Boot; Linux runs with it |
| Flash | 4 MiB SPI NOR (GD25Q32 on FCC photos) | seen, size |
| Network switch | RTL8367S, chip id 0x6367, 5 gigabit ports, 2.5 Gbit/s to the processor | seen |
| Radio | inside the chip, 2.4 and 5 GHz at the same time, 3 streams each; front ends MT7761N and MT7762N | seen in use; photos |

FCC filing with photos: https://fccid.io/TE7A8 . They show a sample from 2020, board 1912102A8-1.0. The board of the tested unit has not been looked at, since the case was never opened.

Some RTL8367S are of the type **-VB** (chip id 0x6642), which works differently. This firmware recognises it, keeps the switch in reset and stops.

## Lights and buttons

GPIO numbers come from TP-Link's published U-Boot source for the Archer C80 v1. The front lights all work with them on the tested unit.

| | GPIO | On when |
|---|---|---|
| Power | 59 | low |
| 2.4 GHz | 58 | low |
| 5 GHz | 57 | low |
| LAN | 56 | low |
| Internet, green | 21 | high |
| Internet, orange | 55 | high |
| Reset button | 53 | pressed = low, not tested under Linux |
| WPS button | 54 | pressed = low, not tested under Linux |
| Switch reset | 60 | low = reset |

## Serial port

Not needed for this firmware, and not located on the A8. Two layouts are known from sibling models:

- **Two round pads beside the chip** (Archer C6 v4, C80 v1), marked TP3 and TP4.
- **Four holes at the edge near the flash chip** (Archer C64), marked 3V3 GND RX TX.

115200 baud, 8N1, 3.3 V on the siblings. A 5 V adapter can destroy the chip. Never connect the supply pin.

To find the pads: with the power off, find ground with a meter. Connect only ground and the adapter's receive wire, then switch on. The pad that prints text is the router's transmit pad.

## A larger flash chip

TP-Link's second U-Boot already knows several 8 and 16 MiB chips, among them W25Q64, W25Q128 (id EF 40 18), GD25Q64 and GD25Q128. The Archer C6 v4 uses the same MT7626 with 8 MiB. **Nobody has tried a larger chip on an A8.** If you do, copy your own complete flash to the start of the new chip. Another router's copy has the wrong radio calibration.

## Similar routers

The Archer C80 v1, C6 v4, C64 and RAC1950G use the same chip. The main program in TP-Link's A8 download is the same file as in the one for the C80 v1, and so are the radio files. **This firmware has not been tried on any of them.** Their flash layout, calibration or lights can differ.

Do not install a European firmware on a US router, or the other way round. TP-Link warns against it.

## Useful links

- Archer C80 port by Castish: https://github.com/Castish/openwrt
- U-Boot source for the C88: https://github.com/a-andre/u-boot_mt7626_archer_c88
- Research on the C6 v4: https://github.com/hacefresko/TP-Link-Archer-C6-EU-re and https://github.com/issacnetero/router-firmware-research
- OpenWrt forum on the C6 v4: https://forum.openwrt.org/t/adding-support-for-archer-c6-v4/145399
- TP-Link on the recovery page: https://www.tp-link.com/us/support/faq/1482/
