#!/bin/sh
# Builds the QEMU that a Raspberry Pi on the breadboard runs in, from the
# source in third-party/qemu, with one file of highball's added to it: the
# device that joins a Pi's pins and its time to the board
# (crates/highball-cosim/qemu/bridge.c).
#
#   third-party/build-qemu.sh [WORK [OUT]]
#
# `cargo build` runs this by itself (crates/highball-cosim/build.rs), so
# there is rarely a reason to: when that build said it could not, and what
# it lacked has been installed since.
#
# The result is OUT/bin/qemu-system-aarch64 (default: target/qemu, which is
# where highball looks for it). The source in third-party/qemu is left as
# it is: QEMU's build writes into its source tree, and the bridge has to be
# in it, so the building is done on a copy in WORK (default:
# target/qemu-build; about 600 MB, which can be deleted afterwards). The
# copy leaves out roms/, firmware for other machines, which is most of
# QEMU's source and no part of this build; and it has in it what QEMU's
# build would otherwise download: the device tree library
# (third-party/dtc) and two Python packages (third-party/python-wheels).
# Nothing is fetched from anywhere, and QEMU is told that nothing may be.
#
# Run again, it does only what has changed: nothing, or the bridge alone.
#
# Needs a C compiler, ninja, python3, pkg-config, and the headers of glib
# and pixman. Takes a few minutes; a minute on a machine with many cores.
# HIGHBALL_JOBS=N keeps it to N jobs at a time.
#
# HIGHBALL_QEMU=/path/to/qemu-system-aarch64 names a QEMU built elsewhere,
# this way.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
root=$(dirname "$here")
source=$here/qemu
bridge=$root/crates/highball-cosim/qemu/bridge.c
work=${1:-$root/target/qemu-build}
out=${2:-$root/target/qemu}

[ -f "$source/configure" ] && [ -f "$here/dtc/meson.build" ] && [ -d "$here/python-wheels" ] &&
    [ -f "$here/QEMU_VERSION" ] || {
    echo "build-qemu.sh: there is no QEMU in $source, or not what goes with it beside it (third-party/update-qemu.sh puts them there)" >&2
    exit 1
}
# Said before anything is begun, and all of it at once.
missing=
for tool in "${CC:-cc}" ninja python3 pkg-config tar; do
    command -v "$tool" >/dev/null 2>&1 || missing="$missing $tool"
done
if command -v pkg-config >/dev/null 2>&1; then
    for library in glib-2.0 pixman-1; do
        pkg-config --exists "$library" || missing="$missing $library(headers)"
    done
fi
[ -z "$missing" ] || {
    echo "build-qemu.sh: QEMU cannot be built here, for want of:$missing" >&2
    exit 1
}

mkdir -p "$work" "$out/bin"
work=$(cd "$work" && pwd)
out=$(cd "$out" && pwd)
cd "$work"

# The copy is of this very release: of another, or of none, it goes, and
# what was built from it with it.
if [ ! -f src/.highball-source ] || ! cmp -s src/.highball-source "$here/QEMU_VERSION"; then
    echo "== copying the source ($(cut -d' ' -f1-2 "$here/QEMU_VERSION"))"
    rm -rf src build
    mkdir src
    (cd "$source" && tar -c --exclude=./roms .) | tar -x -C src
    # The device tree library and the two Python packages, where the build
    # looks for them before it would go and fetch them.
    cp -R "$here/dtc" src/subprojects/dtc
    cp "$here"/python-wheels/*.whl src/python/wheels/
    # (A pipe says nothing of its first half: so, is it all there?)
    for needed in configure VERSION meson.build hw/misc/meson.build subprojects/dtc/meson.build; do
        [ -f "src/$needed" ] || {
            echo "build-qemu.sh: the copy of $source in $work/src is not whole ($needed is missing)" >&2
            exit 1
        }
    done
    cp "$here/QEMU_VERSION" src/.highball-source
fi

# The one addition: a device among QEMU's others, built wherever the
# Raspberry Pi machines are. (Copied only when it differs, so that nothing
# is compiled again for a file that has not changed.)
cmp -s "$bridge" src/hw/misc/highball.c || cp "$bridge" src/hw/misc/highball.c
grep -q "highball.c" src/hw/misc/meson.build || cat >>src/hw/misc/meson.build <<'END'

# highball: a Raspberry Pi in step with a breadboard.
system_ss.add(when: 'CONFIG_RASPI', if_true: files('highball.c'))
END

mkdir -p build
cd build
if [ ! -f build.ninja ]; then
    echo "== configuring"
    # The Arm system emulator and nothing else: no other targets, no tools,
    # none of the optional features. The picture needs pixman; the device
    # tree library is the one that was put into the copy.
    ../src/configure --target-list=aarch64-softmmu --without-default-features \
        --enable-tcg --enable-pixman --enable-fdt=internal --disable-werror \
        --disable-download --prefix="$out" >configure.log 2>&1 || {
        tail -30 configure.log >&2
        exit 1
    }
fi
echo "== building"
ninja ${HIGHBALL_JOBS:+-j"$HIGHBALL_JOBS"} qemu-system-aarch64 >build.log 2>&1 || {
    grep -B2 -A12 "error" build.log | tail -40 >&2
    exit 1
}

if ! cmp -s qemu-system-aarch64 "$out/bin/qemu-system-aarch64"; then
    # By way of a second name: something may be running the old one.
    cp qemu-system-aarch64 "$out/bin/qemu-system-aarch64.new"
    mv "$out/bin/qemu-system-aarch64.new" "$out/bin/qemu-system-aarch64"
fi
"$out/bin/qemu-system-aarch64" -device help 2>/dev/null | grep -q highball-bridge || {
    echo "build-qemu.sh: the QEMU that was built has no highball-bridge in it" >&2
    exit 1
}
echo "built $out/bin/qemu-system-aarch64 ($("$out/bin/qemu-system-aarch64" --version | head -n 1))"
