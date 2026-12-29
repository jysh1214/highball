"""The scripts that fetch what an example runs, on files made up here.

examples/pi_raspios/fetch.py fetches three gigabytes of Raspberry Pi OS,
which no test does. What it does with them once they are there is tried on
a card of a few kilobytes: one with a partition table and a FAT32
partition, written out below field by field, as the formats' descriptions
have them.

examples/esp32_micropython/fetch.py fetches MicroPython for an ESP32. That
is two megabytes, and no test asks the network for those either: the
script is tried on a release of thirty kilobytes, made up the same way,
and its download on a file of this machine.
"""

import hashlib
import io
import lzma
import pathlib
import runpy
import struct
import urllib.request

import pytest

import machines

SCRIPT = machines.EXAMPLES / "pi_raspios" / "fetch.py"
SECTOR = 512
# Where the partition begins on the card, in sectors, and what is in it:
# two sectors before the table of clusters, which takes one, and then the
# clusters themselves, a sector each. A real one is a thousand times the
# size and the same in every other way.
START, RESERVED, TABLE = 8, 2, 1
END_OF_CHAIN = 0x0FFFFFFF


def short_name(name: str) -> tuple[bytes, int]:
    """A name as eleven bytes of 8.3, and the two bits that say whether its
    halves are to be read in lower case."""
    base, _, extension = name.partition(".")
    case = (0x08 if base.islower() else 0) | (0x10 if extension.islower() else 0)
    return base.upper().ljust(8).encode("ascii") + extension.upper().ljust(3).encode("ascii"), case


def entry(short: bytes, attributes: int, cluster: int, size: int, case: int = 0) -> bytes:
    return struct.pack("<11sBB7xH4xHI", short, attributes, case, cluster >> 16, cluster & 0xFFFF, size)


def long_name(name: str, short: bytes) -> bytes:
    """The entries that carry a name too long, or too mixed, for 8.3: in
    pieces of thirteen characters, the last piece first, each with the
    checksum of the short name it belongs to."""
    checksum = 0
    for byte in short:
        checksum = ((checksum >> 1) | (checksum << 7 & 0x80)) + byte & 0xFF
    units = name.encode("utf-16-le") + b"\x00\x00"
    units += b"\xff" * (-len(units) % 26)
    pieces = [units[at : at + 26] for at in range(0, len(units), 26)]
    entries = b""
    for number in range(len(pieces), 0, -1):
        piece = pieces[number - 1]
        last = 0x40 if number == len(pieces) else 0
        entries += struct.pack("<B10sBBB12sH4s", number | last, piece[:10], 0x0F, 0, checksum, piece[10:22], 0, piece[22:])
    return entries


