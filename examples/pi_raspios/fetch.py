#!/usr/bin/env python3
"""Fetches Raspberry Pi OS for the pi_raspios example.

Raspberry Pi OS is not built here: it is the image its makers publish for
writing to a Pi's SD card. This downloads one release of it (the 64-bit
"Lite" one, which has no desktop), checks it against the checksum that is
published with it, unpacks it, and copies out of it the three files that a
Pi's own firmware would start it from.

    python3 examples/pi_raspios/fetch.py                # download, check, unpack
    python3 examples/pi_raspios/fetch.py FILE.img.xz    # from a file you have downloaded already
    python3 examples/pi_raspios/fetch.py --keep         # keep the compressed file as well

What it leaves in image/, beside this script (3 GB; the 530 MB that are
downloaded go again once they are unpacked, unless they are kept):

    raspios.img            the SD card: the release as it is, unpacked
    kernel8.img            the kernel               \\  copied from the card's
    bcm2711-rpi-4-b.dtb    its device tree           | first partition, where
    initramfs8             its first file system     | a Pi's firmware finds
    cmdline.txt            a real Pi's command line /  them

It takes Python 3.9 or newer and nothing else: the card's FAT partition is
read by this script itself. Run again, it does only what is still to do.

For another release, change RELEASE and SHA256 below (the checksum is in
the `.sha256` file beside the image on the download site). The script then
says what the new card's identifier is, which pi_raspios.py has in the
command line it boots with.
"""

import argparse
import hashlib
import lzma
import pathlib
import shutil
import struct
import sys
import urllib.request

RELEASE = "2026-12-24"
NAME = f"{RELEASE}-raspios-trixie-arm64-lite.img.xz"
URL = f"https://downloads.raspberrypi.com/raspios_lite_arm64/images/raspios_lite_arm64-{RELEASE}/{NAME}"
SHA256 = "32c714792587ada27dc9fb56fce9fe6f5232705d2321635ee6866078427e8e34"
# The card's identifier: its second partition, the system itself, is
# PARTUUID=<this>-02 to the kernel, and that is how the command line in
# pi_raspios.py names it.
DISK_ID = "22d631a0"

# What is copied off the card's first partition.
FILES = ("kernel8.img", "bcm2711-rpi-4-b.dtb", "initramfs8", "cmdline.txt")
CARD = "raspios.img"
# Written last, with what was fetched: there, the rest is whole.
DONE = "fetched"

HERE = pathlib.Path(__file__).resolve().parent
SECTOR = 512
MEGABYTE = 1 << 20


class Refused(Exception):
    """Something is not as it has to be; the message says what."""


def first_partition(card) -> tuple[int, str]:
    """Where the first partition of a card begins, in bytes, and the card's
    identifier. The partition has to be a FAT32 one, as a Pi's boot
    partition is."""
    card.seek(0)
    sector = card.read(SECTOR)
    if len(sector) < SECTOR or sector[510:512] != b"\x55\xaa":
        raise Refused("it has no partition table: this is not the image of a card")
    kind, start = sector[446 + 4], struct.unpack_from("<I", sector, 446 + 8)[0]
    if kind not in (0x0B, 0x0C) or start == 0:
        raise Refused(f"its first partition is not a FAT32 one (it is of type {kind:#04x})")
    return start * SECTOR, f"{struct.unpack_from('<I', sector, 440)[0]:08x}"


