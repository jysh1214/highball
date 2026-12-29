#!/bin/sh
# Builds the program in main/ with ESP-IDF, and leaves what the flash of an
# ESP32 holds once the program has been written to it:
#
#   flash.bin   the whole flash, 4 MB: ESP-IDF's bootloader at 0x1000, the
#               table of partitions at 0x8000, the program at 0x10000, and
#               0xff wherever nothing is, as in flash that has been erased
#
#   ./build.sh [WORK]
#
# flash.bin lands next to this script, which is where the esp32_idf example
# looks for it. Everything else a build makes goes into WORK (default:
# build/ here; 85 MB), which can be deleted afterwards. The same sources and
# the same ESP-IDF give the same flash.bin, byte for byte (sdkconfig.defaults
# says how).
#
# Needs ESP-IDF v6.1.1, set up for the ESP32, with cmake and ninja, and
# python3. It is taken from where IDF_PATH says, or from
# ~/modules/esp-idf/6.1.1; its own tools from where IDF_TOOLS_PATH says, or
# from .espressif inside it, or from ~/.espressif, which is where ESP-IDF
# puts them itself. Takes ten seconds on a fast machine.
#
# To set ESP-IDF up for this and nothing more (2 GB, a few minutes):
#
#   git clone --depth 1 --branch v6.1.1 https://github.com/espressif/esp-idf.git ~/modules/esp-idf/6.1.1
#   cd ~/modules/esp-idf/6.1.1
#   git submodule update --init --depth 1 components/heap/tlsf components/mbedtls/mbedtls \
#       components/bootloader/subproject/components/micro-ecc/micro-ecc
#   export IDF_TOOLS_PATH=$PWD/.espressif
#   ./install.sh esp32                           # its compiler, and its Python packages
#   python3 tools/idf_tools.py install cmake     # where there is no cmake already
set -eu

IDF=6.1.1
# The parts of ESP-IDF that are kept in repositories of their own, of which
# this program and its bootloader need three.
SUBMODULES="components/heap/tlsf components/mbedtls/mbedtls components/bootloader/subproject/components/micro-ecc/micro-ecc"

here=$(cd "$(dirname "$0")" && pwd)
work=${1:-$here/build}
idf=${IDF_PATH:-$HOME/modules/esp-idf/$IDF}

[ -f "$idf/tools/idf.py" ] || {
    echo "build.sh: there is no ESP-IDF in $idf. This takes ESP-IDF v$IDF, set up for the ESP32:" >&2
    echo "the comment at the top of $0 says how to put it in ~/modules/esp-idf/$IDF." >&2
    echo "One that is somewhere else is named with IDF_PATH." >&2
    exit 1
}
idf=$(cd "$idf" && pwd)
found=$(sed -n 's/^set(IDF_VERSION_[A-Z]* \([0-9]*\))$/\1/p' "$idf/tools/cmake/version.cmake" | tr '\n' . | sed 's/\.$//')
[ "$found" = "$IDF" ] || echo "build.sh: $idf is ESP-IDF v$found, and this was written for v$IDF: it may not build, or not the same" >&2

export IDF_PATH="$idf"
# An ESP-IDF set up as above has its tools inside itself, and of its
# submodules only the three this needs: its build is told not to go and
# fetch the others, which it would do by itself.
if [ -d "$idf/.espressif" ]; then
    export IDF_TOOLS_PATH="${IDF_TOOLS_PATH:-$idf/.espressif}"
    export IDF_SKIP_CHECK_SUBMODULES=1
    for submodule in $SUBMODULES; do
        [ -n "$(ls -A "$idf/$submodule" 2>/dev/null)" ] || {
            echo "build.sh: $idf has nothing in $submodule; run" >&2
            echo "    git -C $idf submodule update --init --depth 1 $SUBMODULES" >&2
            exit 1
        }
    done
fi
# The program is all there is to this project: ESP-IDF's component manager,
# which would ask its registry on the network what else to fetch, is left
# out of it.
export IDF_COMPONENT_MANAGER=0

mkdir -p "$work"
# From the root, whatever it was given as: ESP-IDF's tools are run from
# inside other directories.
work=$(cd "$work" && pwd)

command -v python3 >/dev/null || {
    echo "build.sh: python3 is not on the PATH, and ESP-IDF's tools are run with it" >&2
    exit 1
}
# Where ESP-IDF's compiler, its cmake and its Python are: it says so itself.
# (What it writes down for undoing this is put into WORK, not into /tmp.)
environment=$(TMPDIR="$work" python3 "$idf/tools/idf_tools.py" export --format shell) || environment=
eval "$environment"
# Its Python is one of its own, with the packages its build needs.
[ -n "$environment" ] && [ -x "${IDF_PYTHON_ENV_PATH:-/nowhere}/bin/python" ] || {
    echo "build.sh: the ESP-IDF in $idf has not got its tools; run $idf/install.sh esp32" >&2
    echo "(with IDF_TOOLS_PATH set to where they are to go, if that is not ~/.espressif)" >&2
    exit 1
}
python=$IDF_PYTHON_ENV_PATH/bin/python
for tool in cmake ninja; do
    command -v "$tool" >/dev/null || {
        echo "build.sh: $tool is not on the PATH; ESP-IDF installs its own with" >&2
        echo "    python3 $idf/tools/idf_tools.py install $tool" >&2
        exit 1
    }
done

echo "== ESP-IDF v$found in $idf"
# The settings are made anew from sdkconfig.defaults every time: ESP-IDF
# would otherwise keep the ones it made first, whatever that file says now.
# Where they come out the same, nothing is compiled again for it.
rm -f "$work/sdkconfig"
cd "$here"
"$python" "$idf/tools/idf.py" -B "$work" -D SDKCONFIG="$work/sdkconfig" build >"$work/build.log" 2>&1 || {
    # What went wrong is in the middle of what a build on many processors
    # says, not at its end.
    if grep -q -e 'error:' -e 'CMake Error' "$work/build.log"; then
        grep -A 4 -e 'error:' -e 'CMake Error' "$work/build.log" | head -30 >&2
    else
        tail -20 "$work/build.log" >&2
    fi
    echo "build.sh: the build failed; all of what it said is in $work/build.log" >&2
    exit 1
}
# A setting that this ESP-IDF does not know, or that depends on something
# missing, is dropped without a word: make sure every one that was asked
# for made it.
sed -n 's/^\(CONFIG_[A-Za-z0-9_]*=.*\)$/\1/p' "$here/sdkconfig.defaults" | while read -r option; do
    grep -qxF "$option" "$work/sdkconfig" || {
        echo "build.sh: ESP-IDF's configuration did not keep $option" >&2
        exit 1
    }
done

echo "== flash.bin"
# The three pieces at their places in one file as long as the flash, as
# `esptool write-flash` would leave them on a board: flash_args, which the
# build wrote, names them.
(cd "$work" && "$python" -m esptool --chip esp32 merge-bin --output "$work/flash.bin" --pad-to-size 4MB @flash_args) >>"$work/build.log" 2>&1 || {
    tail -5 "$work/build.log" >&2
    exit 1
}
mv "$work/flash.bin" "$here/flash.bin"

ls -l "$here/flash.bin"
