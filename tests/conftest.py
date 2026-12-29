"""Fixtures shared by the tests that need a running `highball serve`."""

import pathlib
import re
import signal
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

    `serve(project_path, *flags)` returns the server's base URL. With a
    `port` it is that one: another server's, which has to have ended. With a
    `cwd` it is started in that directory.
    `serve.processes` lists the processes started so far, and `serve.lines`
    holds what the last one printed before announcing its address.
    """
    started = []

    def start(project=None, *flags: str, port: int = 0, cwd=None) -> str:
        command = [str(binary), "serve", "--port", str(port), *flags]
        if project is not None:
            command.append(str(project))
        # A server leaves a hangup ignored if it found it ignored, as it is
        # under `nohup`. These are to behave the same however the tests
        # themselves were started.
        heeding = lambda: signal.signal(signal.SIGHUP, signal.SIG_DFL)
        process = subprocess.Popen(
            command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, preexec_fn=heeding, cwd=cwd
        )
        started.append(process)
        start.lines = []
        for line in process.stdout:
            found = re.search(r"serving (http://\S+)", line)
            if found:
                return found.group(1)
            start.lines.append(line.rstrip())
        raise AssertionError("the server did not start: " + " | ".join(start.lines))

    start.processes = started
    yield start
    for process in started:
        process.terminate()
        process.wait(timeout=5)
