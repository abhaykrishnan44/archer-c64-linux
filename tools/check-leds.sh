#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-or-later
# Interactive LED mapping checker for TP-Link Archer C64 / A8 (run over SSH on the router).
# Temporarily takes over each /sys/class/leds/* device, blinks it, then restores original state.
# Usage:
#   sh check-leds.sh          # interactive (Enter after noting each LED)
#   sh check-leds.sh --auto   # blinks each LED for 4 seconds automatically

set -eu

LED_DIR="/sys/class/leds"
AUTO=0
[ "${1:-}" = "--auto" ] && AUTO=1

if [ ! -d "$LED_DIR" ]; then
  echo "error: no LEDs found in $LED_DIR" >&2
  exit 1
fi

TMP_STATE="/tmp/led-state.$$"
: > "$TMP_STATE"

restore() {
  echo ""
  echo "Restoring original LED states..."
  if [ -f "$TMP_STATE" ]; then
    while IFS='|' read -r name trig bright; do
      d="$LED_DIR/$name"
      [ -d "$d" ] || continue
      [ -n "$trig" ] && printf '%s' "$trig" > "$d/trigger" 2>/dev/null || true
      [ -n "$bright" ] && printf '%s' "$bright" > "$d/brightness" 2>/dev/null || true
    done < "$TMP_STATE"
    rm -f "$TMP_STATE"
  fi
  echo "Done."
}
trap restore EXIT INT TERM

# Save current trigger & brightness and turn all LEDs off first
echo "Found LEDs in $LED_DIR:"
for d in "$LED_DIR"/*; do
  [ -d "$d" ] || continue
  name="${d##*/}"
  trig="none"
  if [ -r "$d/trigger" ]; then
    raw="$(cat "$d/trigger" 2>/dev/null || echo "")"
    for tok in $raw; do
      case "$tok" in
        \[*\]) trig="${tok#\[}"; trig="${trig%\]}"; break ;;
      esac
    done
  fi
  bright="$(cat "$d/brightness" 2>/dev/null || echo 0)"
  printf '%s|%s|%s\n' "$name" "$trig" "$bright" >> "$TMP_STATE"
  echo "  - $name (was trigger=$trig, brightness=$bright)"
  echo none > "$d/trigger" 2>/dev/null || true
  echo 0 > "$d/brightness" 2>/dev/null || true
done

echo ""
echo "All LEDs turned OFF. Testing each LED one by one..."
RESULTS=""
for d in "$LED_DIR"/*; do
  [ -d "$d" ] || continue
  name="${d##*/}"
  echo ""
  echo ">>> NOW BLINKING: $name"
  echo timer > "$d/trigger" 2>/dev/null || true
  echo 250 > "$d/delay_on" 2>/dev/null || true
  echo 250 > "$d/delay_off" 2>/dev/null || true
  if [ "$AUTO" = 1 ]; then
    sleep 4
    ans="auto"
  else
    printf "Which physical LED (label & color) is blinking? (or 'none'): "
    read -r ans || ans="skipped"
  fi
  echo none > "$d/trigger" 2>/dev/null || true
  echo 0 > "$d/brightness" 2>/dev/null || true
  RESULTS="${RESULTS}  ${name} => ${ans}
"
done

echo ""
echo "=== Summary (paste this back to update DTS / System LED UI) ==="
printf '%s' "$RESULTS"
