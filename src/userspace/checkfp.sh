#!/bin/bash
# SPDX-License-Identifier: GPL-2.0-or-later
# checkfp.sh DIR [ORIGINALS]: fails if a packed program could use a floating-point unit. The MT7626 has none
# (docs/kernel.md, section 0): one VFP or NEON instruction kills the program.
# Packed files are stripped, and without the $a/$t/$d marks a disassembler takes data and Thumb code for ARM code
# and reports nonsense. So for each file:
#  1. the packed file has no FP or SIMD attribute;
#  2. its linked original (build/userspace/unstripped, same name) has byte-identical code sections;
#  3. the original, which still has the marks, has no VFP/NEON instruction (coprocessors 10 and 11 in every form).
P=arm-linux-gnueabi; U=${2:-/w/build/userspace/unstripped}; bad=0; n=0; T=$(mktemp -d); trap 'rm -rf $T' EXIT
fail(){ bad=1; echo "FPU CHECK FAILED: $*"; }
while IFS= read -r -d '' f; do
	[ "$(head -c4 "$f" | od -An -tx1 | tr -d ' \n')" = 7f454c46 ] || continue
	n=$((n+1)); r=${f#"$1"/}; b=$(basename "$f"); case $b in dropbear) b=dropbearmulti;; esac; o=$U/$b
	a=$($P-readelf -A "$f" | grep -E 'Tag_(FP_arch|Advanced_SIMD_arch|ABI_VFP_args|MVE_arch|FP_HP_extension|ABI_HardFP_use)' | tr -s ' \n' ' ')
	[ -z "$a" ] || fail "$r: attributes: $a"
	[ -f "$o" ] || { fail "$r: no original in $U"; continue; }
	s=$($P-readelf -SW "$f" | sed -n 's/^ *\[ *[0-9]*\] //p' | awk '$7 ~ /X/ {print $1}')
	[ -n "$s" ] || fail "$r: no code section found"
	for x in $s; do for w in f o; do $P-objcopy -O binary --only-section=$x "${!w}" $T/$w; done
		[ -s $T/f ] && cmp -s $T/f $T/o || fail "$r: section $x differs from the original"; done
	$P-nm -a --special-syms "$o" | grep -qE ' \$[ta]' || fail "$r: the original has no code marks"
	i=$($P-objdump -d "$o" | awk -F'\t' '/^[0-9a-f]+ </{fn=$1; sub(/^[0-9a-f]+ /,"",fn)}
		$3 ~ /^v[a-z]/ || $3 ~ /^(f(ld|st)m|fmrx|fmxr|flds|fldd|fsts|fstd)/ || ($3 ~ /^(cdp|mcr|mrc|mcrr|mrrc|ldc|stc)/ && $4 ~ /^(p|cp)?1[01],/) || /<UNDEFINED>/ {c++; if (c<6) s=s" "fn$3}
		$3 != "" && $3 !~ /^\./ {t++} END{print t+0, c+0, s}')
	read -r total hits where <<< "$i"
	[ "$total" -gt 100 ] || fail "$r: only $total instructions seen"
	[ "$hits" = 0 ] || fail "$r: $hits instructions: $where"
	[ -n "$V" ] && echo "  $r: $total instructions, $hits for an FPU"
done < <(find "$1" -type f -print0 | sort -z)
[ $n -gt 0 ] || fail "no ELF file in $1"
echo "FPU check: $n programs and libraries, $([ $bad = 0 ] && echo clean || echo FAILED)"; exit $bad
