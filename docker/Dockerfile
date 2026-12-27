# SPDX-License-Identifier: GPL-2.0-or-later
FROM debian:trixie-slim
RUN apt-get update && apt-get install -y --no-install-recommends \
 build-essential crossbuild-essential-armhf gcc-arm-linux-gnueabi libc6-dev-armel-cross binutils-multiarch \
 bc bison flex libssl-dev libelf-dev libncurses-dev cpio kmod rsync file xz-utils lzma lz4 zstd zlib1g-dev \
 squashfs-tools mtd-utils u-boot-tools device-tree-compiler qemu-system-arm qemu-user-static \
 python3 python3-unicorn python3-capstone python3-pyelftools python3-cryptography python3-setuptools \
 git curl wget ca-certificates patch gawk unzip pkg-config autoconf automake libtool cmake ninja-build meson \
 iproute2 iputils-ping dnsutils tcpdump iperf3 gdb-multiarch strace less vim-tiny ccache \
 && rm -rf /var/lib/apt/lists/*
WORKDIR /w
