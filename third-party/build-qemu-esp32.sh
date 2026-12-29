#!/bin/sh
# Builds the QEMU that an ESP32 on the breadboard runs in, from the source
# in third-party/qemu-esp32 (Espressif's QEMU), with what highball adds to
# it, all of which is in crates/highball-cosim/qemu/esp32: one file,
# bridge.c, the device that joins an ESP32's pins and its time to the
# board, and the patches beside it (*.patch), which change QEMU itself
# where a device cannot.
#
#   third-party/build-qemu-esp32.sh [WORK [OUT]]
#
# `cargo build` runs this by itself (crates/highball-cosim/build.rs), so
# there is rarely a reason to: when that build said it could not, and what
# it lacked has been installed since.
#
# The result is OUT/bin/qemu-system-xtensa (default: target/qemu-esp32,
# which is where highball looks for it) and, in OUT/share/qemu, the two
# files of the ESP32's ROM, which that QEMU looks for there when it starts
# the machine. Beside the program lies a file that says what it was made
# from. The source in third-party/qemu-esp32 is left as it is:
# QEMU's build writes into its source tree, and the bridge and the patches
# have to be in it, so the building is done on a copy in WORK (default:
# target/qemu-esp32-build; about 400 MB, which can be deleted afterwards).
# It deletes things in WORK: so that has to be a new directory, or an empty
# one, or one that this script has built in before. The copy has in it what
# QEMU's build would otherwise download: three libraries that a release of
# QEMU carries with it and this tree, which is a commit and no release, does
# not. They are taken from the release in third-party/qemu, which has them
# at the revisions that this QEMU asks for. Nothing is fetched from anywhere,
# and QEMU is told that nothing may be.
#
# Run again, it does only what has changed: nothing (and then it needs none
# of the tools below), or the bridge alone, or the patches, which are taken
# out and put in again without the source being copied again. (To have it
# all built again, delete OUT and WORK.) It goes by what is in the files, and
# not by their times, as cargo does. A program in OUT that was not made
# from what is here now is taken away before anything is begun, so that
# highball never runs one of another source, or with other patches, because
# the right one could not be built.
#
# Needs a C compiler, ninja, python3 (3.8 or newer; PYTHON=/path/to/it names
# one) with its venv module (python3-venv on Debian and Ubuntu; before Python
# 3.11 python3-tomli as well), pkg-config, patch, and the headers of glib and
# libgcrypt; and a WORK without a space or a colon in its path. Takes a few
# minutes; under a minute on a machine with many cores. HIGHBALL_JOBS=N keeps
# it to N jobs at a time.
#
# HIGHBALL_QEMU_ESP32=/path/to/qemu-system-xtensa names a QEMU built
# elsewhere, this way.
set -eu
unset CDPATH # (with which cd would say where it goes)

