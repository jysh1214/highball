"""The Python API: a thin, typed wrapper over the highball command protocol.

Every method builds one protocol command (a JSON object with a ``cmd`` field)
and hands it to a transport. There are two transports with the same commands:

* in-process, on the Rust core compiled into this package (``Session()``);
* HTTP, to a running ``highball serve`` (``attach(url)``), which is the same
  session the browser UI is showing.

Anything not wrapped here can be sent with :meth:`Session.command`.
"""

from __future__ import annotations

import json
import os
import urllib.error
import urllib.request
from typing import Any, Callable

__all__ = ["HighballError", "Session", "attach", "load"]

Transport = Callable[[dict[str, Any]], dict[str, Any]]


class HighballError(Exception):
    """A command was rejected.

    ``code`` is a stable, machine-readable identifier (``"hole_occupied"``,
    ``"not_settled"``, ...); ``message`` explains it for a person.
    A rejected command never changes the session.
    """

    def __init__(self, code: str, message: str) -> None:
        super().__init__(f"{message} [{code}]")
        self.code = code
        self.message = message


class _Local:
    """Runs commands on the simulator core inside this process."""

    def __init__(self) -> None:
        from ._core import Core

        self._core = Core()

    def __call__(self, request: dict[str, Any]) -> dict[str, Any]:
        return json.loads(self._core.command(json.dumps(request)))


class _Remote:
    """Sends commands to a running ``highball serve``."""

    def __init__(self, url: str, timeout: float) -> None:
        self.url = url.rstrip("/")
        self._endpoint = self.url + "/api/command"
        self._timeout = timeout

    def __call__(self, request: dict[str, Any]) -> dict[str, Any]:
        http_request = urllib.request.Request(
            self._endpoint,
            data=json.dumps(request).encode(),
            headers={"Content-Type": "application/json"},
        )
        try:
            with urllib.request.urlopen(http_request, timeout=self._timeout) as response:
                return json.loads(response.read())
        except urllib.error.HTTPError as error:
            # The server answers command errors with the usual envelope.
            try:
                return json.loads(error.read())
            except ValueError:
                raise ConnectionError(f"{self._endpoint} answered HTTP {error.code}") from error
        except urllib.error.URLError as error:
            raise ConnectionError(
                f"cannot reach a highball server at {self.url}: {error.reason}"
            ) from error