class Fat32:
    """The files of a FAT32 partition, to be read: no more of the format
    than that takes."""

    def __init__(self, card, offset: int) -> None:
        self.card, self.offset = card, offset
        card.seek(offset)
        boot = card.read(SECTOR)
        if len(boot) < SECTOR or boot[510:512] != b"\x55\xaa":
            raise Refused("its first partition has no file system on it")
        self.sector, per_cluster, reserved, fats = struct.unpack_from("<HBHB", boot, 11)
        fat_sectors, self.root = struct.unpack_from("<I", boot, 36)[0], struct.unpack_from("<I", boot, 44)[0]
        if self.sector not in (512, 1024, 2048, 4096) or per_cluster == 0 or fats == 0 or fat_sectors == 0:
            raise Refused("its first partition is not a FAT32 file system")
        self.cluster = self.sector * per_cluster
        self.table = offset + reserved * self.sector
        self.data = self.table + fats * fat_sectors * self.sector
        self.entries = fat_sectors * self.sector // 4

    def chain(self, cluster: int) -> list[int]:
        """The clusters of a file, from its first one on."""
        found: list[int] = []
        while 2 <= cluster < 0x0FFFFFF8:
            if cluster >= self.entries or len(found) > self.entries:
                raise Refused("its file system is damaged (a file's clusters lead nowhere)")
            found.append(cluster)
            self.card.seek(self.table + cluster * 4)
            cluster = struct.unpack("<I", self.card.read(4))[0] & 0x0FFFFFFF
        return found

    def contents(self, cluster: int, size: int | None = None) -> bytes:
        """What is in the clusters from `cluster` on: `size` bytes of it, or
        all of it for a directory, which has no size."""
        pieces = []
        for at in self.chain(cluster):
            self.card.seek(self.data + (at - 2) * self.cluster)
            pieces.append(self.card.read(self.cluster))
        whole = b"".join(pieces)
        if size is not None and len(whole) < size:
            raise Refused("its file system is damaged (a file is shorter than it says)")
        return whole if size is None else whole[:size]

    def listing(self, cluster: int) -> dict[str, tuple[int, int, bool]]:
        """What a directory holds: for each name, in lower case, its first
        cluster, its size and whether it is a directory itself."""
        names: dict[str, tuple[int, int, bool]] = {}
        long: list[str] = []
        directory = self.contents(cluster)
        for at in range(0, len(directory) - 31, 32):
            entry = directory[at : at + 32]
            if entry[0] == 0x00:  # nothing from here on
                break
            attributes = entry[11]
            if entry[0] == 0xE5:  # deleted
                long = []
            elif attributes & 0x3F == 0x0F:  # a piece of a long name, the last piece first
                piece = entry[1:11] + entry[14:26] + entry[28:32]
                long.insert(0, piece.decode("utf-16-le", "replace").split("\x00")[0])
            elif attributes & 0x08:  # the volume's label
                long = []
            else:
                base, extension = entry[0:8].decode("latin-1").rstrip(), entry[8:11].decode("latin-1").rstrip()
                short = f"{base}.{extension}" if extension else base
                first = struct.unpack_from("<H", entry, 20)[0] << 16 | struct.unpack_from("<H", entry, 26)[0]
                size = struct.unpack_from("<I", entry, 28)[0]
                names[("".join(long) or short).lower()] = (first, size, bool(attributes & 0x10))
                long = []
        return names

    def read(self, path: str) -> bytes:
        """The contents of the file at `path`, from the partition's top."""
        *directories, name = path.lower().split("/")
        cluster = self.root
        for directory in directories:
            inside = self.listing(cluster)
            if directory not in inside or not inside[directory][2]:
                raise Refused(f"there is no directory {directory} on its first partition")
            cluster = inside[directory][0]
        inside = self.listing(cluster)
        if name not in inside or inside[name][2]:
            raise Refused(f"there is no file {path} on its first partition")
        first, size, _ = inside[name]
        return self.contents(first, size)


def checksum(path: pathlib.Path) -> str:
    digest = hashlib.sha256()
    with open(path, "rb") as file:
        while piece := file.read(4 * MEGABYTE):
            digest.update(piece)
    return digest.hexdigest()


def progress(what: str, done: int, total: int, said: list[int]) -> None:
    """Say how far something has got, every tenth of the way."""
    tenth = done * 10 // total if total else 0
    if tenth > said[0]:
        said[0] = tenth
        print(f"  {what}: {tenth * 10}% ({done // MEGABYTE} MB)", flush=True)