here=$(cd "$(dirname "$0")" && pwd)
root=$(dirname "$here")
source=$here/qemu-esp32
ours=$root/crates/highball-cosim/qemu/esp32
bridge=$ours/bridge.c
# absolute PATH: as it is called from any other directory.
absolute() {
    case $1 in
    /*) printf '%s\n' "$1" ;;
    *) printf '%s\n' "$PWD/$1" ;;
    esac
}
work=$(absolute "${1:-$root/target/qemu-esp32-build}")
out=$(absolute "${2:-$root/target/qemu-esp32}")
program=$out/bin/qemu-system-xtensa
# The Xtensa system emulator and nothing else: no other targets, no tools,
# none of the optional features. The ESP32 is not whole without libgcrypt,
# which does the arithmetic of its RSA accelerator; and it has no use for a
# device tree.
options="--target-list=xtensa-softmmu --without-default-features --enable-tcg
--enable-gcrypt --disable-fdt --disable-werror --disable-download"

# Whether WORK is this script's to delete things in: there is nothing there
# yet, or there is its copy of the source, or the file by which it knows its
# own (older copies have none). That file is looked for last: another build
# may be putting it there just now, and then deletes an older copy.
mark=$work/.highball-work
is_own() {
    [ ! -e "$work" ] || [ -z "$(ls -A "$work" 2>&1)" ] || [ -f "$work/src/.highball-source" ] || [ -f "$mark" ]
}
# One build at a time in WORK: a second one would change the copy that the
# first is building, and take away the program that the first has just put
# there. (cargo's build script has a lock of its own, in OUT, for as long as
# this runs under it.) The lock is this script's, and goes when it ends: what
# it starts that takes long does not get it (9>&-), since a compiler may
# leave a program running that would then never let go of it. (Where WORK is
# somebody else's, or cannot be written to, nothing is built, which is said
# further down.)
if is_own && command -v flock >/dev/null 2>&1 && (mkdir -p "$work" && : >>"$mark") 2>/dev/null; then
    exec 9>"$mark"
    flock -n 9 || {
        echo "== another build is at work in $work: waiting for it to end"
        flock 9
    }
fi

# The patches, in the order of their names: all of them in one text, each
# under its name, which is what is kept of them to tell when they change.
all_patches() {
    for patch in "$ours"/*.patch; do
        [ -f "$patch" ] || continue
        echo "== ${patch##*/}"
        cat "$patch"
    done
}
# record VERSION BRIDGE, with the patches on its standard input: what is kept
# beside the program. First the sums of the three files in OUT, so that it
# holds for these and for no others that somebody may have put there since;
# then all that they were made from, which is the name of the source, the
# patches, the bridge and the options.
record() {
    (cd "$out" && cksum bin/qemu-system-xtensa share/qemu/esp32-v3-rom.bin share/qemu/esp32-v3-rom-app.bin) &&
        cat "$1" - && echo "== ${bridge##*/}" && cat "$2" && echo "== configure $options"
}
if [ -s "$program.made-from" ] &&
    all_patches | record "$here/QEMU_ESP32_VERSION" "$bridge" 2>/dev/null | cmp -s - "$program.made-from"; then
    echo "there is nothing to do: $program was built from the source, the patches and the bridge that are here"
    exit 0
fi
# Any other program goes, and it goes now, before anything is begun:
# highball runs what it finds in that place, and so do the tests, and
# neither can tell. From here on this may end at any point (a tool is
# missing, a patch does not apply, somebody stops it), and it then leaves no
# program there, which highball does say. (One that is running goes on
# running. And a QEMU without highball's bridge in it is somebody else's,
# which highball refuses: that one stays until there is another to put in
# its place.)
if [ -f "$program" ] && grep -q highball-bridge "$program"; then
    rm -f "$program" "$program.made-from"
    echo "== took away $program: nothing says that it was built from the source, the patches and the bridge that are here"
fi

[ -f "$source/configure" ] && [ -f "$here/QEMU_ESP32_VERSION" ] || {
    echo "build-qemu-esp32.sh: there is no QEMU in $source (third-party/update-qemu-esp32.sh puts it there)" >&2
    exit 1
}
[ -d "$here/qemu/subprojects" ] || {
    echo "build-qemu-esp32.sh: there is no QEMU in $here/qemu, which has three libraries that this one is built with (third-party/update-qemu.sh puts it there)" >&2
    exit 1
}
[ -f "$bridge" ] || {
    echo "build-qemu-esp32.sh: there is no $bridge to build into it" >&2
    exit 1
}
# Said before anything is begun, and all of it at once.
missing=
cc=${CC:-cc} # (which may be more than a name: "ccache gcc")
for tool in "${cc%% *}" ninja pkg-config tar patch; do
    command -v "$tool" >/dev/null 2>&1 || missing="$missing $tool"
