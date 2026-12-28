"""Whether computers can run here.

A computer module's processor runs in the Spike RISC-V simulator: the one
built with highball from third-party/, unless that was left out or
HIGHBALL_SPIKE names another. Linux boots from files that are built, not
kept in the repository. Tests that need either are skipped where it is
missing, and say what is.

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
FIRMWARE = ROOT / "examples" / "firmware"
LINUX = [FIRMWARE / "linux" / name for name in ("fw_jump.elf", "Image", "rootfs.cpio")]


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
        return f"{', '.join(absent)} not built (run examples/firmware/linux/build.sh)"
    return missing()


needs_spike = pytest.mark.skipif(missing() is not None, reason=f"no computer can run here: {missing()}")
needs_linux = pytest.mark.skipif(linux_missing() is not None, reason=f"Linux cannot boot here: {linux_missing()}")
