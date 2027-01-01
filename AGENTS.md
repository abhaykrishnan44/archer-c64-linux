# AGENTS.md — Contributor & AI Agent Guide

Repository: **`archer-c64-LuCI-style-linux`** (`https://github.com/abhaykrishnan44/archer-c64-linux`), default branch **`c64`**.
Upstream: `pueblointernetpublishingllc/archer-a8-linux` (last merged base: `705e683`, Linux `6.12.113`).

## Non-Negotiable Rules

1. **No proprietary blobs or compiled Wi-Fi images in git or public releases.**
   - Never commit, push, or attach `stock/`, `backup-private/`, `mt7626_*.bin`, or compiled `build/out/a8-router-*.bin` images. The repo is **PUBLIC**.
2. **Never commit secrets or personal data.**
   - Keep SSIDs, passwords, SSH keys, WireGuard keys, real backups, and personal IP/MAC notes out of git, docs, and screenshots.
3. **Never overwrite previous firmware outputs.**
   - Always bump `--version` (e.g. `0.38-c64-dfs`) when running `./build-custom.sh`.
4. **Never drop kernel patch `0063`.**
   - `src/kernel/patches/0063-mtd-spi-nor-eon-add-SECT_4K-for-en25qh32.patch` makes the Archer C64 v1.0's 4 MiB EON `en25qh32` flash writable. Renumber upstream patches after `0063` (e.g. upstream `0063`/`0064` are `0064`/`0065` here).
5. **No floating-point instructions (MT7626 has no FPU).**
   - Always keep `FPU check: ... clean` passing during builds.
6. **Stay compatible with the shared UI submodule.**
   - `src/userspace/www/` is a git submodule pointing to `https://github.com/abhaykrishnan44/archer-router-ui` (shared with `archer-ax10-linux`). Do not break AX10 compatibility when editing the UI; check `node --check src/userspace/www/app.js`.
7. **Do not modify other production APs/routers** during diagnostics or tests.

## Repo Layout

- `build-custom.sh` — feature-toggle builder (`--sqm`, `--wireguard`, `--pppoe`, `--zram`, `--crashlog`, `--ssh`, `--roaming`, `--slim`, `--version`, `--force-kernel`, `--force-userspace`, `--dry-run`).
- `src/kernel/patches/` — 65 patches for Linux `6.12.113` (`0063` C64 flash fix, `0064`–`0065` MT7626 sleeping-station Wi-Fi fixes).
- `src/userspace/a8/` — single Rust binary `a8` (PID 1 init, config store, firewall/nftables, DoT + adblock DNS, SNTP, WireGuard, DDNS, mini-cron, WoL, native `usteer` UDP peer sync, HTTP-only web UI server).
- `src/userspace/www/` — git submodule (`archer-router-ui`), embedded into `a8` (`index.html`, `icon.svg`, gzipped `app.js` & `app.css`).
- `C64.md` — C64-specific setup, features, and flashing instructions.
- `HANDOFF.md` — current runtime state, recent changes, known issues, and next steps.

## Common Commands

```bash
# Clone with UI submodule
git clone --recurse-submodules -b c64 https://github.com/abhaykrishnan44/archer-c64-linux.git

# Update submodule on existing clone
git submodule update --init --recursive

# JS syntax check
node --check src/userspace/www/app.js

# Rust unit tests (Apple Silicon ARM64 container)
cd src/userspace && A8_IMAGE=a8-build-arm64 DOCKER_DEFAULT_PLATFORM=linux/arm64 ./rk ./test-host.sh

# Build firmware (always bump --version)
./build-custom.sh --version 0.38-c64-dfs
# Add --force-kernel after adding/changing kernel patches

# Flash over SSH (router drops connection while rebooting)
SZ=$(stat -f%z build/out/a8-router-0.38-c64-dfs-full.bin)   # macOS; use stat -c%s on Linux
ssh root@<ROUTER_IP> "a8 update $SZ unsigned" < build/out/a8-router-0.38-c64-dfs-full.bin
```

## Live Router Caveats (BusyBox)

- BusyBox on the C64 omits `sleep`, `awk`, `tr`, `which`, `time`, `basename`, `sed`, and `head -c`.
- `scp` requires `-O` (or pipe via `ssh root@<IP> "cat > /tmp/file"`).
- `a8 status`, `a8 log`, and `a8 devices` work directly over SSH; avoid printing `a8 profiles` raw because saved slots can include Wi-Fi passphrases.

## Upstream Sync Workflow

1. `git fetch upstream`
2. Inspect `git log --oneline <last-base>..upstream/main`.
3. Cherry-pick/port security, kernel, and stability fixes cleanly; renumber any new kernel patches past our highest patch (`0065+`).
4. Rebuild with `--force-kernel` if kernel patches changed, run unit tests, test on real hardware, and update `HANDOFF.md` + `docs/kernel.md` + `docs/wifi.md`.
