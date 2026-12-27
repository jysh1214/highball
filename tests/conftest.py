"""Fixtures shared by the tests that need a running `highball serve`."""

import pathlib
import re
import subprocess

import pytest

ROOT = pathlib.Path(__file__).resolve().parent.parent


@pytest.fixture(scope="session")
def binary() -> pathlib.Path:
    """The `highball` executable, freshly built."""
    subprocess.run(["cargo", "build", "--quiet", "-p", "highball"], cwd=ROOT, check=True)
    return ROOT / "target" / "debug" / "highball"


@pytest.fixture
def serve(binary):
    """Start servers on free ports; they are stopped when the test ends.

    `serve(project_path, *flags)` returns the server's base URL, and
    `serve.processes` lists the processes started so far.
    """
    started = []

    def start(project=None, *flags: str) -> str:
        command = [str(binary), "serve", "--port", "0", *flags]
        if project is not None:
            command.append(str(project))
        process = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        started.append(process)
        for line in process.stdout:
            found = re.search(r"serving (http://\S+)", line)
            if found:
                return found.group(1)
        raise AssertionError("the server did not announce its address")

    start.processes = started
    yield start
    for process in started:
        process.terminate()
        process.wait(timeout=5)
