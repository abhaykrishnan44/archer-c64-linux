# The router system

One program of our own, `a8`, does most of the work: it is `init`, supervises the other programs, sets up network and firewall, serves the web page, and forwards name lookups over an encrypted connection. It is written in Rust without third-party packages. `unsafe` code is confined to system calls and the link to the crypto libraries (`sys.rs`, `tls.rs`).

Around it: busybox, dnsmasq, hostapd, wpa_supplicant, dropbear, pppd, odhcp6c, musl, and wolfSSL.

**No cloud, no telemetry, no UPnP.**

## Functions

| Function | On the real router | In the test lab |
|---|---|---|
| Home network, DHCP, local names | works | tested |
| Internet over another Wi-Fi network | works | tested |
| Wi-Fi access point, automatic channel | works | tested, simulated radios |
| Admin page over HTTP and HTTPS | works | tested, also in Chromium |
| Settings kept in flash | works | tested, with 16 power cuts while saving |
| Firmware update from the page | works | tested, with power cuts |
| Front lights | work | tested |
| Internet by cable: DHCP, fixed address, PPPoE, VLAN | not tested | tested |
| IPv6 with prefix delegation | not tested | tested |
| Guest network | not tested | tested with a wired stand-in |
| WireGuard server with QR code, WireGuard client | starts; no traffic tested | tested against the reference tools |
| Port forwards, traffic shaping | start; no traffic tested | tested |
| Block lists, encrypted lookups with certificate check | not measured separately | tested with 60,000 names |
| SSH, keys only, off by default | starts | tested |
| Reset button held for 10 seconds | not tested | not tested |

## First start

1. The router is at `http://192.168.77.1`. It gives out addresses but does **not** share the internet yet.
2. Wi-Fi is one 2.4 GHz network with WPA3. Its password is the PIN on the label of your unit. Without a readable PIN, Wi-Fi stays off.
3. The page asks for an admin password of at least 10 characters and for a Wi-Fi name and password. Every other command is refused until then.
4. Only then is forwarding switched on. If the firewall cannot be loaded, forwarding stays off.

## Internet over another Wi-Fi network

Internet page, "Source". One band joins the other network (5 GHz unless changed), the other band carries your own. The home range is 192.168.77.0/24, so that it does not clash with the usual 192.168.0.x and 192.168.1.x of the router in front.

## Lights

| Light | Meaning |
|---|---|
| Power | blinks while starting or writing firmware, then steady |
| 2.4 GHz | own network is on the air |
| 5 GHz | joined, or own network on the air; slow blink while trying |
| LAN | a port has a link |
| Internet | green: something on the internet answers. Orange: connected, but nothing answers. Off: no connection |

## Settings

One text file, in two copies in the 88 KiB settings area, each with a number and a checksum. The older one is overwritten, and the newer one stays until the write has been read back. If both are damaged, the router starts as new, with sharing off.

## Updates

- Accepted only if product, lengths and checksum are right. A file that carries a boot loader is refused.
- The program can only open the firmware area for this. Boot loader, MAC address and calibration are out of its reach.
- A file signed with your own key (Ed25519) is shown as signed. An unsigned one needs an explicit "I trust this file". That also keeps the way back to TP-Link's firmware open.
- The first block is written last. If the power fails in between, the factory loader sees a bad image and opens its recovery page.
- The file is held in memory while it is checked. If too little is free, the page says so and asks for a restart first.

## Memory

About 20 MB are usable after the kernel. On the real router 12-14 MB stayed free with both bands busy. In the lab, with a guest network, WireGuard, shaping, a 60,000-name block list, downloads and 9,000 half-open connections at once, 2.6 MB stayed free and nothing was killed.

`vm.watermark_boost_factor=0` is needed on such a small machine. Without it the kernel held back 4 MB after a fragmented allocation and killed programs during an update.

## Left out

Dynamic DNS, statistics for each device, scheduled Wi-Fi, WPS, mesh, DNSSEC checking on the router, a package system, languages other than English, updates that install themselves.

## Files

| | |
|---|---|
| `build.sh` | builds everything; run it as `./rk ./build.sh [step...]` |
| `a8/` | the program |
| `www/` | the page |
| `configs/`, `patches/` | for the other programs |
| `mkrootfs.sh`, `checkfp.sh`, `sizes.sh` | root file system, check for floating-point code, size table |
| `sign.py` | update key and signatures |
| `test/` | the lab: virtual machines joined by local sockets, without any outside network |
