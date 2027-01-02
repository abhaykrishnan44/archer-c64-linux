# HANDOFF.md — Project State & Next Steps

Last updated: **2027-01-02** (branch **`c64`**, target hardware: **TP-Link Archer C64(US) Ver:1.0**).

## Hardware & Constraints

- **SoC:** MediaTek MT7626 (single-core Cortex-A7, **no FPU**)
- **RAM:** 32 MiB (~25.8 MiB usable, ~13.5 MiB free at idle in Dumb AP mode, 12 MiB ZRam `lzo-rle`)
- **Flash:** 4 MiB EON `en25qh32` SPI-NOR (requires patch `0063` `SECT_4K` so `firmware` + `config` are writable)
- **Switch:** Realtek RTL8367S (`wan`, `lan1`–`lan4`)
- **Firmware size budget:** `3,944,448` B limit (`180,224` B free on `0.51-c64-dfs-full`)
- **Kernel:** Linux `6.12.113` with 65 patches (`0001`–`0062` upstream base, `0063` EON `SECT_4K`, `0064`–`0065` upstream MT7626 sleeping-station fixes)

## What Is Implemented & Verified

- **Multi-Aux & Dumb AP `wan` port (`0.51`):** `aux.port` and new `auxp.*` list (up to 4 extra routed aux ports) allow detaching any bridged port including `wan` when in Dumb AP mode (guarded off in Router mode). `nft::Fw` now accepts `Vec` for `aux` and `aux_dnat`; `#home`, `#net`, and `#fw` render all active aux ports (`aux`, `aux2`, …).
- **Active 802.11v `BSS_TM_REQ` Steering (`0.50`):** `usteer.rs` now sends gentle `BSS_TM_REQ` (`pref=1 abridged=1 disassoc_imminent=0 valid_int=20 neighbor=...`) via `/run/hostapd/wlan{0,1}` to connected clients at or below `wifi.usteer_roam_trig` (disabled when `>= 0`; 30 s per-STA cooldown; ranks same-SSID peers by load/band).
- **LuCI Part 2.A Suite (`0.49`):** added `POST /api/{netdiag,klog,routes,leases,portstats,portset}` (`Command::new("/bin/busybox")`, no shell), `Status → Realtime Graphs` (`#graphs`), `Status → Routes & Neighbors` (`#routes` + static `route.*`), `Kernel Log (dmesg)` tab in `#log`, `Network → Diagnostics` (`#netdiag`), per-port switch errors/drops/MTU/up-down table in `#net`, live DHCP leases + `dname.*` local DNS overrides in `#dhcp`, read-only Wi-Fi site survey + `wifi.{bcn,dtim,iso,maxsta}` in `#wifi`, `sys.tz` timezone & `sys.sess` idle timeout in `#sys`, `fw.dmz`/`fw.hairpin`/`frule.*` in `#fw`, `flash` MTD partition summary in `#home`/`#fwup`, 90 s Confirm/Revert rollback banner for risky saves, and compact mobile header CSS. (+8 KiB total flash cost.)
- **Part 1 UI Audit Fixes & Polish (`0.47`–`0.48`):** dynamic Wi-Fi scan band filtering, Routed Aux `Edit` jump + field hints, 1-click device-only roaming toggle, simplified Dumb AP `#fw` view, `#wg` → `#vpn` fix, `#dns` AP Adblock enable fix, `conns_max` in `status()`, `#prof` static IP `moved()`, `#home` `AUX`/WDS labels, `#usteer` live local stats, `#cron` readable labels, `#startup` IoT/AP DNS/AP DHCP toggles, `#log` filter/copy/download, `#dev` quick WoL, `#wol` clean Edit column, `setup()` country selector, `Auto/Dark/Light` theme switcher, `a.btn` no-underline, and `uplinkBox()` deduplication.
- **Boot LED ownership, LuCI Interfaces & UI polish (`0.46`):**
  - Removed `k.lamp(0, 3)` from `core::main()` so the 5-LED progressive boot loading bar (`init.rs` → `core::lights()` at each boot milestone: `ports` → `br-lan` → `ready` → `wifi`) strictly owns all LEDs until boot finishes (holds 2 s, then hands off to `led.*`).
  - Added `dhcp.ap` (optional DHCP server in Dumb AP mode with double-DHCP warning; `dnsmasq_ap` uses `port=0` when DNS is off).
  - Exposed `wan_port` and `ifaces` in `status()` for LuCI-style interface cards (`lan`/`br-lan`, `wan`, `uplink`, `aux`, `wg0`) and included `WAN` in the 5-port strip.
  - UI fixes: Wi-Fi scan `progress.pbar.sig-bar` specificity overlap, plain-English uplink/upstream help, combined Dumb AP `#net` view (no tabs), 25%-step TX power presets with Advanced dBm checkbox (plus `values()` skipping disabled controls), and IP addresses in Upstream DNS dropdown labels.
