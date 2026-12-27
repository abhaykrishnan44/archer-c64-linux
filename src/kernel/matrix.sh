#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-only
# Size table: build a base once, then the base with one change at a time.
#   sh /w/src/kernel/matrix.sh OBJNAME LISTFILE fragment...
# LISTFILE lines: label | CONFIG_X=y CONFIG_Y=n ...      (one object dir, so changes are incremental)
W=${W:-/w}; O=$1; L=$2; shift 2
T=$W/build/out/kernel/table-$O.txt; : > "$T"
while IFS='|' read -r label extra; do
  [ -n "$label" ] || continue
  if EXTRA="$extra" sh $W/src/kernel/build.sh "$O" "$@" > "$W/build/out/kernel/$O.log" 2>&1; then
    awk -v l="$label" '/^zImage/{z=$2}/^Image/{i=$2} /vmlinux/{print z"|"i"|"$1+$2+$3"|"l}' "$W/build/out/kernel/$O/sizes.txt" >> "$T"
    grep ^LOST "$W/build/out/kernel/$O/lost.txt" | grep -v DEBUG_KERNEL | sed "s/^/#   /" >> "$T"
  else echo "FAILED|||$label" >> "$T"; cp "$W/build/out/kernel/$O.log" "$W/build/out/kernel/$O.failed.log"; fi
done < "$L"
cat "$T"
