"""Whether computers can run here.

A computer module's processor runs in the Spike RISC-V simulator: the one
built with highball from third-party/, unless that was left out or
HIGHBALL_SPIKE names another. Linux boots from files that are built, not
kept in the repository. Tests that need either are skipped where it is
missing, and say what is.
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


@functools.cache
def missing() -> str | None:
    """Why a computer cannot run here, or None if it can: found by trying."""
    s = hb.Session()
    s.place("power", vcc="T+1", gnd="T-1")
    s.place("computer", at="G3", firmware={"elf": str(FIRMWARE / "hello.elf")})
    s.connect("CPU1.VCC", "T+")
    s.connect("CPU1.GND", "T-")
    s.step("1ms")
    state = s.part("CPU1")["state"]
    return None if state["status"] == "halted" else state.get("message", state["status"])


def spike() -> str | None:
    """The Spike that a computer would run on here, by highball's own order
    of preference; None if there is none."""
    import highball._core

    return os.environ.get("HIGHBALL_SPIKE") or highball._core.BUNDLED_SPIKE or shutil.which("spike")


def linux_missing() -> str | None:
    """Why Linux cannot be booted here, or None if it can."""
    absent = [path.name for path in LINUX if not path.exists()]
    if absent:
        return f"{', '.join(absent)} not built (run examples/firmware/linux/build.sh)"
    return missing()


needs_spike = pytest.mark.skipif(missing() is not None, reason=f"no computer can run here: {missing()}")
needs_linux = pytest.mark.skipif(linux_missing() is not None, reason=f"Linux cannot boot here: {linux_missing()}")