- **WDS / `4addr` Extender & UI polish (`0.43`–`0.45`):**
  - Fixed overlapping nav dropdown bug (`onmouseenter` closes other `.open` menus, `closeMenus()` resets `aria-expanded`).
  - Split standalone `Wireless Repeater` (routed NAT) and **`WDS / 4addr Extender`** (true L2 wireless bridge) modes in Change Mode Wizard with upgraded SVG line diagrams (arrowheads, solid Ethernet vs animated dashed Wi-Fi, port/Wi-Fi icons).
  - True L2 WDS uses `uplink.wds` + `NL80211_ATTR_4ADDR = 83` (`radio::station_wds`) to bridge `uplink` directly into `br-lan` with `wpa_supplicant -b br-lan` (same LAN, no NAT, no double DHCP; skips `listen()` ARP check on `uplink` in WDS mode and sums `uplink` in AP `traffic_totals()`). Upstream OpenWrt AP must have `option wds '1'` on the target radio.
  - `uplink.wds` is intentionally omitted from `PROF_KEYS` so existing saved slots remain compatible (`profapply` checks key count).
- **Batch 1–3 UI / Boot polish (`0.40`–`0.42`):** `core.rs::devices()` checks `wlan0-iot` + inserts Wi-Fi-only stations without ARP + emits `iface`; 5-LED progressive boot loading bar (`init.rs` + `core.rs`: `power` → `wlan2g` → `wlan5g` → `lan` → `wan`, holds 2 s then hands off to normal/stealth LED mode); shared UI (`archer-router-ui`) adds **Advanced / Simple** toggle (defaults to Advanced, `localStorage`), static read-only OUI vendor hints, MAC + interface badges, animated inline SVG mode diagrams, **Change Mode Wizard** with templates & optional slot save, 1-click **OpenWrt uSteer Easy Setup** preset, tabbed **Interfaces** (`Bridge`/`WAN`/`LAN`/`Aux`/`SQM`), **Aux Port** visual strip + summary + NAS preset, **Docs** link, and sanitized **Copy setup prompt** button.
  - `src/userspace/a8/build.rs` watches `index.html`, `icon.svg`, `app.js`, and `app.css` explicitly.
  - HTTP-only `a8 web` (no `:443` listener — avoids single-core TLS stalls), `Keep-Alive: timeout=60`, hardened `AbortController` polling.
- **Operating Modes & Profiles:**
  - Dumb AP (bridges WAN+LAN into `br-lan`, optional `dns.ap` toggle for DNS-only + Adblock), WDS / `4addr` L2 Wireless Extender (`uplink.on=1`, `uplink.wds=1`), and Router / Wi-Fi Repeater.
  - 3 saved profile slots (`prof.0`–`prof.2`).
  - Optional detached routed aux port (`aux.*`, e.g. `lan2` with masquerade) and optional `br-lan` DNAT alias + hairpin.
  - Optional same-LAN 2.4 GHz IoT SSID (`iot.*`, plain WPA2-PSK CCMP, no 802.11r/k/v or PMF).
- **Roaming & `usteer` (`src/userspace/a8/src/usteer.rs`):**
  - 802.11r/k/v in `hostapd` (`CONFIG_IEEE80211R=y`, `CONFIG_WNM=y`, `ft_psk_generate_local=1`, `nas_identifier`, `rrm_neighbor_report=1`, `rrm_beacon_report=1`, `bss_transition=1`).
  - Native Rust `usteer` UDP peer client/announcer (`16720/udp`, `libubox` `blob_attr`/`blobmsg` TLV).
  - **`0.37` fixes:**
    - Tracks per-radio station disconnects and announces `STA_CONNECTED = 0` with real `STA_SEEN`, `STA_LAST_CONNECTED`, and 15 s `STA_TIMEOUT` (instead of silently dropping clients while leaving ghosts stuck as `connected: true` for 60 s on OpenWrt peers).
    - Counts only `connected == true` stations in `NODE_N_ASSOC`.
    - Encodes and decodes `APMSG_NODE_RRM_NR` (`id = 8`, `blobmsg` array of `[bssid, ssid, nr_hex]`) and syncs peer + cross-band 802.11k neighbor reports into `hostapd` via `SET_NEIGHBOR` / `REMOVE_NEIGHBOR`.