done
# QEMU's configure takes the first of these that is new enough, and makes a
# Python environment for itself. What that needs is a package of its own on
# some systems; and it reads a file for which Python has had a module of its
# own since 3.11 only.
python=
for name in ${PYTHON:-python3 python python3.12 python3.11 python3.10 python3.9 python3.8}; do
    if "$name" -c 'import sys; sys.exit(sys.version_info < (3, 8))' >/dev/null 2>&1; then
        python=$name
        break
    fi
done
has() {
    "$python" -c 'import sys
from importlib.util import find_spec
sys.exit(not all(map(find_spec, sys.argv[1:])))' "$@"
}
if [ -z "$python" ]; then
    missing="$missing python3(3.8 or newer, which PYTHON may name)"
else
    has ensurepip || has pip setuptools || missing="$missing python3-venv(ensurepip)"
    has tomllib || has tomli || missing="$missing python3-tomli"
fi
if command -v pkg-config >/dev/null 2>&1; then
    pkg-config --exists glib-2.0 || missing="$missing glib-2.0(headers)"
    # (An older libgcrypt is found by a program of its own.)
    pkg-config --exists libgcrypt || command -v libgcrypt-config >/dev/null 2>&1 ||
        missing="$missing libgcrypt(headers)"
fi
[ -z "$missing" ] || {
    echo "build-qemu-esp32.sh: QEMU cannot be built here, for want of:$missing" >&2
    exit 1
}
# The three libraries that are borrowed. Each is here at the revision that
# the release in third-party/qemu names for it, and serves for as long as
# this QEMU names the same one: both say which in a file of the same name.
libraries="keycodemapdb berkeley-softfloat-3 berkeley-testfloat-3"
revision() {
    sed -n 's/^revision *= *//p' "$1/subprojects/$2.wrap" 2>/dev/null || :
}
others=
for library in $libraries; do
    wanted=$(revision "$source" "$library")
    [ -n "$wanted" ] && [ "$wanted" = "$(revision "$here/qemu" "$library")" ] &&
        [ -f "$here/qemu/subprojects/$library/meson.build" ] || others="$others $library"
done
[ -z "$others" ] || {
    echo "build-qemu-esp32.sh: third-party/qemu has another revision than the QEMU in $source asks for (each says which, in its subprojects/NAME.wrap) of:$others" >&2
    echo "While the two agreed, this script copied these from third-party/qemu/subprojects. Now they have to be fetched for this QEMU and kept beside it, as third-party/update-qemu.sh does with dtc, and copied from there." >&2
    exit 1
}

is_own || {
    echo "build-qemu-esp32.sh: QEMU is not built in $work: there is something there that this script does not know for its own, and it deletes things in WORK. If nobody needs what is there, delete it. Or name another WORK, which can be any new directory" >&2
    exit 1
}
mkdir -p "$work"
: >>"$mark"
# (Where a link leads to is what counts.)
work=$(cd "$work" && pwd -P)
case $work in
*" "* | *:*)
    echo "build-qemu-esp32.sh: QEMU cannot be built in $work: its own build takes no directory with a space or a colon in its path. WORK can be any new directory whose path has neither" >&2
    exit 1
    ;;
esac
mkdir -p "$out/bin" "$out/share/qemu"
cd "$work"

