#!/bin/sh
# Replaces third-party/qemu-esp32 with the source of one commit of
# Espressif's QEMU, the one that has an ESP32 in it: the tree of that commit
# as its makers publish it, with nothing added, removed or changed.
#
#   third-party/update-qemu-esp32.sh COMMIT
#
# COMMIT is a full commit id of https://github.com/espressif/qemu.git, and
# what is kept is what `git archive` makes of it: its tree, and nothing of
# its history. It is a copy and not a git submodule for the reason Spike
# is: this repository names its objects with SHA-256 and that one with
# SHA-1, which git will not mix.
#
# What that tree leaves to be downloaded while QEMU is built is not fetched
# here: third-party/qemu has the same three libraries in it, and
# third-party/build-qemu-esp32.sh takes them from there (and says so if a
# new commit ever wants others).
#
# Afterwards: build it with third-party/build-qemu-esp32.sh (by hand, since
# cargo build does not show what that script says of patches that apply, but
# not at the lines that they name), run the tests with no HIGHBALL_QEMU_ESP32
# set so that they use it, and commit third-party/. The pieces that join this
# QEMU to the board (crates/highball-cosim/qemu/esp32: a device and patches)
# are written against QEMU's insides, which change from one commit to the
# next.
set -eu
unset CDPATH # (with which cd would say where it goes)

QEMU=https://github.com/espressif/qemu.git

[ $# -eq 1 ] || { echo "usage: $0 COMMIT   (a full commit id of $QEMU)" >&2; exit 2; }
here=$(cd "$(dirname "$0")" && pwd)
# Beside where it is going, so that putting it there is a rename and not
# a hundred and fifty megabytes copied; gone again whatever happens.
work=$(mktemp -d "$here/.update-qemu-esp32.XXXXXX")
trap 'rm -rf "$work"' EXIT
trap 'exit 1' HUP INT TERM

# That one commit, without what came before it. (Said to be SHA-1, which is
# what the repository is: left to itself, git makes the kind of repository
# its configuration says, and here that may be SHA-256.)
echo "== fetching $1"
git init -q --object-format=sha1 "$work/git"
git -C "$work/git" fetch -q --depth 1 "$QEMU" "$1"
commit=$(git -C "$work/git" rev-parse "FETCH_HEAD^{commit}")
when=$(git -C "$work/git" log -1 --format=%ad --date=short "$commit")
# The release of QEMU that Espressif's work stands on is in the tree itself.
release=$(git -C "$work/git" show "$commit:VERSION")

# Unpacked somewhere else first: what is here goes only when the new one is
# whole.
echo "== unpacking"
mkdir "$work/qemu-esp32"
git -C "$work/git" archive "$commit" | tar -x -C "$work/qemu-esp32"
[ -f "$work/qemu-esp32/configure" ] && [ -f "$work/qemu-esp32/hw/xtensa/esp32.c" ] || {
    echo "update-qemu-esp32.sh: that does not unpack into a source tree of Espressif's QEMU" >&2
    exit 1
}
# (A pipe says nothing of its first half: so, is it all there, and every
# file as the commit has it? git can tell, given the tree to look at.)
git -C "$work/git" read-tree "$commit"
git --git-dir="$work/git/.git" --work-tree="$work/qemu-esp32" diff --quiet || {
    echo "update-qemu-esp32.sh: what was unpacked is not the tree of commit $commit" >&2
    exit 1
}

rm -rf "$here/qemu-esp32"
mv "$work/qemu-esp32" "$here/qemu-esp32"

echo "qemu-esp32 $commit $when $release $QEMU" >"$here/QEMU_ESP32_VERSION"
cat "$here/QEMU_ESP32_VERSION"

# This repository's .gitignore hides a part of that tree from git (the
# *.so files under linux-user/), and QEMU's own hides another (a *.patch
# under subprojects/): -f adds it all the same, so that what is kept is
# the whole of it.
echo "== staging (some ten thousand files)"
git -C "$here" add -A -f qemu-esp32 QEMU_ESP32_VERSION
echo "third-party/qemu-esp32 is now Espressif's QEMU $release at $commit; it is staged, not committed."