- **DNS, Adblock, TLS & Clock:**
  - DoT upstream resolver (`SecureTrust_CA` included for cross-signed Cloudflare `1.1.1.1:853`).
  - TLS hostname check enforced (`tls_shim.c` + `conf.rs` `provable()`/`servers()`).
  - Daily blocklist updater (`ADBLOCK_PRESETS` uses verified `cdn.jsdelivr.net` wildcard URLs for HaGeZi Light & Multi Normal; `raw.githubusercontent.com` returned `404`).
  - Non-blocking cached 300 ms UDP `resolve_a()` for SNTP (fixed ~78 s periodic UI stalls).
  - Two-server SNTP vote + daily and pre-reboot `time.last` persistence even without NTP sync.
- **System Features:** LED control (normal `link=1` and inverted `led.act_inv` `link=0` kernel `netdev` `activity` blink-on-traffic mode for Wi-Fi/LAN/WAN), non-blocking `nl80211` `wifiscan` API (`POST /api/wifiscan`, supports `wpa_supplicant` `SCAN` in repeater mode), ZRam status/config, mini-cron, Wake on LAN, DDNS (URL passed via unlinked `0600` stdin file), process list, service toggles, static DHCP leases, per-port link speed/duplex, CPU/RX-TX 10-minute sparklines.
- **Tests & Upstream Tracking:**
  - Rust unit tests run via `src/userspace/rk ./test-host.sh` (all passing).
  - `src/userspace/test/hub.sh` + `docker/Dockerfile.hub` added for management tunnel hub firewall testing.
  - Latest source-only GitHub release tag prior to `0.37`: `v0.35-c64-dfs-full` (no `.bin` attached per licensing).

## Key Files

| Area | File(s) |
|---|---|
| Core daemon, ticks, HTTP API, `tick_usteer` | `src/userspace/a8/src/core.rs` |
| Config schema, validation, TLS hostname check | `src/userspace/a8/src/conf.rs` |
| Native `usteer` UDP TLV + `rrm_nr` + STA tracking | `src/userspace/a8/src/usteer.rs` |
| `hostapd`, `dnsmasq`, `dropbear`, `wan`, hex helpers | `src/userspace/a8/src/svc.rs` |
| HTTP server & upload drain | `src/userspace/a8/src/web.rs` |
| TLS C shim & CA roots | `src/userspace/a8/c/tls_shim.c`, `src/userspace/mkroots.py` |
| DNS proxy & Adblock parser | `src/userspace/a8/src/dns.rs` |
| Web UI embedding | `src/userspace/a8/build.rs`, `src/userspace/www/` (submodule) |
| Kernel patches | `src/kernel/patches/0063-*.patch`, `0064-*.patch`, `0065-*.patch` |

## Known Issues & Follow-Ups

1. **Active `BSS_TM_REQ` steering:** `usteer.rs` currently shares station state and 802.11k `rrm_nr` neighbor reports, leaving active client steering to OpenWrt peers and clients themselves.
2. **One client flapping in home environment:** one Wi-Fi device repeatedly hit inactivity/local-deauth on both C64 and OpenWrt APs every ~16–25 s (likely client power-save/roaming behavior; verify after `0.37` `usteer` fixes settle).
3. **Linux `6.12.123` upstream bump (`001d9f3`):** intentionally skipped for now; C64 runs stably on `6.12.113`.
4. **ZRam save toast wording in `archer-router-ui` (`c880c81`):** says `"ZRam settings saved and applied."` even though C64 saves ZRam prefs for reference / future boot scripts (keep coordinated with `archer-ax10-linux` before changing).
5. **Fresh-clone `git am` header on patch `0063`:** `0063-mtd-spi-nor-eon-add-SECT_4K-for-en25qh32.patch` is a plain diff without `From:`/`Subject:` headers; `git apply` works, while `setup.sh`'s `git am` prefers mbox headers.
6. **Saving `uplink.wds` in profile slots:** `uplink.wds` is omitted from `PROF_KEYS` to preserve compatibility with existing saved slots; saving a WDS mode to a slot sets `sys.mode=ap` and `uplink.on=1` without changing `uplink.wds`.
7. **Live WDS field test pending:** `0.45-c64-dfs-full` was verified in Dumb AP mode; switching to WDS requires enabling `option wds '1'` on the matching radio of the upstream OpenWrt AP first.
*(Note: earlier `lan1` `Link is Down` events in `dmesg` were from a Mac sleeping/unplugging via a Thunderbolt 4 dock during testing — further testing without the TB4 dock is needed to completely rule out any link/hardware issue.)*

## Recommended Next Steps

- Monitor `ubus call usteer get_clients` and `remote_info` on peer OpenWrt APs to confirm `0.37` clears disconnected clients promptly and propagates `rrm_nr` cleanly.
- Optionally add mbox headers to patch `0063` so `./setup.sh` works completely hands-off on a fresh clone.
- Check `upstream/main` (`archer-a8-linux`) periodically for new MT7626 or security fixes beyond `705e683`.
