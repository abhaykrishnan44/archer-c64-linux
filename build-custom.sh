#!/bin/bash
# SPDX-License-Identifier: GPL-2.0-or-later
# Feature-selectable, cached, non-overwriting firmware builder for Archer C64 / A8.
# Does not run a build when --dry-run is passed.
set -euo pipefail
cd "$(dirname "$0")"

VERSION="${A8_VERSION:-0.4-c64-dfs}"
SQM=1
WG=1
PPPOE=1
ZRAM=1
CRASHLOG=1
SSH=1
ROAM=1
IPV6=""
DRY_RUN=0
OVERWRITE=0
FORCE_KERNEL=0
FORCE_US=0

usage() {
  cat <<'EOF'
Usage: ./build-custom.sh [options]

Feature toggles (1=keep, 0=remove):
  --sqm 0|1          CAKE traffic shaping / IFB (default: 1)
  --wireguard 0|1    WireGuard VPN & remote mgmt tunnel (default: 1)
  --pppoe 0|1        PPPoE kernel + pppd + pppoe.so (default: 1)
  --zram 0|1         Compressed RAM swap (default: 1)
  --crashlog 0|1     Keep 112 KiB crash console log in RAM (default: 1)
  --ssh 0|1          Dropbear SSH server (default: 1)
  --roaming 0|1      802.11r/k/v in hostapd + native usteer UDP sync (default: 1)
  --ipv6 0|1         IPv6 / odhcp6c (auto-detected from current branch)

Presets & output:
  --slim             Sets --sqm 0 --wireguard 0 --pppoe 0
  --version TAG      Base version string (default: 0.4-c64-dfs)
  --overwrite        Allow overwriting an existing output file (default: off)
  --force-kernel     Rebuild kernel even if cached fragment signature matches
  --force-userspace  Rebuild a8 + rootfs even if cached feature signature matches
  --dry-run          Print resolved config, cache status, and output path only
  -h, --help         Show this help
EOF
}

want_bool() {
  case "$2" in
    0|1) ;;
    *) echo "error: $1 expects 0 or 1 (got '$2')" >&2; exit 2 ;;
  esac
}

while [ $# -gt 0 ]; do
  case "$1" in
    --sqm)       want_bool "$1" "${2:-}"; SQM="$2"; shift 2 ;;
    --wireguard) want_bool "$1" "${2:-}"; WG="$2"; shift 2 ;;
    --pppoe)     want_bool "$1" "${2:-}"; PPPOE="$2"; shift 2 ;;
    --zram)      want_bool "$1" "${2:-}"; ZRAM="$2"; shift 2 ;;
    --crashlog)  want_bool "$1" "${2:-}"; CRASHLOG="$2"; shift 2 ;;
    --ssh)       want_bool "$1" "${2:-}"; SSH="$2"; shift 2 ;;
    --roaming)   want_bool "$1" "${2:-}"; ROAM="$2"; shift 2 ;;
    --ipv6)      want_bool "$1" "${2:-}"; IPV6="$2"; shift 2 ;;
    --slim)      SQM=0; WG=0; PPPOE=0; shift ;;
    --version)   VERSION="${2:?missing value for --version}"; shift 2 ;;
    --overwrite) OVERWRITE=1; shift ;;
    --force-kernel) FORCE_KERNEL=1; shift ;;
    --force-userspace) FORCE_US=1; shift ;;
    --dry-run)   DRY_RUN=1; shift ;;
    -h|--help)   usage; exit 0 ;;
    *) echo "error: unknown option '$1'" >&2; usage >&2; exit 2 ;;
  esac
done

# Auto-detect IPv6 capability from kernel net.config
NET_CFG_IPV6=0
if grep -q '^CONFIG_IPV6=y' src/kernel/config/net.config 2>/dev/null; then
  NET_CFG_IPV6=1
fi
if [ -z "$IPV6" ]; then
  IPV6="$NET_CFG_IPV6"
fi
if [ "$IPV6" = 0 ] && [ "$NET_CFG_IPV6" = 1 ]; then
  echo "error: current branch has CONFIG_IPV6=y in src/kernel/config/net.config." >&2
  echo "       Switch to the 'c64-no-ipv6' branch for a full IPv4-only build." >&2
  exit 1
fi
if [ "$IPV6" = 1 ] && [ "$NET_CFG_IPV6" = 0 ]; then
  echo "error: current branch is IPv4-only (CONFIG_IPV6 is disabled)." >&2
  echo "       Switch to the 'c64' branch for IPv6 support." >&2
  exit 1
fi

# Resolve kernel fragment list
FRAGS="base net"
[ "$PPPOE" = 1 ]    && FRAGS="$FRAGS pppoe"
[ "$WG" = 1 ]       && FRAGS="$FRAGS wireguard"
[ "$SQM" = 1 ]      && FRAGS="$FRAGS sqm"
FRAGS="$FRAGS wifi"
[ "$ZRAM" = 1 ]     && FRAGS="$FRAGS zram"
[ "$CRASHLOG" = 1 ] && FRAGS="$FRAGS crashlog"
FRAGS="$FRAGS speed"