def download(url: str, to: pathlib.Path) -> None:
    partial = to.with_name(to.name + ".part")
    print(f"downloading {url}")
    with urllib.request.urlopen(url, timeout=60) as reply, open(partial, "wb") as file:
        total, done, said = int(reply.headers.get("Content-Length") or 0), 0, [0]
        while piece := reply.read(MEGABYTE):
            file.write(piece)
            done += len(piece)
            progress("downloaded", done, total, said)
    partial.replace(to)


def unpack(compressed: pathlib.Path, to: pathlib.Path) -> None:
    partial = to.with_name(to.name + ".part")
    print(f"unpacking {compressed.name}")
    total, done, said = compressed.stat().st_size, 0, [0]
    unpacker = lzma.LZMADecompressor()
    with open(compressed, "rb") as packed, open(partial, "wb") as file:
        while piece := packed.read(MEGABYTE):
            file.write(unpacker.decompress(piece))
            done += len(piece)
            progress("unpacked", done, total, said)
        if not unpacker.eof:
            raise Refused(f"{compressed} ends before the image in it does")
    partial.replace(to)


def fetch(image: pathlib.Path, given: pathlib.Path | None, keep: bool) -> None:
    stamp = f"{URL}\n{SHA256}\n"
    done = image / DONE
    if done.is_file() and done.read_text() == stamp and all((image / name).is_file() for name in (CARD, *FILES)):
        print(f"{image} has it all already ({RELEASE})")
        return
    image.mkdir(parents=True, exist_ok=True)
    done.unlink(missing_ok=True)
    for left in image.glob("*.part"):
        left.unlink()

    card = image / CARD
    compressed = given or image / NAME
    if not compressed.is_file():
        free = shutil.disk_usage(image).free
        if free < 4 << 30:
            raise Refused(f"{image} has {free >> 30} GB of room, and this takes 4")
        download(URL, compressed)
    print(f"checking {compressed.name}")
    found = checksum(compressed)
    if found != SHA256:
        raise Refused(
            f"{compressed} is not the file that was expected: its checksum is\n  {found}, not\n  {SHA256}\n"
            + ("" if given else "(Delete it to download it again.)")
        )
    unpack(compressed, card)
    if not given and not keep:
        compressed.unlink()

    with open(card, "rb") as file:
        try:
            offset, identifier = first_partition(file)
            boot = Fat32(file, offset)
            for name in FILES:
                (image / name).write_bytes(boot.read(name))
                print(f"  {name}: {(image / name).stat().st_size} bytes")
        except Refused as why:
            raise Refused(f"{card}: {why}") from None
    if identifier != DISK_ID:
        print(
            f"\nThis card's identifier is {identifier}, where {DISK_ID} was expected: it is another release.\n"
            f"The command line in pi_raspios.py has to say root=PARTUUID={identifier}-02 for it."
        )
    done.write_text(stamp)
    print(f"\nRaspberry Pi OS ({RELEASE}) is in {image}. Next:\n")
    print(f"  highball serve {HERE / 'pi_raspios.json'}")
    print(f"  uv run python {HERE / 'pi_raspios.py'}")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("file", nargs="?", type=pathlib.Path, help=f"{NAME}, if it has been downloaded already")
    parser.add_argument("--keep", action="store_true", help="keep the compressed file that is downloaded")
    args = parser.parse_args()
    if args.file is not None and not args.file.is_file():
        sys.exit(f"fetch.py: there is no {args.file}")
    try:
        fetch(HERE / "image", args.file, args.keep)
    except Refused as why:
        sys.exit(f"fetch.py: {why}")
    except OSError as why:
        sys.exit(f"fetch.py: {why}")
    except lzma.LZMAError as why:
        sys.exit(f"fetch.py: the compressed file is damaged ({why})")


if __name__ == "__main__":
    main()