class Session:
    """A breadboard and its running simulation.

    >>> s = Session()
    >>> s.place("power", vcc="T+1", gnd="T-1")
    'PWR1'
    >>> s.place("74HC00", at="F10")
    'U1'
    >>> s.connect("U1.VCC", "T+"), s.connect("U1.GND", "T-")
    ('W1', 'W2')
    >>> s.drive("U1.1A", 1); s.drive("U1.1B", 1)
    >>> s.settle()
    >>> s.read("U1.1Y")
    '0'

    **Targets** name a net by anything on it: a hole (``"A5"``, ``"T+3"``), a
    rail (``"T+"``, ``"B-"``) or a pin (``"U1.3"``, ``"U1.1Y"``,
    ``"LED1.anode"``).

    **Times** are strings with a unit (``"20ns"``, ``"1.5us"``, ``"3ms"``); a
    bare number means nanoseconds.

    **Simulated time only moves when you say so**, with :meth:`step` or
    :meth:`settle`. Driving a signal or pressing a button takes effect at the
    current instant, and chip outputs follow after their propagation delay,
    so call :meth:`settle` before reading a result.
    """

    def __init__(self, board: str = "half", *, _transport: Transport | None = None) -> None:
        self._send: Transport = _transport if _transport is not None else _Local()
        if _transport is None and board != "half":
            self.new(board)

    def __repr__(self) -> str:
        where = self._send.url if isinstance(self._send, _Remote) else "in-process"
        return f"<highball.Session {where}>"

    # ------------------------------------------------------------ protocol

    def command(self, cmd: str, **args: Any) -> Any:
        """Send one protocol command and return its result.

        Arguments whose value is ``None`` are left out. Raises
        :class:`HighballError` if the command is rejected.
        """
        request = {"cmd": cmd, **{key: value for key, value in args.items() if value is not None}}
        reply = self._send(request)
        if reply.get("ok"):
            return reply["result"]
        error = reply["error"]
        raise HighballError(error["code"], error["message"])

    def help(self) -> dict[str, Any]:
        """Every protocol command with a one-line description."""
        return self.command("help")

    # ------------------------------------------------------------ project

    def new(self, board: str = "half") -> None:
        """Start over with an empty ``"half"`` (400-point) or ``"full"`` (830-point) board."""
        self.command("new", board=board)

    def save(self, path: str | os.PathLike[str] | None = None) -> dict[str, Any]:
        """Return the project as a dict, and write it to ``path`` if given.

        The file is plain JSON with one part per line, so it reads and diffs
        like a parts list.
        """
        saved = self.command("save")
        if path is not None:
            with open(path, "w", encoding="utf-8") as file:
                file.write(saved["text"])
        return saved["project"]

    def load(self, project: dict[str, Any] | str | os.PathLike[str]) -> None:
        """Replace the project with a saved one (a dict or a path to a JSON file).

        The simulation restarts from time zero.
        """
        if not isinstance(project, dict):
            with open(project, encoding="utf-8") as file:
                project = json.load(file)
        self.command("load", project=project)

    # ------------------------------------------------------------ editing

    def place(self, kind: str, *, id: str | None = None, dry_run: bool = False, **fields: Any) -> str:
        """Plug a part into the board and return its id.

        ``kind`` and the fields it takes:

        * ``"power"``: ``vcc``, ``gnd`` (holes), ``volts``
        * a chip name such as ``"74HC00"``: ``at`` (the hole of pin 1; put it
          in row F so the chip straddles the centre channel)
        * ``"resistor"``: ``a``, ``b``, ``ohms``
        * ``"led"``: ``anode``, ``cathode``, ``color``
        * ``"seven_segment"``: ``at`` (pin 1; a 0.6" wide package, so e.g.
          row H), ``color``. Pins ``a``-``g``, ``dp``, ``com``, ``com2``
        * ``"button"`` (momentary) and ``"switch"`` (toggle): ``a``, ``b``
        * ``"wire"``: ``from_``, ``to``, ``color`` (or use :meth:`wire`)

        One lead per hole: placing into an occupied hole raises
        ``HighballError("hole_occupied")``.

        With ``dry_run=True`` nothing is placed: the call only checks that
        the part would fit (raising if not) and returns the id it would get.
        ``command("place", ..., dry_run=True)`` also reports the holes its
        pins would land in.
        """
        if "from_" in fields:
            fields["from"] = fields.pop("from_")
        return self.command("place", kind=kind, id=id, dry_run=dry_run or None, **fields)["id"]

    def wire(self, a: str, b: str, color: str | None = None) -> str:
        """Add a jumper wire between exactly these two holes; returns its id."""
        return self.place("wire", **{"from": a, "to": b, "color": color})

    def connect(self, a: str, b: str, color: str | None = None, *, dry_run: bool = False) -> str | None:
        """Join two nets with a wire, choosing free holes for you.

        ``a`` and ``b`` are targets (hole, rail or pin). Returns the new
        wire's id, or ``None`` if the two were already connected. With
        ``dry_run=True`` the wire is only planned, not added.
        """
        return self.command("connect", a=a, b=b, color=color, dry_run=dry_run or None)["id"]

    def update(self, id: str, *, dry_run: bool = False, **fields: Any) -> None:
        """Move a part or change its parameters: ``update("U1", at="F20")``,
        ``update("R1", ohms=220)``. With ``dry_run=True`` the change is only
        checked (raising if it is not allowed)."""
        if "from_" in fields:
            fields["from"] = fields.pop("from_")
        self.command("update", id=id, dry_run=dry_run or None, **fields)

    def remove(self, *ids: str) -> None:
        """Pull parts out of the board."""
        self.command("remove", ids=list(ids))

    def undo(self) -> None:
        self.command("undo")

    def redo(self) -> None:
        self.command("redo")

    def define_chip(self, spec: dict[str, Any] | str | os.PathLike[str]) -> dict[str, Any]:
        """Add a custom chip from a spec.

        ``spec`` is a dict, TOML text, or a path to a ``.toml`` file. The
        spec's own test vectors are run first; if any fails the chip is
        refused with ``HighballError("spec_test_failed")``.
        """
        if isinstance(spec, dict):
            return self.command("define_chip", spec=spec)
        text = os.fspath(spec)
        if "\n" not in text and os.path.exists(text):
            with open(text, encoding="utf-8") as file:
                text = file.read()
        return self.command("define_chip", toml=text)

    # ------------------------------------------------------------ stimulus

    def drive(self, target: str, value: int | bool | str | None) -> None:
        """Clip a strong 0 or 1 onto a net, as a signal generator would.

        It overrides pull-ups and pull-downs, and fights (with a diagnostic)
        anything else that drives the net. ``None`` lets go again.
        """
        # JSON has no way to say "the key is present and null" once None
        # arguments are dropped, so spell "let go" as "z".
        self.command("drive", target=target, value="z" if value is None else value)

    def undrive(self, target: str) -> None:
        """Stop driving a net."""
        self.drive(target, None)

    def clock(
        self,
        target: str,
        period: str | float | None = None,
        *,
        freq: str | float | None = None,
        duty: float | None = None,
    ) -> None:
        """Clip a square wave onto a net: ``clock("U1.1A", "1us")`` or
        ``clock("U1.1A", freq="1MHz")``. It starts low."""
        self.command("clock", target=target, period=period, freq=freq, duty=duty)

    def set_switch(self, id: str, closed: bool) -> None:
        """Close or open a toggle switch (or hold / let go of a push button)."""
        self.command("set_switch", id=id, closed=closed)

    def press(self, id: str) -> None:
        """Hold a button down (or close a switch)."""
        self.command("press", id=id)

    def release(self, id: str) -> None:
        """Let a button go (or open a switch)."""
        self.command("release", id=id)

    # ------------------------------------------------------------ time

    def step(self, duration: str | float, max_events: int | None = None) -> None:
        """Advance simulated time by ``duration``.

        Raises ``HighballError("event_budget")`` if the circuit is so busy
        (usually: oscillating) that the event budget runs out first.
        """
        self.command("step", duration=duration, max_events=max_events)

    def settle(self, max: str | float | None = None, max_events: int | None = None) -> None:
        """Advance until no chip output is still on its way to a new value.

        Raises ``HighballError("not_settled")`` if that does not happen within
        ``max`` (default 1 ms of simulated time).
        """
        self.command("settle", max=max, max_events=max_events)

    def reset(self) -> None:
        """Back to time zero: chips forget, drivers are removed, traces are cleared."""
        self.command("reset")

    @property
    def time(self) -> str:
        """Current simulated time, e.g. ``"1.5us"``."""
        return self.state()["time"]

    @property
    def time_ps(self) -> int:
        """Current simulated time in picoseconds."""
        return self.state()["time_ps"]

    # ------------------------------------------------------------ observing

    def read(self, target: str) -> str:
        """The logic level on a net: ``"0"``, ``"1"``, ``"X"`` (unknown) or
        ``"Z"`` (nothing is driving it)."""
        return self.command("read", target=target)["level"]

    def probe(self, target: str) -> dict[str, Any]:
        """Like :meth:`read`, with the details: net name, drive strength
        (``supply`` / ``strong`` / ``weak`` / ``high_z``) and the hole."""
        return self.command("read", target=target)

    def state(self) -> dict[str, Any]:
        """Everything at once: parts with pin levels, nets, drivers, probes,
        diagnostics and the time."""
        return self.command("state")

    def part(self, id: str) -> dict[str, Any]:
        """One part from :meth:`state`: its fields, its pins with their holes
        and levels, and its live ``state`` (an LED's ``lit``, a button's
        ``closed``, a chip's ``powered`` and the ``registers`` it holds)."""
        for part in self.state()["parts"]:
            if part["id"].lower() == id.lower():
                return part
        raise HighballError("unknown_part", f"there is no part called {id!r}")

    def lit(self, id: str) -> bool:
        """Whether an LED is on."""
        state = self.part(id).get("state", {})
        if "lit" not in state:
            raise HighballError("bad_target", f"{id} is not an LED")
        return state["lit"]

    def pcb(self) -> dict[str, Any]:
        """A printed circuit board laid out from the circuit.

        The parts are placed and their nets routed as tracks on two layers,
        automatically; nothing of the breadboard's arrangement carries over,
        only what is connected to what. Lengths are in millimetres from the
        board's top left corner.

        The result has ``width`` and ``height``; ``parts`` (each with its
        ``footprint``, ``rotation``, ``body`` outline and ``pads``, and each
        pad with its position and ``net``); ``tracks`` (``net``, ``layer``
        "top" or "bottom", ``width`` and the ``points`` the track runs
        through); ``vias``; ``nets``; ``unrouted``, the connections no way
        was found for (empty on a finished board); and ``stats``.
        """
        return self.command("pcb")

    def diagnostics(self) -> list[dict[str, Any]]:
        """What is wrong with the circuit right now, most severe first.

        Each entry has ``severity`` (error / warning / info), a stable
        ``code`` (``power_short``, ``contention``, ``overdriven``,
        ``divider``, ``unpowered``, ``floating_input``, ``unused_input``,
        ``led_overcurrent``), a ``message`` and the ``parts`` / ``nets``
        involved.
        """
        return self.command("diagnostics")

    def netlist(self, all: bool = False) -> list[dict[str, Any]]:
        """The nets and the pins on each. ``all=True`` also lists empty strips."""
        return self.command("netlist", all=all)["nets"]

    def library(self) -> dict[str, Any]:
        """The chips that can be placed, with their pins."""
        return self.command("library")

    def layout(self) -> dict[str, Any]:
        """Board geometry: every hole with its position and strip."""
        return self.command("layout")

    def watch(self, target: str, name: str | None = None) -> str:
        """Start recording a net over time; returns the probe's name."""
        return self.command("watch", target=target, name=name)["name"]

    def unwatch(self, name: str) -> None:
        self.command("unwatch", name=name)

    def trace(self) -> dict[str, list[tuple[int, str]]]:
        """Recorded changes of each watched net: ``{name: [(time_ps, level), ...]}``.

        Levels are ``0 1 X Z``, with ``L H W`` for weakly driven 0, 1 and X.
        """
        probes = self.command("trace")["probes"]
        return {probe["name"]: [(t, level) for t, level in probe["changes"]] for probe in probes}

    def vcd(self, path: str | os.PathLike[str] | None = None) -> str:
        """The recorded traces as a VCD document (for GTKWave, Surfer, ...)."""
        text = self.command("trace", format="vcd")["vcd"]
        if path is not None:
            with open(path, "w", encoding="utf-8") as file:
                file.write(text)
        return text

    # ------------------------------------------------------------ live server

    def _server_only(self, cmd: str, **args: Any) -> Any:
        if not isinstance(self._send, _Remote):
            raise HighballError(
                "not_attached",
                f"{cmd!r} controls a server's real-time clock; this session runs in-process, "
                "where time only moves with step() and settle()",
            )
        return self.command(cmd, **args)

    def pause(self) -> None:
        """Attached sessions only: stop the server's clock, so that time moves
        only with :meth:`step` and :meth:`settle` (and runs are repeatable)."""
        self._server_only("pause")

    def run(self, speed: float | None = None) -> None:
        """Attached sessions only: let the server advance time on its own.
        ``speed`` is simulated seconds per real second."""
        self._server_only("run", speed=speed)


def load(path: str | os.PathLike[str]) -> Session:
    """Open a saved project in a new in-process session."""
    session = Session()
    session.load(path)
    return session


def attach(url: str = "http://127.0.0.1:7878", *, timeout: float = 30.0) -> Session:
    """Attach to a running ``highball serve``.

    The returned session is the one the browser shows: parts you place appear
    on screen, and you see what the person at the UI does. The server normally
    advances time on its own; call :meth:`Session.pause` first if you need
    exact, repeatable timing.
    """
    session = Session(_transport=_Remote(url, timeout))
    session.command("help")  # fail now, not later, if nothing is listening
    return session
