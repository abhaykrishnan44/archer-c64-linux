#!/bin/bash
# SPDX-License-Identifier: GPL-2.0-or-later
# Archer A8 userspace build. Runs inside the a8-build container: ./dk ./build.sh [stage...]
# Stages: src headers musl wolfssl busybox dnsmasq dropbear hostapd supplicant ppp odhcp6c a8 rootfs
set -euo pipefail
S=/w/src/userspace; B=/w/build/userspace; DL=$B/dl; SRC=$B/src; O=$B/out; SR=$B/sysroot
HOST=arm-linux-gnueabi; J="${J:--j3}"
export SOURCE_DATE_EPOCH=1798070400		# 2026-12-24, reproducible
ARCHF="-march=armv7-a -mtune=cortex-a7 -mthumb -mfloat-abi=soft"
OPT="$ARCHF -Os -pipe -ffunction-sections -fdata-sections -fno-unwind-tables -fno-asynchronous-unwind-tables -fno-ident -fmerge-all-constants"
HARD="-fPIE -fstack-protector-strong -Wformat -Werror=format-security"
LDF="-pie -Wl,--gc-sections -Wl,-z,relro,-z,now,-z,noexecstack -Wl,--hash-style=gnu -Wl,--as-needed"
CC="$B/bin/mcc"
U=$B/unstripped; mkdir -p $U
log(){ echo "=== $*"; }
fin(){ # linked-file name [strip options]: the stripped file goes to out/, the original is kept for checkfp.sh
	cp "$1" $U/$2; $HOST-strip ${3:-} "$1" -o $O/$2; ls -l $O/$2
}
unpack(){ # tarball-prefix dir
	[ -d "$SRC/$2" ] || { mkdir -p "$SRC/tmp.$2"; tar xf $DL/$1* -C "$SRC/tmp.$2" --strip-components=1
	  for p in $S/patches/$3/*.patch; do [ -f "$p" ] && { echo "patch $p"; patch -s -p1 -d "$SRC/tmp.$2" < "$p"; }; done
	  mv "$SRC/tmp.$2" "$SRC/$2"; }
}
st_src(){
	mkdir -p $SRC $O $SR $B/bin
	(cd $DL && awk '{print $1"  "$2}' $S/sources.sha256 | sha256sum -c --quiet)
	unpack musl-1 musl musl; unpack busybox-1 busybox busybox; unpack dnsmasq-2 dnsmasq dnsmasq
	unpack dropbear-2 dropbear dropbear; unpack hostapd-2 hostapd hostapd; unpack ppp-2 ppp ppp
	unpack wolfssl-5 wolfssl wolfssl; unpack monocypher-4 monocypher monocypher
	unpack odhcp6c- odhcp6c odhcp6c; unpack libnl-tiny- libnl-tiny libnl-tiny
	unpack wpa_supplicant-2 wpa_supplicant wpa_supplicant
}
st_headers(){ make -s -C $B/linux-qemu ARCH=arm headers_install INSTALL_HDR_PATH=$SR >/dev/null; ls $SR/include | head -3; }
st_musl(){
	rm -rf $B/obj-musl; mkdir -p $B/obj-musl $B/bin; cd $B/obj-musl
	CC=$HOST-gcc CFLAGS="$OPT -fomit-frame-pointer" $SRC/musl/configure --target=arm --prefix=$SR --syslibdir=/lib \
		--enable-optimize=size --disable-wrapper CROSS_COMPILE=$HOST- >/dev/null
	make -s $J; make -s install DESTDIR= syslibdir=$SR/lib >/dev/null; rm -f $B/libc.full
	# compiler wrapper: Debian's armel gcc, but musl headers, crt files and libc only
	cat > $CC <<EOF
#!/bin/sh
SR=$SR; G=\$($HOST-gcc -print-file-name=.)
mode=exe; link=1; pie=
for a; do case \$a in -c|-S|-E|-M|-MM|--version|-dumpversion|-dumpmachine|-print-*|-v|-V|-qversion) link=;; -shared) mode=so;; -static) mode=st;; -pie|-Wl,-pie) pie=1;; esac; done
INC="-nostdinc -isystem \$SR/include -isystem \$G/include"
[ -n "\$link" ] || exec $HOST-gcc \$INC "\$@"
case \$mode\$pie in
so*) set -- "\$SR/lib/crti.o" "\$G/crtbeginS.o" "\$@" -lc -lgcc "\$G/crtendS.o" "\$SR/lib/crtn.o";;
st*) set -- -no-pie "\$SR/lib/crt1.o" "\$SR/lib/crti.o" "\$G/crtbegin.o" "\$@" -Wl,--start-group -lc -lgcc -Wl,--end-group "\$G/crtend.o" "\$SR/lib/crtn.o";;
exe1) set -- "\$SR/lib/Scrt1.o" "\$SR/lib/crti.o" "\$G/crtbeginS.o" "\$@" -lc -lgcc "\$G/crtendS.o" "\$SR/lib/crtn.o";;
exe) set -- -no-pie "\$SR/lib/crt1.o" "\$SR/lib/crti.o" "\$G/crtbegin.o" "\$@" -lc -lgcc "\$G/crtend.o" "\$SR/lib/crtn.o";;
esac
exec $HOST-gcc \$INC -nostdlib -nostartfiles -Wl,-z,max-page-size=4096 -Wl,-dynamic-linker,/lib/ld-musl-arm.so.1 -L\$SR/lib "\$@"
EOF
	chmod +x $CC
	for t in ar ranlib strip nm objcopy readelf size; do printf '#!/bin/sh\nexec %s "$@"\n' "$HOST-$t" > $B/bin/mcc-$t; chmod +x $B/bin/mcc-$t; done
	echo 'int main(){return 0;}' > t.c; $CC $OPT $HARD $LDF t.c -o t && qemu-arm-static -L $SR ./t && echo toolchain ok
}
st_wolfssl(){
	rm -rf $B/obj-wolf; mkdir -p $B/obj-wolf; cd $B/obj-wolf
	cp $S/configs/user_settings.h $SR/include/user_settings.h
	mkdir -p $SR/include/wolfssl; cp -r $SRC/wolfssl/wolfssl/* $SR/include/wolfssl/
	echo '#include <user_settings.h>' > $SR/include/wolfssl/options.h
	for f in src/{internal,ssl,tls,tls13,keys,wolfio} wolfcrypt/src/{aes,asn,cmac,chacha,chacha20_poly1305,poly1305,coding,curve25519,ecc,error,fe_low_mem,fe_operations,hash,hmac,kdf,logging,md5,memory,pwdbased,random,rsa,sha,sha256,sha512,signature,sp_int,wc_encrypt,wc_port,wolfmath}; do
		echo $f; done | xargs -P3 -I{} sh -c "$CC $OPT -fPIC -fstack-protector-strong -DWOLFSSL_USER_SETTINGS -DBUILDING_WOLFSSL -DHAVE_VISIBILITY=0 -w -I$SRC/wolfssl -c $SRC/wolfssl/{}.c -o \$(basename {}).o"
	rm -f $SR/lib/libwolfssl.*; $HOST-ar rcs $SR/lib/libwolfssl.a *.o; $HOST-size -t $SR/lib/libwolfssl.a | tail -1
	link_wolf ""
}
link_wolf(){ # $1 = version script or empty (all symbols)
	$CC $OPT -shared -Wl,-soname,libwolfssl.so -Wl,--gc-sections -Wl,-z,relro,-z,now -Wl,--hash-style=gnu ${1:+-Wl,--version-script=$1} \
		-Wl,--whole-archive $SR/lib/libwolfssl.a -Wl,--no-whole-archive -o ${2:-$SR/lib/libwolfssl.so}
}
bb_build(){ # name config
	mkdir -p $B/obj-$1; cd $SRC/busybox
	make -s O=$B/obj-$1 allnoconfig >/dev/null
	cd $B/obj-$1
	while IFS= read -r l; do k=${l%%=*}; case $l in CONFIG_*) ;; *) continue;; esac
		sed -i "/^$k=/d;/^# $k is not set/d" .config
		case $l in *=n) echo "# $k is not set" >> .config;; *) echo "$l" >> .config;; esac; done < $S/configs/$2
	sed -i "/^CONFIG_EXTRA_CFLAGS=/d;/^CONFIG_CROSS_COMPILER_PREFIX=/d" .config
	echo "CONFIG_EXTRA_CFLAGS=\"$OPT -fstack-protector-strong\"" >> .config
	yes '' 2>/dev/null | make -s oldconfig >/dev/null || true
	make -s $J CC=$CC AR=$HOST-ar STRIP=$HOST-strip OBJCOPY=$HOST-objcopy NM=$HOST-nm LD=$HOST-ld busybox 2>&1 | grep -v '^Trying\|Library\|^$\|Static linking\|warning: Using' || true
	ls -l busybox
}
st_busybox(){ bb_build busybox busybox.config; fin busybox_unstripped busybox; }
st_testbox(){ bb_build testbox busybox-test.config; fin busybox_unstripped busybox-test; }
st_dnsmasq(){
	rm -rf $B/obj-dnsmasq; cp -r $SRC/dnsmasq $B/obj-dnsmasq; cd $B/obj-dnsmasq
	make -s $J CC=$CC PKG_CONFIG=false CFLAGS="$OPT $HARD" LDFLAGS="$LDF" \
		COPTS="-DNO_TFTP -DNO_AUTH -DNO_IPSET -DNO_NFTSET -DNO_SCRIPT -DNO_DUMPFILE -DNO_LOOP -DNO_INOTIFY -DNO_ID"
	fin src/dnsmasq dnsmasq
}
st_dropbear(){
	rm -rf $B/obj-dropbear; mkdir $B/obj-dropbear; cp $S/configs/dropbear_localoptions.h $B/obj-dropbear/localoptions.h; cd $B/obj-dropbear
	CC=$CC AR=$HOST-ar RANLIB=$HOST-ranlib STRIP=$HOST-strip CFLAGS="$OPT" LDFLAGS="-Wl,--gc-sections" $SRC/dropbear/configure --host=arm-linux-musleabi \
		--enable-bundled-libtom --disable-zlib --disable-pam --disable-lastlog --disable-utmp --disable-utmpx --disable-wtmp --disable-wtmpx --disable-loginfunc --disable-pututline --disable-pututxline >configure.log 2>&1
	make -s $J PROGRAMS="dropbear dropbearkey" MULTI=1 >make.log 2>&1 || { tail -20 make.log; exit 1; }
	fin dropbearmulti dropbearmulti
}
nl_build(){ # libnl-tiny as an archive
	[ -f $SR/lib/libnl-tiny.a ] && return
	mkdir -p $B/obj-nl; cd $B/obj-nl; mkdir -p $SR/include/libnl-tiny; cp -r $SRC/libnl-tiny/include/* $SR/include/libnl-tiny/
	for f in $SRC/libnl-tiny/*.c; do $CC $OPT -fPIC -w -D_GNU_SOURCE -I$SR/include/libnl-tiny -c $f; done; $HOST-ar rcs $SR/lib/libnl-tiny.a *.o
}
hostap(){ # tree dir config target extra
	rm -rf $B/obj-$1; cp -r $SRC/$1 $B/obj-$1; cd $B/obj-$1/$2; cp $S/configs/$3 .config
	make -s $J CC=$CC PKG_CONFIG=false EXTRA_CFLAGS="$OPT $HARD -DWOLFSSL_USER_SETTINGS -I$SR/include/libnl-tiny -w -Wno-implicit-function-declaration -DHOSTAP_BUILD" LDFLAGS="$LDF ${5:-}" LIBNL_INC=$SR/include/libnl-tiny $4 >make.log 2>&1 || { tail -30 make.log; exit 1; }
}
st_hostapd(){
	nl_build; rm -rf $B/obj-hostapd; cp -r $SRC/hostapd $B/obj-hostapd; cd $B/obj-hostapd/hostapd; cp $S/configs/hostapd.config .config
	if [ "${A8_WITH_ROAMING:-1}" != 0 ]; then printf 'CONFIG_IEEE80211R_AP=y\nCONFIG_WNM_AP=y\n' >> .config; fi
	make -s $J CC=$CC PKG_CONFIG=false EXTRA_CFLAGS="$OPT $HARD -DWOLFSSL_USER_SETTINGS -I$SR/include/libnl-tiny -w -Wno-implicit-function-declaration -DHOSTAP_BUILD" LDFLAGS="$LDF" LIBNL_INC=$SR/include/libnl-tiny hostapd >make.log 2>&1 || { tail -30 make.log; exit 1; }
	fin hostapd hostapd
}
st_supplicant(){ nl_build; hostap wpa_supplicant wpa_supplicant wpa_supplicant.config wpa_supplicant; fin wpa_supplicant wpa_supplicant; }
st_wpas(){ nl_build; local LDF="-static -Wl,--gc-sections" HARD=""; mkdir -p $B/stlib; cp $SR/lib/{libwolfssl.a,libnl-tiny.a} $B/stlib; hostap wpa_supplicant wpa_supplicant wpas-test.config "wpa_supplicant wpa_cli" "-L$B/stlib"; fin wpa_supplicant wpa_supplicant-test; fin wpa_cli wpa_cli-test; }
st_ppp(){
	rm -rf $B/obj-ppp; mkdir $B/obj-ppp; cd $B/obj-ppp
	CC=$CC CFLAGS="$OPT $HARD" LDFLAGS="-Wl,--gc-sections -Wl,-z,relro,-z,now" $SRC/ppp/configure --host=arm-linux-musleabi --prefix=/usr --sysconfdir=/etc --localstatedir=/run --with-runtime-dir=/run/ppp --with-logfile-dir=/run \
		--without-openssl --without-pam --without-pcap --without-srp --disable-microsoft-extensions --disable-mslanman --disable-eaptls --disable-peap --disable-cbcp --disable-multilink --disable-systemd --enable-ipv6cp --with-plugin-dir=/usr/lib/pppd >configure.log 2>&1 || { tail -20 configure.log; exit 1; }
	make -s $J -C pppd LDFLAGS="-pie -Wl,--gc-sections -Wl,-z,relro,-z,now" >make.log 2>&1 || { grep -m5 error: make.log; exit 1; }
	make -s -C pppd/plugins/pppoe >>make.log 2>&1 || { tail -20 make.log; exit 1; }
	fin pppd/pppd pppd; fin pppd/plugins/pppoe/.libs/pppoe.so pppoe.so --strip-unneeded
}
st_odhcp6c(){
	mkdir -p $B/obj-odhcp6c; cd $B/obj-odhcp6c
	$CC $OPT $HARD -D_GNU_SOURCE -std=gnu11 -w -I$S/shim $SRC/odhcp6c/src/{config,dhcpv6,odhcp6c,ra,script}.c $S/shim/md5.c $LDF -o odhcp6c; fin odhcp6c odhcp6c
}
st_a8(){ # needs the Rust toolchain: run through ./rk
	local L=$B/obj-a8; mkdir -p $L; local M=$SRC/monocypher/src T=armv7-unknown-linux-musleabi
	python3 -I $S/mkroots.py $L/roots.bin
	$CC $OPT -fPIE -fstack-protector-strong -c $M/monocypher.c -o $L/m.o; $CC $OPT -fPIE -fstack-protector-strong -I$M -c $M/optional/monocypher-ed25519.c -o $L/e.o
	$CC $OPT -fPIE -fstack-protector-strong -DWOLFSSL_USER_SETTINGS -c $S/a8/c/tls_shim.c -o $L/t.o
	# empty stand-ins for the C++-style unwinder that std refers to; never called because panic = abort
	printf '#define A(n) void n(void){__builtin_trap();}\nA(__aeabi_unwind_cpp_pr0) A(__aeabi_unwind_cpp_pr1) A(_Unwind_Resume) A(_Unwind_Backtrace) A(_Unwind_VRS_Get) A(_Unwind_VRS_Set) A(_Unwind_GetLanguageSpecificData) A(_Unwind_GetRegionStart) A(_Unwind_GetTextRelBase) A(_Unwind_GetDataRelBase) A(_Unwind_DeleteException) A(_Unwind_RaiseException) A(__gnu_unwind_frame) A(_Unwind_GetCFA) A(_Unwind_FindEnclosingFunction)\n' > $L/u.c; $CC $OPT -c $L/u.c -o $L/u.o
	rm -f $L/*.a; $HOST-ar rcs $L/liba8c.a $L/m.o $L/e.o $L/t.o; for l in gcc_s unwind; do $HOST-ar rcs $L/lib$l.a $L/u.o; done
	export CARGO_TARGET_ARMV7_UNKNOWN_LINUX_MUSLEABI_LINKER=$CC RUSTC_BOOTSTRAP=1 CARGO_TARGET_DIR=$L/t A8_LIBS=$L A8_ROOTS=$L/roots.bin
	export A8_VERSION="${A8_VERSION:-0.1}" A8_BUILD_TIME=$SOURCE_DATE_EPOCH; [ -f $B/keys/update.pub ] && export A8_UPDATE_KEY=$(cat $B/keys/update.pub)
	# No FPU in this chip. target-cpu=cortex-a7 would switch VFPv4 and NEON on; so: plain ARMv7-A, tuned for the A7, with
	# its integer division (virtualization), and every FP feature off (-fpregs takes all the others with it).
	# std is built from source with the same flags. checkfp.sh verifies the result.
	local FEAT=+thumb-mode,+virtualization,+soft-float,-neon,-vfp4,-vfp3,-vfp2,-d32,-fpregs
	export RUSTFLAGS="${A8_CPUFLAGS:--Ztune-cpu=cortex-a7 -C target-feature=$FEAT,-crt-static} -C link-self-contained=no -C default-linker-libraries=no -C relocation-model=pie -L $L -L $SR/lib -C link-arg=-pie -C link-arg=-Wl,--gc-sections,-z,relro,-z,now,--hash-style=gnu -C link-arg=-Wl,--as-needed -C link-arg=-lwolfssl -Zunstable-options -Cpanic=immediate-abort -Zlocation-detail=none -Zfmt-debug=none -Cforce-unwind-tables=no"
	cd $S/a8; cargo build --offline --release --features tls --target $T -Zbuild-std=std,panic_abort -Zbuild-std-features=optimize_for_size 2>&1 | grep -v Compiling
	fin $L/t/$T/release/a8 a8
}
need(){ # undefined dynamic symbols of the given files, one per line
	for f; do $HOST-nm -D --undefined-only $f | awk '{print $NF}' | sed 's/@.*//'; done | sort -u
}
vs(){ # library-archive-or-so, wanted list on stdin -> version script with only the symbols that exist
	$HOST-nm ${2:-} --defined-only $1 2>/dev/null | awk 'NF==3{print $3}' | sort -u > $B/have.$$; echo '{ global:'; sort -u | comm -12 - $B/have.$$ | sed 's/$/;/'; echo 'local: *; };'; rm -f $B/have.$$
}
trim_libs(){ # relink both shared libraries with only what our programs use
	cd $B/obj-musl
	local BIN="$O/a8 $O/busybox $O/dnsmasq $O/hostapd $O/wpa_supplicant"
	[ "${A8_WITH_SSH:-1}" = 0 ] || BIN="$BIN $O/dropbearmulti"
	[ "${A8_WITH_IPV6:-1}" = 0 ] || BIN="$BIN $O/odhcp6c"
	[ "${A8_WITH_PPPOE:-1}" = 0 ] || BIN="$BIN $O/pppd $O/pppoe.so"
	need $O/a8 $O/hostapd $O/wpa_supplicant | vs $SR/lib/libwolfssl.a > $B/wolf.map
	link_wolf $B/wolf.map $B/libwolfssl.linked; fin $B/libwolfssl.linked libwolfssl.so
	[ -f $B/libc.full ] || cp lib/libc.so $B/libc.full
	{ need $BIN $O/libwolfssl.so; printf '%s\n' _dlstart _dlstart_c __dls2 __dls2b __dls3 environ __environ _environ ___environ _init _fini; } | vs $B/libc.full -D > $B/libc.map
	$HOST-gcc $OPT -fomit-frame-pointer -nostdlib -shared -Wl,-z,max-page-size=4096 -Wl,-e,_dlstart -Wl,--sort-section,alignment -Wl,--sort-common -Wl,--gc-sections -Wl,--hash-style=gnu -Wl,--no-undefined -Wl,--exclude-libs=ALL -Wl,-Bsymbolic-functions \
		-Wl,--version-script=$B/libc.map -o $B/libc.linked $(find obj -name '*.lo') $(find obj/ldso -name '*.lo' | head -0) -lgcc
	fin $B/libc.linked libc.so
	for f in $BIN $O/libc.so $O/libwolfssl.so; do $HOST-readelf -dW $f | grep -q TEXTREL && { echo "$f has text relocations"; exit 1; }; done; true
}
st_testtools(){ # programs for the test machines only, never in the firmware
	unpack wireguard-tools wgtools wgtools; cd $SRC/wgtools/src; $CC $OPT -w -D_GNU_SOURCE -DRUNSTATEDIR='"/run"' -I. -Iuapi/linux -isystem uapi -std=gnu11 *.c -static -o $B/wg.linked; fin $B/wg.linked wg-test
	rm -rf $B/obj-sshtest; mkdir $B/obj-sshtest; cd $B/obj-sshtest; CC=$CC AR=$HOST-ar RANLIB=$HOST-ranlib CFLAGS="$OPT" LDFLAGS="-static" $SRC/dropbear/configure --host=arm-linux-musleabi --enable-bundled-libtom --disable-zlib --disable-pam --enable-static >configure.log 2>&1
	make -s $J PROGRAMS="dbclient dropbearkey" MULTI=1 STATIC=1 >make.log 2>&1 || { tail -20 make.log; exit 1; }; fin dropbearmulti ssh-test
}
st_rootfs(){ trim_libs; bash $S/mkrootfs.sh; bash $S/checkfp.sh $B/rootfs; }
[ $# -gt 0 ] || set -- src headers musl wolfssl busybox dnsmasq dropbear hostapd supplicant ppp odhcp6c a8 rootfs
for s; do log $s; (st_$s); done
