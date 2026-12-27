#!/bin/bash
# SPDX-License-Identifier: GPL-2.0-or-later
# checkfp.sh must catch: FP attributes; FP code without attributes; a packed file that is not the checked original.
S=/w/src/userspace; B=/w/build/userspace; T=$(mktemp -d); trap 'rm -rf $T' EXIT; ok=0
t(){ n="$1"; want="$2"; out=$(bash $S/checkfp.sh $T/r $T/u); rc=$?; if { [ "$want" = 0 ] && [ $rc = 0 ]; } || { [ "$want" != 0 ] && [ $rc != 0 ] && grep -q "$want" <<<"$out"; }; then ok=$((ok+1)); echo "ok   $n"; else echo "FAIL $n: rc=$rc $out"; fi; }
new(){ rm -rf $T/r $T/u; mkdir $T/r $T/u; cp $B/unstripped/pppd $T/u/; cp $B/out/pppd $T/r/; }
new; t "clean program passes" 0
new; rm $T/u/pppd; t "missing original" "no original"
new; cp $T/r/pppd $T/u/pppd; t "original without code marks" "no code marks"
new; python3 - $T/r/pppd <<'P'
import sys; p=sys.argv[1]; b=bytearray(open(p,'rb').read()); b[0x9000]^=1; open(p,'wb').write(b)
P
t "one changed byte in the packed code" "differs"
F="-march=armv7-a -mthumb -mfloat-abi=softfp -mfpu=neon-vfpv4 -O2 -static"; body='volatile float a; int main(){a=a*2;return 0;}'
new; echo "$body" > $T/a.c; $B/bin/mcc $F $T/a.c -o $T/u/a; arm-linux-gnueabi-strip $T/u/a -o $T/r/a; t "compiler-made FP code: attribute" "Tag_FP_arch"
# hidden: raw instruction words, no attribute at all
for w in ".arm; .inst 0xecac8b10; .thumb|vstmia d8-d15 (as in musl's setjmp)" ".inst.w 0xef200840|NEON vadd, Thumb" ".arm; .inst 0xee300a00; .thumb|VFP vadd, ARM" ".arm; .inst 0xeef10a10; .thumb|read of the FP status register"; do
	new; echo "int main(){return 0;} __attribute__((naked)) void h(void){__asm__(\"${w%%|*}\");} void *volatile p = h;" > $T/a.c; $B/bin/mcc -march=armv7-a -mthumb -mfloat-abi=soft -static $T/a.c -o $T/u/a; arm-linux-gnueabi-strip $T/u/a -o $T/r/a; t "hidden: ${w#*|}" "instructions: .*<h>"; done
echo "$ok of 9 passed"; [ $ok = 9 ]
