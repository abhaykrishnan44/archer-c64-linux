#!/bin/bash
# SPDX-License-Identifier: GPL-2.0-or-later
# Test images. Run: ./rk ./test/mkimages.sh   (makes a TEST key and a TEST certificate authority under build/)
set -e
S=/w/src/userspace; B=/w/build/userspace; K=$B/testkeys; L=/w/build/userspace/lab; mkdir -p $K $L; cd $K
[ -f up.pem ] || python3 -I $S/sign.py newkey up.pem > up.pub
[ -f other.pem ] || python3 -I $S/sign.py newkey other.pem > other.pub
if [ ! -f ca.pem ]; then for c in ca badca; do openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -days 7000 -keyout $c.key -out $c.pem -subj "/CN=$c" -addext basicConstraints=critical,CA:TRUE 2>/dev/null; done
  mk(){ openssl req -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout $1.key -out t.csr -subj "/CN=$2" 2>/dev/null; openssl x509 -req -in t.csr -CA $3.pem -CAkey $3.key -days 7000 -out $1.pem -extfile <(echo "subjectAltName=DNS:$2") 2>/dev/null; }
  mk good dns.quad9.net ca; mk evil dns.quad9.net badca; mk wrongname example.org ca; mk list lists.example ca; fi
# same program as the real one, but with the test key and one extra root certificate
sed 's#python3 -I $S/mkroots.py $L/roots.bin#python3 -I $S/mkroots.py $L/roots.bin; python3 -c "import subprocess,struct;d=subprocess.check_output([\\"openssl\\",\\"x509\\",\\"-in\\",\\"'$K'/ca.pem\\",\\"-outform\\",\\"DER\\"]);open(\\"$L/roots.bin\\",\\"ab\\").write(struct.pack(\\">H\\",len(d))+d)"#; s#$B/keys/update.pub#'$K'/up.pub#g; s#release/a8 a8$#release/a8 a8-test#; s#local L=$B/obj-a8#local L=$B/obj-a8test#' $S/build.sh > $B/build-test.sh
[ -n "$SKIPA8" ] || { A8_VERSION=0.1-test bash $B/build-test.sh a8; }
rm -rf $B/rootfs-test; cp -a $B/rootfs $B/rootfs-test; cp $B/out/a8-test $B/rootfs-test/sbin/a8
sq(){ rm -f $2; mksquashfs $1 $2 -comp xz -Xbcj arm,armthumb -b ${BS:-64K} -no-xattrs -all-root -noappend -no-progress -quiet "${@:3}" >/dev/null; }
# the same FPU check for the test variant and the test programs: links give the originals their packed names
rm -rf $B/unstripped-test; mkdir $B/unstripped-test; (cd $B/unstripped-test; ln -s ../unstripped/* .; ln -sf ../unstripped/a8-test a8; bash $S/checkfp.sh $B/rootfs-test $PWD
  ln -sf ../unstripped/busybox-test busybox; ln -s ../unstripped/wg-test wg; ln -s ../unstripped/wpa_supplicant-test wpas; ln -s ../unstripped/wpa_cli-test wpacli)
sq $B/rootfs-test $L/root1.sq -p 'dev/console c 600 0 0 5 1' -p 'dev/null c 666 0 0 1 3'
rm -rf $B/r2; cp -a $B/rootfs-test $B/r2; echo "second version" > $B/r2/etc/v2; sq $B/r2 $L/root2.sq -p 'dev/console c 600 0 0 5 1' -p 'dev/null c 666 0 0 1 3'; rm -rf $B/r2
for n in 1 2; do python3 /w/src/boot/tools/a8img.py build --stub /w/build/boot/stub.bin --kernel /w/build/out/kernel/rel/zImage --dtb /w/build/out/kernel/rel/mt7626-tplink-archer-a8-v1.dtb --rootfs $L/root$n.sq -o $L/fw$n.bin; done
python3 -I $S/sign.py sign up.pem 0.2-test $L/fw2.bin $L/fw2-signed.bin; python3 -I $S/sign.py sign other.pem 0.2-evil $L/fw2.bin $L/fw2-otherkey.bin
# extra disk with test programs for the router machine
rm -rf $B/tt; mkdir $B/tt; cp $B/out/busybox-test $B/tt/busybox; cp $B/out/wg-test $B/tt/wg; cp $B/out/wpa_supplicant-test $B/tt/wpas; cp $B/out/wpa_cli-test $B/tt/wpacli; bash $S/checkfp.sh $B/tt $B/unstripped-test
$B/bin/mcc -march=armv7-a -mthumb -mfloat-abi=soft -static -s $S/test/fpu.c -o $B/tt/fpu		# on purpose after the check
sq $B/tt $L/tools.sq
