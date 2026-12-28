#!/bin/sh
# Replaces third-party/qemu with the source of one release of QEMU: the
# release as its makers publish it, unpacked, with nothing added, removed
# or changed. And beside it what a release leaves to be downloaded while
# QEMU is built, so that building it downloads nothing:
#
#   third-party/dtc             the device tree library, at the commit that
#                               the release names (subprojects/dtc.wrap)
#   third-party/python-wheels   two Python packages that QEMU's configure
#                               wants in the environment it makes for
#                               itself, and fetches where Python has not
#                               got them: setuptools and wheel
#
#   third-party/update-qemu.sh VERSION SHA256 [TARBALL]
#
# VERSION is a release (11.2.0) and SHA256 the checksum of its
# qemu-VERSION.tar.xz: nothing else is unpacked here, wherever the file came
# from. It is downloaded from https://download.qemu.org/ unless TARBALL
# names one that is already there.
#
# They are copies and not git submodules for the reason Spike is: this
# repository names its objects with SHA-256 and those with SHA-1.
#
# Afterwards: build (cargo build makes the new QEMU), run the tests with no
# HIGHBALL_QEMU set so that they use it, and commit third-party/. The piece
# that joins QEMU to the board (crates/highball-cosim/qemu/bridge.c) is
# written against QEMU's insides, which change from release to release.
set -eu

[ $# -eq 2 ] || [ $# -eq 3 ] || {
    echo "usage: $0 VERSION SHA256 [TARBALL]   (a release of QEMU, like 11.2.0, and its checksum)" >&2
    exit 2
}
version=$1
sha256=$2
url=https://download.qemu.org/qemu-$version.tar.xz
# The two Python packages, as PyPI has them: name, version, checksum, where.
# (Newer ones of `wheel` want a further package; this one wants nothing.)
wheels="
setuptools 84.2.1 ca140b45d5325a9478f880e351484f62fef15f336462e449ca0c03c873d589c2 https://files.pythonhosted.org/packages/ef/55/6dc6d6bb953bdfc52519a0059592c52b6e3b8ad51cf8256dffceb55b0610/setuptools-84.2.1-py3-none-any.whl
wheel 0.45.1 708e7481cc80179af0e556bbf0cc00b8444c7321e2700b8d8580231d13017248 https://files.pythonhosted.org/packages/0b/2c/87f3254fd8ffd29e4c02732eee68a83a1d3c346ae39bc6822dcbcb697f2b/wheel-0.45.1-py3-none-any.whl
"
here=$(cd "$(dirname "$0")" && pwd)
# Beside where it is going, so that putting it there is a rename and not a
# gigabyte copied; gone again whatever happens.
work=$(mktemp -d "$here/.update-qemu.XXXXXX")
trap 'rm -rf "$work"' EXIT

if [ $# -eq 3 ]; then
    tarball=$3
    [ -f "$tarball" ] || { echo "update-qemu.sh: there is no $tarball" >&2; exit 1; }
else
    tarball=$work/qemu-$version.tar.xz
    echo "== downloading $url"
    curl -fL --retry 3 -o "$tarball" "$url"
fi
found=$(sha256sum "$tarball" | cut -d' ' -f1)
[ "$found" = "$sha256" ] || {
    echo "update-qemu.sh: $tarball is not the file that was expected: its checksum is" >&2
    echo "  $found, not" >&2
    echo "  $sha256" >&2
    exit 1
}

# Unpacked somewhere else first: what is here goes only when the new one is
# whole.
echo "== unpacking"
mkdir "$work/qemu"
tar -xf "$tarball" -C "$work/qemu" --strip-components=1
[ -f "$work/qemu/configure" ] && [ -f "$work/qemu/VERSION" ] || {
    echo "update-qemu.sh: that does not unpack into a source tree of QEMU" >&2
    exit 1
}

# The device tree library: QEMU's build (meson) would fetch it from where
# this file of the release says, at the commit it says. Asked for by that
# name, it is that commit or nothing. (A repository of the SHA-1 kind, which
# is what it is: left to itself git makes the kind its configuration says.)
wrap=$work/qemu/subprojects/dtc.wrap
dtc_url=$(sed -n 's/^url *= *//p' "$wrap")
dtc=$(sed -n 's/^revision *= *//p' "$wrap")
[ -n "$dtc_url" ] && [ -n "$dtc" ] || {
    echo "update-qemu.sh: $wrap does not say where the device tree library is" >&2
    exit 1
}
echo "== fetching dtc $dtc"
git init -q --object-format=sha1 "$work/dtc.git"
git -C "$work/dtc.git" fetch -q --depth 1 "$dtc_url" "$dtc"
[ "$(git -C "$work/dtc.git" rev-parse FETCH_HEAD)" = "$dtc" ] || {
    echo "update-qemu.sh: $dtc_url did not give commit $dtc" >&2
    exit 1
}
mkdir "$work/dtc"
git -C "$work/dtc.git" archive FETCH_HEAD | tar -x -C "$work/dtc"
[ -f "$work/dtc/meson.build" ] && [ -d "$work/dtc/libfdt" ] || {
    echo "update-qemu.sh: what came from $dtc_url is not the device tree library" >&2
    exit 1
}


echo "== fetching setuptools and wheel"
mkdir "$work/python-wheels"
echo "$wheels" | while read -r name wheel_version wheel_sha256 wheel_url; do
    [ -n "$name" ] || continue
    file=$work/python-wheels/${wheel_url##*/}
    curl -fsSL --retry 3 -o "$file" "$wheel_url"
    [ "$(sha256sum "$file" | cut -d' ' -f1)" = "$wheel_sha256" ] || {
        echo "update-qemu.sh: $wheel_url is not the file that was expected (wrong checksum)" >&2
        rm -f "$file"
        exit 1
    }
done
[ "$(ls "$work/python-wheels" | wc -l)" -eq 2 ] || {
    echo "update-qemu.sh: setuptools and wheel could not be fetched" >&2
    exit 1
}

rm -rf "$here/qemu" "$here/dtc" "$here/python-wheels"
mv "$work/qemu" "$here/qemu"
mv "$work/dtc" "$here/dtc"
mv "$work/python-wheels" "$here/python-wheels"

{
    echo "qemu $version $sha256 $url"
    echo "dtc $dtc $dtc_url"
    echo "$wheels" | sed '/^$/d'
} >"$here/QEMU_VERSION"
cat "$here/QEMU_VERSION"

# QEMU's own .gitignore files, and those of what it carries along, hide
# parts of the release from git (the libraries under subprojects/, for one):
# -f adds it all the same, so that what is kept is the whole of it.
echo "== staging (some sixty thousand files: this takes a minute)"
git -C "$here" add -A -f qemu dtc python-wheels QEMU_VERSION
echo "third-party/qemu is now QEMU $version, with dtc and python-wheels beside it; they are staged, not committed."
