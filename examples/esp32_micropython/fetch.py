#!/usr/bin/env python3
"""Fetches MicroPython for the esp32_micropython example.

MicroPython is not built here: it is the firmware its makers publish for
writing to the flash of an ESP32. This downloads one release of it (the one
they call ESP32_GENERIC, for a plain board with an ESP32 module on it, as an
ESP32-DevKitC is), checks it against the checksum below, and leaves it
beside this script.

    python3 examples/esp32_micropython/fetch.py            # download and check
    python3 examples/esp32_micropython/fetch.py FILE.bin   # from a file you have downloaded already

What it leaves in image/, beside this script (1.8 MB):

    micropython.bin    the release as it is: what esptool would write to a
                       board's flash from 0x1000 on (a bootloader, a table
                       of partitions, MicroPython itself)

It takes Python 3.10 or newer and nothing else. Run again, it does only
what is still to do.

MicroPython's makers publish no checksum with a release. The one below is
of the file as it was on 29 December 2026: a file that has changed since is
refused. For another release, change RELEASE, BUILT and SHA256 below
(`sha256sum` of the new file gives the last). What the example types, and
what it waits for, was tried with this release.
"""

import argparse
import hashlib
import pathlib
import shutil
import struct
import sys
import urllib.request

RELEASE = "v1.29.0"
# The day it was built, which is in the file's name and in MicroPython's
# first line.
BUILT = "2026-08-24"
NAME = f"ESP32_GENERIC-{BUILT.replace('-', '')}-{RELEASE}.bin"
URL = f"https://micropython.org/resources/firmware/{NAME}"
SHA256 = "e67ad6015a0a504c1fec9aa9bbf589d0432ed28e62546f4f8dd8a147f8bd95f6"
# What this release says when it starts, before its prompt: the line the
# example knows it by.
BANNER = f"MicroPython {RELEASE} on {BUILT}; Generic ESP32 module with ESP32"

IMAGE = "micropython.bin"
# Written last, with what was fetched: there, the image is whole.
DONE = "fetched"

HERE = pathlib.Path(__file__).resolve().parent
MEGABYTE = 1 << 20

# Where the release goes in a board's flash, and where the flash has its
# table of partitions: the file begins at the first and reaches past the
# second.
STARTS_AT = 0x1000
TABLE_AT = 0x8000
# What an ESP32's ROM wants in the first byte of what it loads, and how the
# table's entries begin.
IMAGE_MAGIC = 0xE9
ENTRY_MAGIC = b"\xaa\x50"
# The chips that images are made for, by the number in the image's header.
ESP32 = 0
# The flash an image was made for, by the upper half of its fourth byte.
FLASH_MEGABYTES = {0: 1, 1: 2, 2: 4, 3: 8, 4: 16}


class Refused(Exception):
    """Something is not as it has to be; the message says what."""


def flash_megabytes(image: bytes) -> int:
    """How big a flash an image was made for, in megabytes. It has to be
    what a release for a whole flash is: a bootloader for an ESP32 that
    goes at 0x1000, with the table of partitions after it."""
    if len(image) < 24 or image[0] != IMAGE_MAGIC:
        raise Refused("it does not begin as an image for an ESP32 does: this is not a release for a board's flash")
    chip = struct.unpack_from("<H", image, 12)[0]
    if chip != ESP32:
        raise Refused(f"it is for another chip than the ESP32 (number {chip} in its header): take the ESP32_GENERIC one")
    table = TABLE_AT - STARTS_AT
    if image[table : table + 2] != ENTRY_MAGIC:
        raise Refused("it has no table of partitions: this is a part of a release (take the .bin, not the .app-bin)")
    size = image[3] >> 4
    if size not in FLASH_MEGABYTES:
        raise Refused(f"it does not say how big a flash it is for (size {size} in its header)")
    return FLASH_MEGABYTES[size]


def checksum(path: pathlib.Path) -> str:
    digest = hashlib.sha256()
    with open(path, "rb") as file:
        while piece := file.read(MEGABYTE):
            digest.update(piece)
    return digest.hexdigest()


def download(url: str, to: pathlib.Path) -> None:
    partial = to.with_name(to.name + ".part")
    print(f"downloading {url}")
    with urllib.request.urlopen(url, timeout=60) as reply, open(partial, "wb") as file:
        shutil.copyfileobj(reply, file)
    partial.replace(to)


def fetch(image: pathlib.Path, given: pathlib.Path | None) -> None:
    stamp = f"{URL}\n{SHA256}\n"
    done = image / DONE
    if done.is_file() and done.read_text() == stamp and (image / IMAGE).is_file():
        print(f"{image} has it already ({RELEASE})")
        return
    image.mkdir(parents=True, exist_ok=True)
    done.unlink(missing_ok=True)
    for left in image.glob("*.part"):
        left.unlink()

    release = given or image / NAME
    if not release.is_file():
        download(URL, release)
    print(f"checking {release.name}")
    found = checksum(release)
    if found != SHA256:
        raise Refused(
            f"{release} is not the file that was expected: its checksum is\n  {found}, not\n  {SHA256}\n"
            + ("" if given else "(Delete it to download it again.)")
        )
    try:
        megabytes = flash_megabytes(release.read_bytes())
    except Refused as why:
        raise Refused(f"{release}: {why}") from None
    if given:
        shutil.copyfile(release, image / IMAGE)
    else:
        release.replace(image / IMAGE)
    print(f"  {IMAGE}: {(image / IMAGE).stat().st_size} bytes, for an ESP32 with {megabytes} MB of flash")
    done.write_text(stamp)
    print(f"\nMicroPython ({RELEASE}) is in {image}. Next:\n")
    print(f"  highball serve {HERE / 'esp32_micropython.json'}")
    print(f"  uv run python {HERE / 'esp32_micropython.py'}")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("file", nargs="?", type=pathlib.Path, help=f"{NAME}, if it has been downloaded already")
    args = parser.parse_args()
    if args.file is not None and not args.file.is_file():
        sys.exit(f"fetch.py: there is no {args.file}")
    try:
        fetch(HERE / "image", args.file)
    except Refused as why:
        sys.exit(f"fetch.py: {why}")
    except OSError as why:
        sys.exit(f"fetch.py: {why}")


if __name__ == "__main__":
    main()
