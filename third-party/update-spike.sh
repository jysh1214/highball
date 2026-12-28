#!/bin/sh
# Replaces third-party/spike with the source of one commit of Spike, and of
# the soft-float library that this commit of Spike names as its submodule.
#
#   third-party/update-spike.sh COMMIT
#
# The two trees are copied as they are upstream, without their history.
# They are a copy rather than git submodules because this repository uses
# SHA-256 object names and those two use SHA-1, which git will not mix.
#
# Afterwards: build (cargo build makes the new Spike), run the tests with
# no HIGHBALL_SPIKE set so that they use it, and commit third-party/.
set -eu

SPIKE=https://github.com/riscv-software-src/riscv-isa-sim.git
SOFTFLOAT=berkeley-softfloat-3

[ $# -eq 1 ] || { echo "usage: $0 COMMIT   (a full commit id of $SPIKE)" >&2; exit 2; }
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# fetch URL COMMIT DIR: that one commit of the repository, into DIR.
# (Said to be SHA-1, which is what both are: left to itself, git makes the
# kind of repository its configuration says, and here that may be SHA-256.)
fetch() {
    git init -q --object-format=sha1 "$3"
    git -C "$3" fetch -q --depth 1 "$1" "$2"
}

fetch "$SPIKE" "$1" "$work/spike"
spike=$(git -C "$work/spike" rev-parse FETCH_HEAD)
when=$(git -C "$work/spike" log -1 --format=%ad --date=short FETCH_HEAD)
# The commit of the soft-float library is in Spike's tree, and where to
# get it in Spike's .gitmodules.
softfloat=$(git -C "$work/spike" ls-tree FETCH_HEAD "$SOFTFLOAT" | awk '{print $3}')
url=$(git -C "$work/spike" show "FETCH_HEAD:.gitmodules" | sed -n 's/^[[:space:]]*url = //p')
fetch "$url" "$softfloat" "$work/softfloat"

rm -rf "$here/spike"
mkdir -p "$here/spike"
git -C "$work/spike" archive FETCH_HEAD | tar -x -C "$here/spike"
git -C "$work/softfloat" archive FETCH_HEAD | tar -x -C "$here/spike/$SOFTFLOAT"

cat >"$here/SPIKE_VERSION" <<END
spike $spike $when $SPIKE
$SOFTFLOAT $softfloat $url
END
cat "$here/SPIKE_VERSION"

# Spike's own .gitignore hides part of the soft-float library from git:
# -f adds it all the same, so that what is kept is the whole of both.
git -C "$here" add -A -f spike SPIKE_VERSION
echo "third-party/spike is now Spike $spike; it is staged, not committed."
