"""Whether computers can run here.

A computer module's processor runs in the Spike RISC-V simulator: the one
built with highball from third-party/, unless that was left out or
HIGHBALL_SPIKE names another. Linux boots from files that are built, not
kept in the repository. Tests that need either are skipped where it is
missing, and say what is.

A Raspberry Pi runs in QEMU, with highball's bridge built into it: the one
built with highball from third-party/, unless that was left out (or could
not be built) or HIGHBALL_QEMU names another. Its Linux is built, not kept
(examples/pi_linux/linux/build.sh), and Raspberry Pi OS is fetched
(examples/pi_raspios/fetch.py). The same goes for those.

An ESP32 runs in Espressif's QEMU, with highball's bridge and patches built
into it: the one built with highball from third-party/, unless that was left
out (or could not be built) or HIGHBALL_QEMU_ESP32 names another. MicroPython
for it is fetched (examples/esp32_micropython/fetch.py), and the ESP-IDF
example is built (examples/esp32_idf/firmware/build.sh). The same goes for
those.

Missing, not broken: where there is a Spike and computers do not run on it,
the tests run, and fail.
"""

import functools
import os
import pathlib
import shutil

import pytest

import highball as hb

ROOT = pathlib.Path(__file__).resolve().parent.parent
EXAMPLES = ROOT / "examples"
FIRMWARE = EXAMPLES / "firmware"
LINUX = [EXAMPLES / "linux_board" / "linux" / name for name in ("fw_jump.elf", "Image", "rootfs.cpio")]
PI_LINUX = [EXAMPLES / "pi_linux" / "linux" / name for name in ("Image", "pi4.dtb", "rootfs.cpio")]
PI_OS = [
    EXAMPLES / "pi_raspios" / "image" / name
    for name in ("kernel8.img", "bcm2711-rpi-4-b.dtb", "initramfs8", "raspios.img", "fetched")
]
ESP32_MICROPYTHON = EXAMPLES / "esp32_micropython" / "image" / "micropython.bin"
ESP32_IDF = EXAMPLES / "esp32_idf" / "firmware" / "flash.bin"


def script(name: str) -> pathlib.Path:
    """The script of an example, by the example's name."""
    return EXAMPLES / name / f"{name}.py"


def project(name: str) -> pathlib.Path:
    """The saved project of an example."""
    return EXAMPLES / name / f"{name}.json"


def spike() -> str | None:
    """The Spike that a computer would run on here, by highball's own order
    of preference; None if there is none."""
    import highball._core

    return os.environ.get("HIGHBALL_SPIKE") or highball._core.BUNDLED_SPIKE or shutil.which("spike")


@functools.cache
def missing() -> str | None:
    """Why no computer can run here, or None if one can: there is no Spike.

    Only that. A Spike that is there and does not work (the plugin does not
    compile, the machine does not start) is something for the tests to find,
    not a reason to skip them.
    """
    if spike() is None:
        s = hb.Session()
        s.place("computer", at="G3", firmware={"elf": str(FIRMWARE / "hello.elf")})
        for pin, rail in (("VCC", "T+"), ("GND", "T-")):
            s.connect(f"CPU1.{pin}", rail)
        s.place("power", vcc="T+1", gnd="T-1")
        s.step("1ms")
        return s.part("CPU1")["state"].get("message", "there is no Spike")
    return None


def linux_missing() -> str | None:
    """Why Linux cannot be booted here, or None if it can."""
    absent = [path.name for path in LINUX if not path.exists()]
    if absent:
        return f"{', '.join(absent)} not built (run examples/linux_board/linux/build.sh)"
    return missing()


def qemu() -> str | None:
    """The QEMU that a Raspberry Pi would run in here; None if there is none."""
    import highball._core

    built = highball._core.BUNDLED_QEMU
    return os.environ.get("HIGHBALL_QEMU") or (built if built and os.path.isfile(built) else None)


def pi_missing() -> str | None:
    """Why no Raspberry Pi can run here, or None if one can: there is no QEMU for it."""
    return None if qemu() else "no QEMU with highball's bridge (it was not built with highball: third-party/build-qemu.sh)"


def pi_linux_missing() -> str | None:
    """Why Linux cannot be booted on a Raspberry Pi here, or None if it can."""
    absent = [path.name for path in PI_LINUX if not path.exists()]
    if absent:
        return f"{', '.join(absent)} not built (run examples/pi_linux/linux/build.sh)"
    return pi_missing()


def pi_os_missing() -> str | None:
    """Why Raspberry Pi OS cannot be booted here, or None if it can."""
    absent = [path.name for path in PI_OS if not path.exists()]
    if absent:
        return f"{', '.join(absent)} not fetched (run examples/pi_raspios/fetch.py)"
    return pi_missing()


def qemu_esp32() -> str | None:
    """The QEMU that an ESP32 would run in here; None if there is none."""
    import highball._core

    built = highball._core.BUNDLED_QEMU_ESP32
    return os.environ.get("HIGHBALL_QEMU_ESP32") or (built if built and os.path.isfile(built) else None)


def esp32_missing() -> str | None:
    """Why no ESP32 can run here, or None if one can: there is no QEMU for it."""
    if qemu_esp32():
        return None
    return "no QEMU for an ESP32 with highball's bridge (it was not built with highball: third-party/build-qemu-esp32.sh)"


def esp32_micropython_missing() -> str | None:
    """Why MicroPython cannot be started on an ESP32 here, or None if it can."""
    if not ESP32_MICROPYTHON.exists():
        return f"{ESP32_MICROPYTHON.name} not fetched (run examples/esp32_micropython/fetch.py)"
    return esp32_missing()


def esp32_idf_missing() -> str | None:
    """Why the ESP-IDF example cannot be started on an ESP32 here, or None if it can."""
    if not ESP32_IDF.exists():
        return f"{ESP32_IDF.name} not built (run examples/esp32_idf/firmware/build.sh)"
    return esp32_missing()


needs_spike = pytest.mark.skipif(missing() is not None, reason=f"no computer can run here: {missing()}")
needs_pi = pytest.mark.skipif(pi_missing() is not None, reason=f"no Raspberry Pi can run here: {pi_missing()}")
needs_pi_linux = pytest.mark.skipif(
    pi_linux_missing() is not None, reason=f"Linux cannot boot on a Raspberry Pi here: {pi_linux_missing()}"
)
needs_linux = pytest.mark.skipif(linux_missing() is not None, reason=f"Linux cannot boot here: {linux_missing()}")
needs_esp32 = pytest.mark.skipif(esp32_missing() is not None, reason=f"no ESP32 can run here: {esp32_missing()}")
needs_esp32_micropython = pytest.mark.skipif(
    esp32_micropython_missing() is not None,
    reason=f"MicroPython cannot start on an ESP32 here: {esp32_micropython_missing()}",
)
needs_esp32_idf = pytest.mark.skipif(
    esp32_idf_missing() is not None,
    reason=f"the ESP-IDF example cannot start on an ESP32 here: {esp32_idf_missing()}",
)