class Card:
    """A card being made up: clusters handed out, files put in them."""

    def __init__(self) -> None:
        self.clusters: dict[int, bytes] = {}
        self.next: dict[int, int] = {}

    def put(self, data: bytes, clusters: list[int]) -> int:
        """Put `data` in these clusters, in this order; its first cluster."""
        assert len(data) <= len(clusters) * SECTOR and not set(clusters) & set(self.clusters)
        for n, cluster in enumerate(clusters):
            self.clusters[cluster] = data[n * SECTOR : (n + 1) * SECTOR].ljust(SECTOR, b"\x00")
            self.next[cluster] = clusters[n + 1] if n + 1 < len(clusters) else END_OF_CHAIN
        return clusters[0]

    def image(self, root: int, identifier: int = 0x1234ABCD, kind: int = 0x0C) -> bytes:
        count = max(self.clusters) + 1
        table = struct.pack("<II", 0x0FFFFFF8, END_OF_CHAIN) + b"".join(
            struct.pack("<I", self.next.get(cluster, 0)) for cluster in range(2, count)
        )
        assert len(table) <= TABLE * SECTOR
        boot = bytearray(SECTOR)
        struct.pack_into("<HBHB", boot, 11, SECTOR, 1, RESERVED, 1)
        struct.pack_into("<I", boot, 36, TABLE)
        struct.pack_into("<I", boot, 44, root)
        boot[510:512] = b"\x55\xaa"
        partition = bytes(boot) + bytes(SECTOR * (RESERVED - 1)) + table.ljust(TABLE * SECTOR, b"\x00")
        partition += b"".join(self.clusters.get(cluster, bytes(SECTOR)) for cluster in range(2, count))
        first = bytearray(SECTOR)
        struct.pack_into("<I", first, 440, identifier)
        struct.pack_into("<B3xB3xII", first, 446, 0, kind, START, len(partition) // SECTOR)
        first[510:512] = b"\x55\xaa"
        return bytes(first) + bytes(SECTOR * (START - 1)) + partition


# What a Pi's boot partition has that the script wants, each in a way of
# its own: a name that fits 8.3 in lower case, one with a long name and
# more than one cluster, out of order, one long name without a dot, and a
# short one. With things around them that it has to pass over.
KERNEL = bytes(range(256)) * 5 + b"the end of the kernel"
TREE = b"\xd0\x0d\xfe\xed" + b"a device tree" * 30
INITRAMFS = b"070701" + b"cpio" * 300
COMMAND = b"console=serial0,115200 console=tty1 root=PARTUUID=1234abcd-02 rootwait\n"
OVERLAY = b"an overlay"


def boot_card(**options) -> bytes:
    card = Card()
    files = {
        "kernel8.img": card.put(KERNEL, [9, 4, 11]),
        "bcm2711-rpi-4-b.dtb": card.put(TREE, [5]),
        "initramfs8": card.put(INITRAMFS, [12, 13, 6]),
        "cmdline.txt": card.put(COMMAND, [7]),
    }
    inside = long_name("disable-bt.dtbo", b"DISABL~1DTB") + entry(b"DISABL~1DTB", 0x20, card.put(OVERLAY, [8]), len(OVERLAY))
    overlays = card.put(inside, [10])

    directory = entry(b"bootfs     ", 0x08, 0, 0)  # the volume's label
    directory += b"\xe5" + entry(b"GONE    TXT", 0x20, 99, 5)[1:]  # a file that was deleted
    for name, data in (("kernel8.img", KERNEL), ("cmdline.txt", COMMAND)):
        short, case = short_name(name)
        directory += entry(short, 0x20, files[name], len(data), case)
    directory += entry(b"OVERLAYS   ", 0x10, overlays, 0, 0x08)
    # More than a cluster of directory, so that it goes on in another.
    for n in range(12):
        directory += entry(f"FILL{n:04}BIN".encode(), 0x20, 0, 0)
    directory += long_name("bcm2711-rpi-4-b.dtb", b"BCM271~1DTB") + entry(b"BCM271~1DTB", 0x20, files["bcm2711-rpi-4-b.dtb"], len(TREE))
    directory += long_name("initramfs8", b"INITRA~1   ") + entry(b"INITRA~1   ", 0x20, files["initramfs8"], len(INITRAMFS))
    assert SECTOR < len(directory) <= 2 * SECTOR
    return card.image(card.put(directory, [2, 3]), **options)


@pytest.fixture(scope="module")
def fetch() -> dict:
    return runpy.run_path(str(SCRIPT))


def test_the_files_of_a_boot_partition_are_read_off_the_card(fetch):
    card = io.BytesIO(boot_card())
    offset, identifier = fetch["first_partition"](card)
    assert (offset, identifier) == (START * SECTOR, "1234abcd")
    boot = fetch["Fat32"](card, offset)
    assert boot.read("kernel8.img") == KERNEL
    assert boot.read("bcm2711-rpi-4-b.dtb") == TREE
    assert boot.read("initramfs8") == INITRAMFS
    assert boot.read("cmdline.txt") == COMMAND
    # By their names whatever the case, and in a directory.
    assert boot.read("KERNEL8.IMG") == KERNEL
    assert boot.read("overlays/disable-bt.dtbo") == OVERLAY
    listed = boot.listing(boot.root)
    assert "gone.txt" not in listed and "bootfs" not in listed
    assert listed["overlays"][2] and not listed["kernel8.img"][2]
    assert len(listed) == 5 + 12


def test_what_is_not_such_a_card_is_said_to_be_none(fetch):
    Refused = fetch["Refused"]
    wrong = lambda card: pytest.raises(Refused, match=card)
    with wrong("no partition table"):
        fetch["first_partition"](io.BytesIO(bytes(4096)))
    with wrong("no partition table"):
        fetch["first_partition"](io.BytesIO(b"short"))
    with wrong("not a FAT32 one"):
        fetch["first_partition"](io.BytesIO(boot_card(kind=0x83)))
    # A partition with nothing in it, and one that ends too soon.
    card = bytearray(boot_card())
    card[START * SECTOR : (START + 1) * SECTOR] = bytes(SECTOR)
    with wrong("no file system"):
        fetch["Fat32"](io.BytesIO(card), START * SECTOR)
    with wrong("no file system"):
        fetch["Fat32"](io.BytesIO(boot_card()[: START * SECTOR + 100]), START * SECTOR)

    boot = fetch["Fat32"](io.BytesIO(boot_card()), START * SECTOR)
    with wrong("no file start4.elf"):
        boot.read("start4.elf")
    with wrong("no file overlays"):
        boot.read("overlays")
    with wrong("no directory kernel8.img"):
        boot.read("kernel8.img/x")
    # Clusters that lead back to where they came from, and a file that
    # says it is longer than its clusters: said, not gone round for ever.
    card = bytearray(boot_card())
    table = (START + RESERVED) * SECTOR
    struct.pack_into("<I", card, table + 11 * 4, 9)  # the kernel's last cluster, back to its first
    with wrong("lead nowhere"):
        fetch["Fat32"](io.BytesIO(card), START * SECTOR).read("kernel8.img")
    card = bytearray(boot_card())
    struct.pack_into("<I", card, table + 9 * 4, END_OF_CHAIN)  # and cut short after one
    with wrong("shorter than it says"):
        fetch["Fat32"](io.BytesIO(card), START * SECTOR).read("kernel8.img")


def test_a_release_is_unpacked_and_its_files_are_copied_out(fetch, tmp_path, capsys):
    """The whole of it but the download: from a file that is there already."""
    card = boot_card()
    compressed = tmp_path / "release.img.xz"
    compressed.write_bytes(lzma.compress(card))
    # The script is told about this release in place of the real one.
    names = fetch["fetch"].__globals__
    names.update(SHA256=hashlib.sha256(compressed.read_bytes()).hexdigest(), DISK_ID="1234abcd", RELEASE="a test")
    image = tmp_path / "image"

    fetch["fetch"](image, compressed, keep=False)
    assert (image / "raspios.img").read_bytes() == card
    assert (image / "kernel8.img").read_bytes() == KERNEL
    assert (image / "bcm2711-rpi-4-b.dtb").read_bytes() == TREE
    assert (image / "initramfs8").read_bytes() == INITRAMFS
    assert (image / "cmdline.txt").read_bytes() == COMMAND
    assert sorted(path.name for path in image.iterdir()) == sorted(
        ["raspios.img", "kernel8.img", "bcm2711-rpi-4-b.dtb", "initramfs8", "cmdline.txt", "fetched"]
    )
    assert compressed.exists(), "a file that was given is not the script's to remove"
    said = capsys.readouterr().out
    assert "kernel8.img: 1301 bytes" in said and "another release" not in said

    # Again: there is nothing to do, and nothing is done.
    before = (image / "raspios.img").stat().st_mtime_ns
    fetch["fetch"](image, compressed, keep=False)
    assert "has it all already" in capsys.readouterr().out
    assert (image / "raspios.img").stat().st_mtime_ns == before
    # With one of them gone, it is all done again; so it is after another release.
    (image / "initramfs8").unlink()
    fetch["fetch"](image, compressed, keep=False)
    assert (image / "initramfs8").read_bytes() == INITRAMFS

    # A card with another identifier is another release: said, with what to change.
    names["DISK_ID"] = "22d631a0"
    (image / "fetched").unlink()
    fetch["fetch"](image, compressed, keep=False)
    assert "root=PARTUUID=1234abcd-02" in capsys.readouterr().out

    # A file that is not the release it is taken for is not unpacked.
    names["SHA256"] = "0" * 64
    (image / "fetched").unlink()
    with pytest.raises(fetch["Refused"], match="not the file that was expected"):
        fetch["fetch"](image, compressed, keep=False)
    assert not (image / "fetched").exists()
    # Nor one that stops short.
    half = tmp_path / "half.img.xz"
    half.write_bytes(compressed.read_bytes()[:-40])
    names["SHA256"] = hashlib.sha256(half.read_bytes()).hexdigest()
    with pytest.raises(fetch["Refused"], match="ends before the image in it does"):
        fetch["fetch"](image, half, keep=False)
    assert not (image / "fetched").exists()


def test_the_script_names_the_release_that_the_example_boots():
    """The card's identifier is in two places: here it is made sure they agree."""
    script = runpy.run_path(str(SCRIPT))
    example = runpy.run_path(str(machines.script("pi_raspios")))
    assert f"root=PARTUUID={script['DISK_ID']}-02 " in example["FIRMWARE"]["bootargs"]
    assert script["URL"].endswith(script["NAME"]) and script["RELEASE"] in script["NAME"]
    # What it leaves is what the example names, and what the tests look for.
    left = {script["CARD"], *script["FILES"], script["DONE"]}
    named = {pathlib.PurePosixPath(name).name for key, name in example["FIRMWARE"].items() if key != "bootargs"}
    assert named <= left
    assert {path.name for path in machines.PI_OS} <= left


# MicroPython for the ESP32.

MICROPYTHON = machines.EXAMPLES / "esp32_micropython" / "fetch.py"
# Where a release goes in a board's flash, and where the flash has its
# table of partitions: so the table is this far into the file.
TABLE_IN_RELEASE = 0x8000 - 0x1000
INTERPRETER = b"MicroPython, as far as a test needs it" * 40


def release(chip: int = 0, megabytes: int = 4, table: bool = True, magic: int = 0xE9) -> bytes:
    """A release for a board's flash, as far as the script looks at one:
    the header of the bootloader that it begins with, which says what chip
    and how big a flash it is for, the table of partitions, and after that
    the interpreter. A real one is fifty times the size."""
    size = {1: 0, 2: 1, 4: 2, 8: 3, 16: 4}[megabytes]
    header = struct.pack("<BBBBIB3xH10x", magic, 3, 2, size << 4, 0x400805A8, 0xEE, chip)
    assert len(header) == 24
    bootloader = header + b"a bootloader" * 20
    partition = struct.pack("<2sBBII16sI", b"\xaa\x50", 0, 0, 0x10000, 0x1F0000, b"factory", 0)
    blank = b"\xff" * 32
    return bootloader.ljust(TABLE_IN_RELEASE, b"\xff") + (partition if table else blank) + blank * 127 + INTERPRETER


@pytest.fixture
def micropython() -> dict:
    """The script, read anew for every test: each tells it about a release
    of its own."""
    return runpy.run_path(str(MICROPYTHON))


def test_a_release_of_micropython_is_checked_and_left_as_the_image(micropython, tmp_path, capsys):
    """The whole of it but the download: from a file that is there already."""
    given = tmp_path / "release.bin"
    given.write_bytes(release())
    # The script is told about this release in place of the real one.
    names = micropython["fetch"].__globals__
    names.update(SHA256=hashlib.sha256(given.read_bytes()).hexdigest(), RELEASE="a test")
    image = tmp_path / "image"

    micropython["fetch"](image, given)
    assert (image / "micropython.bin").read_bytes() == release()
    assert sorted(path.name for path in image.iterdir()) == ["fetched", "micropython.bin"]
    assert given.exists(), "a file that was given is not the script's to remove"
    said = capsys.readouterr().out
    assert f"micropython.bin: {len(release())} bytes, for an ESP32 with 4 MB of flash" in said
    assert "MicroPython (a test) is in" in said

    # Again: there is nothing to do, and nothing is done.
    before = (image / "micropython.bin").stat().st_mtime_ns
    micropython["fetch"](image, given)
    assert "has it already" in capsys.readouterr().out
    assert (image / "micropython.bin").stat().st_mtime_ns == before
    # With the image gone, it is done again.
    (image / "micropython.bin").unlink()
    micropython["fetch"](image, given)
    assert (image / "micropython.bin").read_bytes() == release()

    # So it is when the script names another release than the one that is
    # there: one for a module with more flash, here.
    other = tmp_path / "other.bin"
    other.write_bytes(release(megabytes=16))
    names["SHA256"] = hashlib.sha256(other.read_bytes()).hexdigest()
    micropython["fetch"](image, other)
    assert (image / "micropython.bin").read_bytes() == release(megabytes=16)
    assert "with 16 MB of flash" in capsys.readouterr().out

    # A file that is not the release it is taken for is not left as the
    # image: what was there stays, and is no longer said to be whole.
    names["SHA256"] = "0" * 64
    with pytest.raises(micropython["Refused"], match="not the file that was expected") as refused:
        micropython["fetch"](image, given)
    assert "Delete it" not in str(refused.value), "a file that was given is not the script's to have deleted"
    assert not (image / "fetched").exists()
    assert (image / "micropython.bin").read_bytes() == release(megabytes=16)


def test_what_is_not_a_release_for_an_esp32_is_said_to_be_none(micropython, tmp_path):
    Refused, megabytes = micropython["Refused"], micropython["flash_megabytes"]
    assert [megabytes(release(megabytes=size)) for size in (1, 2, 4, 8, 16)] == [1, 2, 4, 8, 16]
    wrong = lambda message: pytest.raises(Refused, match=message)
    with wrong("does not begin as an image"):
        megabytes(b"")
    with wrong("does not begin as an image"):
        megabytes(b"\xe9 and then too little")
    with wrong("does not begin as an image"):
        megabytes(release(magic=0x7F))
    # The release for an ESP32-S3, which is chip 9 to the tools.
    with wrong("another chip than the ESP32 .number 9 "):
        megabytes(release(chip=9))
    # The interpreter alone, which is published beside the release: it
    # begins as the bootloader does, and has no table where one belongs.
    with wrong("no table of partitions"):
        megabytes(release(table=False))
    with wrong("no table of partitions"):
        megabytes(release()[:TABLE_IN_RELEASE])
    damaged = bytearray(release())
    damaged[3] = 0x70
    with wrong("how big a flash"):
        megabytes(bytes(damaged))

    # The script itself only gets to such a file when it has been told the
    # wrong one's checksum. It says which file, and leaves nothing.
    given = tmp_path / "interpreter.bin"
    given.write_bytes(release(table=False))
    micropython["fetch"].__globals__.update(SHA256=hashlib.sha256(given.read_bytes()).hexdigest())
    with pytest.raises(Refused, match="interpreter.bin: it has no table of partitions"):
        micropython["fetch"](tmp_path / "image", given)
    assert list((tmp_path / "image").iterdir()) == []


def test_a_release_of_micropython_is_downloaded_under_its_own_name_first(micropython, tmp_path, capsys, monkeypatch):
    """The download, from an address that is a file here."""
    served = tmp_path / "served.bin"
    served.write_bytes(release())
    names = micropython["fetch"].__globals__
    names.update(URL=served.as_uri(), NAME="ESP32_GENERIC-a-test.bin", SHA256=hashlib.sha256(release()).hexdigest())
    image = tmp_path / "image"
    # What a download that was cut short left behind goes first.
    image.mkdir()
    (image / "ESP32_GENERIC-an-older-one.bin.part").write_bytes(b"half of it")

    micropython["fetch"](image, None)
    assert (image / "micropython.bin").read_bytes() == release()
    assert sorted(path.name for path in image.iterdir()) == ["fetched", "micropython.bin"]
    assert f"downloading {served.as_uri()}" in capsys.readouterr().out
    assert (image / "fetched").read_text() == f"{served.as_uri()}\n{names['SHA256']}\n"

    # What comes from the address is not always what was expected: then it
    # stays, under the name it was fetched by, to be looked at or deleted,
    # and is not asked for a second time.
    served.write_bytes(b"<html>moved</html>")
    (image / "micropython.bin").unlink()
    for _ in range(2):
        with pytest.raises(micropython["Refused"], match="Delete it to download it again"):
            micropython["fetch"](image, None)
        assert sorted(path.name for path in image.iterdir()) == ["ESP32_GENERIC-a-test.bin"]
    assert capsys.readouterr().out.count("downloading") == 1
    # Deleted, it is fetched again; and an address with nothing at it is an
    # error of the system's, which the script reports as it is.
    (image / "ESP32_GENERIC-a-test.bin").unlink()
    served.unlink()
    with pytest.raises(OSError):
        micropython["fetch"](image, None)
    assert not (image / "fetched").exists() and not (image / "micropython.bin").exists()

    # A download that is cut short leaves nothing under the release's name,
    # where the next run would take it for the whole: that run starts again.
    class CutShort(io.BytesIO):
        def read(self, *size):
            if self.tell():
                raise ConnectionResetError("the line went dead")
            return super().read(1000)

    monkeypatch.setattr(urllib.request, "urlopen", lambda url, timeout: CutShort(release()))
    with pytest.raises(OSError, match="the line went dead"):
        micropython["fetch"](image, None)
    assert not (image / "ESP32_GENERIC-a-test.bin").exists()
    monkeypatch.undo()
    served.write_bytes(release())
    micropython["fetch"](image, None)
    assert (image / "micropython.bin").read_bytes() == release()
    assert sorted(path.name for path in image.iterdir()) == ["fetched", "micropython.bin"]


def test_the_script_for_micropython_names_one_release_throughout():
    """The release is in the file's name, in its address and in what
    MicroPython says of itself when it starts: here it is made sure they
    are one."""
    script = runpy.run_path(str(MICROPYTHON))
    assert script["URL"].endswith("/" + script["NAME"])
    assert script["RELEASE"] in script["NAME"] and script["BUILT"].replace("-", "") in script["NAME"]
    assert script["BANNER"].startswith(f"MicroPython {script['RELEASE']} on {script['BUILT']}; ")
    assert len(script["SHA256"]) == 64 and int(script["SHA256"], 16) >= 0
