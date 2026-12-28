#!/bin/sh
# Builds what the Raspberry Pi on the breadboard needs to run Linux, from
# source:
#
#   Image         the Linux kernel, with only what is used (kernel.config)
#   pi4.dtb       the Pi 4's device tree, as Linux has it, with the frame
#                 buffer added (highball-pi4.dts)
#   rootfs.cpio   a root file system: BusyBox, and the scripts beside this
#                 one (init, session, motd, gp)
#
#   ./build.sh [WORK]
#
# The three files land next to this script, which is where the pi_linux
# example looks for them. Sources are downloaded into WORK (default: build/
# here; about 2 GB once unpacked) and can be deleted afterwards.
#
# Needs an AArch64 Linux cross toolchain (CROSS_COMPILE, by default
# aarch64-linux-), make, curl, and what a kernel build always needs (flex,
# bison, bc, perl). Takes a few minutes.
#
# A real Pi's own system works too: see docs/raspberry-pi.md.
set -eu

LINUX=6.18.71
BUSYBOX=1.37.0

here=$(cd "$(dirname "$0")" && pwd)
work=${1:-$here/build}
cross=${CROSS_COMPILE:-aarch64-linux-}
jobs=$(nproc 2>/dev/null || echo 4)

command -v "${cross}gcc" >/dev/null || {
    echo "build.sh: ${cross}gcc is not on the PATH (set CROSS_COMPILE to your toolchain's prefix)" >&2
    exit 1
}
mkdir -p "$work"
# From the root, whatever it was given as: it is named again further down,
# from inside other directories.
work=$(cd "$work" && pwd)
cd "$work"

# fetch URL FILE SHA256: download once, and refuse anything but the very
# file this script was written for.
fetch() {
    if [ ! -f "$2" ]; then
        echo "== downloading $1"
        curl -fL --retry 3 -o "$2.part" "$1"
        mv "$2.part" "$2"
    fi
    echo "$3  $2" | sha256sum -c - >/dev/null || {
        echo "build.sh: $work/$2 is not the file that was expected (wrong checksum); delete it to download again" >&2
        exit 1
    }
}
# unpack FILE DIR: into DIR, without the archive's own top directory.
unpack() {
    if [ ! -f "$2/.unpacked" ]; then
        echo "== unpacking $1"
        rm -rf "$2"
        mkdir "$2"
        tar -xf "$1" -C "$2" --strip-components=1
        touch "$2/.unpacked"
    fi
}

fetch "https://cdn.kernel.org/pub/linux/kernel/v6.x/linux-$LINUX.tar.xz" "linux-$LINUX.tar.xz" \
    d11c81147c62c5e79497a5b21c53e157cc76ffca768b677f52d8433664896536
fetch "https://busybox.net/downloads/busybox-$BUSYBOX.tar.bz2" "busybox-$BUSYBOX.tar.bz2" \
    3311dff32e746499f4df0d5df04d7eb396382d7e108bb9250e7b519b837043a4
unpack "linux-$LINUX.tar.xz" linux
unpack "busybox-$BUSYBOX.tar.bz2" busybox

echo "== Linux"
kernel="make -C linux O=$work/kernel ARCH=arm64 CROSS_COMPILE=$cross"
# Start from nothing and switch on what kernel.config asks for.
$kernel KCONFIG_ALLCONFIG="$here/kernel.config" allnoconfig >kernel.log 2>&1
# An option that depends on something missing is dropped without a word:
# make sure every one that was asked for made it.
sed -n 's/^\(CONFIG_[A-Za-z0-9_]*=.*\)$/\1/p' "$here/kernel.config" | while read -r option; do
    grep -qxF "$option" kernel/.config || {
        echo "build.sh: the kernel configuration did not keep $option" >&2
        exit 1
    }
done
# The device tree is the kernel's own for this board and a few lines of
# ours: built in the kernel's tree, where what it includes is.
cp "$here/highball-pi4.dts" linux/arch/arm64/boot/dts/broadcom/
$kernel -j"$jobs" Image broadcom/highball-pi4.dtb >>kernel.log 2>&1 || {
    tail -20 kernel.log >&2
    exit 1
}
cp kernel/arch/arm64/boot/Image "$here/Image"
cp kernel/arch/arm64/boot/dts/broadcom/highball-pi4.dtb "$here/pi4.dtb"

echo "== BusyBox"
busybox="make -C busybox ARCH=arm64 CROSS_COMPILE=$cross"
$busybox defconfig >busybox.log 2>&1
# One static program, and none of what does not build here.
for change in 's/^# CONFIG_STATIC is not set/CONFIG_STATIC=y/' \
    's/^CONFIG_SHA1_HWACCEL=y/# CONFIG_SHA1_HWACCEL is not set/' \
    's/^CONFIG_SHA256_HWACCEL=y/# CONFIG_SHA256_HWACCEL is not set/' \
    's/^CONFIG_TC=y/# CONFIG_TC is not set/'; do
    sed -i "$change" busybox/.config
done
yes "" | $busybox oldconfig >>busybox.log 2>&1
$busybox -j"$jobs" >>busybox.log 2>&1 && $busybox CONFIG_PREFIX="$work/rootfs" install >>busybox.log 2>&1 || {
    tail -20 busybox.log >&2
    exit 1
}

echo "== root file system"
# Listed for the kernel's own archiver, so that device nodes and root's
# ownership need no privileges here.
{
    echo "dir /dev 755 0 0"
    echo "nod /dev/console 600 0 0 c 5 1"
    echo "nod /dev/null 666 0 0 c 1 3"
    for dir in proc sys tmp etc; do echo "dir /$dir 755 0 0"; done
    echo "file /init $here/init 755 0 0"
    (cd rootfs && find . -mindepth 1 | sort) | while read -r entry; do
        path=${entry#.}
        if [ -L "rootfs/$entry" ]; then
            echo "slink $path $(readlink "rootfs/$entry") 777 0 0"
        elif [ -d "rootfs/$entry" ]; then
            echo "dir $path 755 0 0"
        else
            echo "file $path $work/rootfs/$entry 755 0 0"
        fi
    done
    echo "file /bin/gp $here/gp 755 0 0"
    echo "file /etc/session $here/session 755 0 0"
    echo "file /etc/motd $here/motd 644 0 0"
} >rootfs.list
kernel/usr/gen_init_cpio rootfs.list >"$here/rootfs.cpio"

ls -l "$here/Image" "$here/pi4.dtb" "$here/rootfs.cpio"