# The copy is of this very commit: of another, or of none, it goes, and
# what was built from it with it. (The file that says which goes first, and
# comes back last: a copy that is half there is of none.)
if [ ! -f src/.highball-source ] || ! cmp -s src/.highball-source "$here/QEMU_ESP32_VERSION"; then
    echo "== copying the source ($(cut -d' ' -f1-2 "$here/QEMU_ESP32_VERSION"))"
    # (What there is of a copy that was cut short may still be read-only, as
    # its source is: nothing could be deleted in it.)
    [ -L src ] || [ ! -d src ] || chmod -R u+w src
    rm -f src/.highball-source
    rm -rf src build
    mkdir src
    (cd "$source" && tar -cf - .) | tar -xf - -C src
    # (The source may be one that nobody is to write to. The copy is not.)
    chmod -R u+w src
    # The three libraries, where the build looks for them before it would
    # go and fetch them, and over each what this QEMU keeps to lay over it
    # (the patch_directory of its .wrap file), as its build does with one
    # that it has just fetched.
    for library in $libraries; do
        cp -R "$here/qemu/subprojects/$library" "src/subprojects/$library"
        chmod -R u+w "src/subprojects/$library"
        overlay=$(sed -n 's/^patch_directory *= *//p' "src/subprojects/$library.wrap")
        [ -z "$overlay" ] || cp -R "src/subprojects/packagefiles/$overlay/." "src/subprojects/$library/"
    done
    # (A pipe says nothing of its first half: so, is it all there?)
    for needed in configure VERSION meson.build hw/xtensa/meson.build pc-bios/esp32-v3-rom.bin \
        pc-bios/esp32-v3-rom-app.bin subprojects/keycodemapdb/README \
        subprojects/berkeley-softfloat-3/meson.build subprojects/berkeley-testfloat-3/meson.build; do
        [ -f "src/$needed" ] || {
            echo "build-qemu-esp32.sh: the copy of $source in $work/src is not whole ($needed is missing)" >&2
            exit 1
        }
    done
    # No patch is in it yet, and no file of it is other than the source's.
    : >src/.highball-patches
    : >src/.highball-patched
    cp "$here/QEMU_ESP32_VERSION" src/.highball-source
fi

all_patches >patches
if ! cmp -s patches src/.highball-patches; then
    if [ -s patches ]; then echo "== applying the patches"; else echo "== taking out the patches"; fi
    # Not to the copy itself. Every file that these patches name, and every
    # file that the patches before them changed, is taken from the source
    # afresh and patched in a place of its own, and only then put into the
    # copy, if it has come out different from what is there. So a patch
    # that has gone is undone, one that does not apply leaves the copy as
    # it was, and nothing is compiled again for a file that has not changed.
    rm -rf patching
    mkdir -p patching/files
    # (The names are what follows --- and +++ in the patches, up to a tab
    # if there is one and less the first part, as `patch -p1` takes them.)
    tab=$(printf '\t')
    sed -n -e 's/^--- //p' -e 's/^+++ //p' patches |
        sed -e "s/$tab.*//" -e '/^\/dev\/null$/d' -e '/\//!d' -e 's/^[^/]*\///' | sort -u >patching/now
    sort -u patching/now src/.highball-patched >patching/all
    while IFS= read -r file; do
        case "/$file/" in
        *//* | */../*)
            echo "build-qemu-esp32.sh: a patch names \"$file\", which is no file of QEMU's" >&2
            exit 1
            ;;
        esac
        [ -f "$source/$file" ] || continue
        mkdir -p "patching/files/$(dirname "$file")"
        cp "$source/$file" "patching/files/$file"
    done <patching/all
    for patch in "$ours"/*.patch; do
        [ -f "$patch" ] || continue
        # (-f: it is never to stop and ask. -F 0: nor to put a change
        # somewhere that only looks something like the place it names.)
        patch -p1 -f -F 0 -d patching/files -i "$patch" >patching/log 2>&1 || {
            echo "build-qemu-esp32.sh: ${patch##*/} does not apply to the QEMU in $source (what patch made of it is left in $work/patching):" >&2
            cat patching/log >&2
            exit 1
        }
        # (What it names may be on other lines than it says, and is found
        # there. That is no error, but whoever has just put another source
        # here will want to look at the place.)
        if grep -q "^Hunk .*offset" patching/log; then
            echo "== ${patch##*/} applies, but not at the lines that it names:"
            cat patching/log
        fi
    done
    # From here on the copy is neither the one nor the other, and says so,
    # should this be cut short: it has no patches that anybody could name,
    # and all of these files are to be looked at again. (Each of the three
    # changes to what it says is a file renamed, which is done or is not.)
    mv patching/all src/.highball-patched
    rm -f src/.highball-patches
    while IFS= read -r file; do
        if [ ! -f "patching/files/$file" ]; then
            rm -f "src/$file"
        elif ! cmp -s "patching/files/$file" "src/$file"; then
            mkdir -p "src/$(dirname "$file")"
            cp "patching/files/$file" "src/$file"
        fi
    done <src/.highball-patched
    mv patching/now src/.highball-patched
    mv patches src/.highball-patches