# Build profile suffix so outputs never collide
TAGS=()
[ "$SQM" = 0 ]      && TAGS+=(nosqm)
[ "$WG" = 0 ]       && TAGS+=(nowg)
[ "$PPPOE" = 0 ]    && TAGS+=(nopppoe)
[ "$ZRAM" = 0 ]     && TAGS+=(nozram)
[ "$CRASHLOG" = 0 ] && TAGS+=(noclog)
[ "$SSH" = 0 ]      && TAGS+=(nossh)
[ "$ROAM" = 0 ]     && TAGS+=(noroam)
[ "$IPV6" = 0 ]     && TAGS+=(noipv6)
if [ "${#TAGS[@]}" -gt 0 ]; then
  PROFILE="$(IFS=-; echo "${TAGS[*]}")"
  FULL_VER="${VERSION}-${PROFILE}"
else
  PROFILE="full"
  FULL_VER="${VERSION}-full"
fi
OUT="build/out/a8-router-${FULL_VER}.bin"

# Platform defaults (native ARM64 Mac vs x86_64)
if [ "$(uname -m)" = "arm64" ] && [ -z "${A8_IMAGE:-}" ]; then
  export DOCKER_DEFAULT_PLATFORM="${DOCKER_DEFAULT_PLATFORM:-linux/arm64}"
  export A8_IMAGE="a8-build-arm64"
  export CPUS="${CPUS:-8}"
  export MEM="${MEM:-4g}"
  K_J="${K_J:-8}"
  US_J="${US_J:--j8}"
else
  K_J="${K_J:-${J:-4}}"
  US_J="${US_J:--j${K_J#-j}}"
fi

export A8_VERSION="$FULL_VER"
export A8_WITH_SQM="$SQM"
export A8_WITH_WG="$WG"
export A8_WITH_PPPOE="$PPPOE"
export A8_WITH_SSH="$SSH"
export A8_WITH_ROAMING="$ROAM"
export A8_WITH_IPV6="$IPV6"
export KERNEL_FRAGS="$FRAGS"
export OVERWRITE

# Cache signatures
K_CACHE="build/out/kernel/rel/.frags"
US_CACHE="build/userspace/out/.feats"
FEAT_SIG="ver=$FULL_VER sqm=$SQM wg=$WG pppoe=$PPPOE ssh=$SSH roam=$ROAM ipv6=$IPV6"

NEED_KERNEL=1
if [ "$FORCE_KERNEL" = 0 ] && [ -f build/out/kernel/rel/zImage ] && [ -f "$K_CACHE" ] && [ "$(cat "$K_CACHE")" = "$FRAGS" ]; then
  NEED_KERNEL=0
fi
NEED_US=1
if [ "$FORCE_US" = 0 ] && [ -f build/userspace/out/root.squashfs ] && [ -f "$US_CACHE" ] && [ "$(cat "$US_CACHE")" = "$FEAT_SIG" ]; then
  NEED_US=0
fi

# Check overwrite guard early
if [ -e "$OUT" ] && [ "$OVERWRITE" != 1 ]; then
  echo "error: refusing to overwrite existing $OUT (bump --version or pass --overwrite)" >&2
  exit 1
fi

echo "=== Custom build plan ==="
echo "Branch:     $(git rev-parse --abbrev-ref HEAD)"
echo "Version:    $FULL_VER (profile: $PROFILE)"
echo "Output:     $OUT (+ .sha256)"
echo "Kernel:     $FRAGS (rebuild: $([ "$NEED_KERNEL" = 1 ] && echo yes || echo cached))"
echo "Userspace:  sqm=$SQM wg=$WG pppoe=$PPPOE zram=$ZRAM crashlog=$CRASHLOG ssh=$SSH roam=$ROAM ipv6=$IPV6 (rebuild: $([ "$NEED_US" = 1 ] && echo yes || echo cached))"
echo "Docker:     image=${A8_IMAGE:-a8-build} cpus=${CPUS:-default} mem=${MEM:-default} k_j=$K_J us_j=$US_J"

if [ "$DRY_RUN" = 1 ]; then
  echo "(dry run — nothing built)"
  exit 0
fi

# Kernel
if [ "$NEED_KERNEL" = 1 ]; then
  J="$K_J" ./build.sh kernel
  mkdir -p "$(dirname "$K_CACHE")"
  printf '%s\n' "$FRAGS" > "$K_CACHE"
else
  echo "=== kernel (cached)"
fi

# Boot stub (only if missing)
if [ ! -f build/boot/stub.bin ]; then
  J="$US_J" ./build.sh stub
fi

# Userspace (force a8 + rootfs when features changed; full build if base binaries missing)
if [ "$NEED_US" = 1 ]; then
  BASE_NEEDED="busybox dnsmasq hostapd wpa_supplicant"
  [ "$SSH" = 1 ] && BASE_NEEDED="$BASE_NEEDED dropbearmulti"
  [ "$PPPOE" = 1 ] && BASE_NEEDED="$BASE_NEEDED pppd"
  [ "$IPV6" = 1 ] && BASE_NEEDED="$BASE_NEEDED odhcp6c"
  STAGES="a8 rootfs"
  if [ "$ROAM" != "$(cat build/userspace/out/.roam 2>/dev/null || echo "")" ]; then
    STAGES="hostapd $STAGES"
  fi
  for b in $BASE_NEEDED; do
    if [ ! -f "build/userspace/out/$b" ]; then
      STAGES=""
      break
    fi
  done
  (cd src/userspace && J="$US_J" ./rk ./build.sh $STAGES)
  mkdir -p "$(dirname "$US_CACHE")"
  printf '%s\n' "$ROAM" > build/userspace/out/.roam
  printf '%s\n' "$FEAT_SIG" > "$US_CACHE"
else
  echo "=== userspace (cached)"
fi

# Pack
./build.sh pack
echo "=== Done: $OUT"
cat "${OUT}.sha256"