fi
rm -rf patching patches

# The bridge: a device among QEMU's others, built wherever the ESP32
# machine is. (Copied only when it differs, so that nothing is compiled
# again for a file that has not changed. And after the patches, which may
# have put back the file that names it.)
cmp -s "$bridge" src/hw/xtensa/highball.c || cp -f "$bridge" src/hw/xtensa/highball.c
grep -q "highball.c" src/hw/xtensa/meson.build || cat >>src/hw/xtensa/meson.build <<'END'

# highball: an ESP32 in step with a breadboard.
xtensa_ss.add(when: 'CONFIG_XTENSA_ESP32', if_true: files('highball.c'))
END

# What is built is bound to its place, since it knows QEMU's own headers by
# their whole paths, and to the options that it was configured with. In a tree
# that was copied or moved with it, or with other options, it is begun anew.
[ "$(cat build/.highball-for 2>/dev/null)" = "$work $options" ] || rm -rf build
mkdir -p build
cd build
if [ ! -f build.ninja ]; then
    echo "== configuring"
    # (Not with OUT for its prefix: that gets into the text of a program as
    # it is, and a quote in it would be the end of that. The program looks
    # for its ROM from where it is itself.)
    # shellcheck disable=SC2086 # (a word for each option)
    ../src/configure $options --prefix="$work/installed" >configure.log 2>&1 9>&- || {
        echo "build-qemu-esp32.sh: QEMU's configure would not have it (the whole of what it said is in $work/build/configure.log):" >&2
        tail -30 configure.log >&2
        exit 1
    }
    echo "$work $options" >.highball-for
fi
echo "== building"
ninja ${HIGHBALL_JOBS:+-j"$HIGHBALL_JOBS"} qemu-system-xtensa >build.log 2>&1 9>&- || {
    echo "build-qemu-esp32.sh: QEMU did not build (the whole of what its build said is in $work/build/build.log):" >&2
    { grep -B2 -A12 "error" build.log || tail -20 build.log; } | tail -40 >&2
    exit 1
}

./qemu-system-xtensa -device help 2>/dev/null | grep -q highball-bridge || {
    echo "build-qemu-esp32.sh: the QEMU that was built has no highball-bridge in it" >&2
    exit 1
}
./qemu-system-xtensa -machine help 2>/dev/null | grep -q "^esp32 " || {
    echo "build-qemu-esp32.sh: the QEMU that was built has no esp32 machine in it" >&2
    exit 1
}

# put FILE WHERE: by way of a second name, so that nothing finds the half of
# it there; and not at all if it is the same.
put() {
    if ! cmp -s "$1" "$2"; then
        cp "$1" "$2.new"
        mv -f "$2.new" "$2"
    fi
}
# The ROM of the two processors, which the machine loads by these names
# from the share/qemu beside the bin that the program is in; then the
# program, which has to find them; and last what it was made from, which is
# what the copy has in it. Cut short before that, this is all done again.
for rom in esp32-v3-rom.bin esp32-v3-rom-app.bin; do
    put "../src/pc-bios/$rom" "$out/share/qemu/$rom"
done
put qemu-system-xtensa "$program"
record ../src/.highball-source ../src/hw/xtensa/highball.c <../src/.highball-patches >"$program.made-from.new"
mv "$program.made-from.new" "$program.made-from"
echo "== $work/src and $work/build, which it was built in, can be deleted"
echo "built $program ($("$program" --version | head -n 1))"
