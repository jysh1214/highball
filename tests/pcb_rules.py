"""A design rule check for the boards that `pcb` lays out.

The layout engine routes on a grid, and trusts that grid to keep different
nets apart. This module does not: it takes the finished board as any client
receives it, as shapes in millimetres, and measures. Copper of different
nets must be at least the board's own `clearance` apart, every net's pads
must really be joined by its tracks and vias, and everything must be on the
board. Nothing here knows how the board was made.
"""

from __future__ import annotations

import itertools
import math
from typing import Any

Point = tuple[float, float]
EPS = 1e-6
LAYERS = ("top", "bottom")


def _point_to_segment(p: Point, a: Point, b: Point) -> float:
    (px, py), (ax, ay), (bx, by) = p, a, b
    dx, dy = bx - ax, by - ay
    length2 = dx * dx + dy * dy
    t = 0.0 if length2 == 0 else max(0.0, min(1.0, ((px - ax) * dx + (py - ay) * dy) / length2))
    return math.hypot(px - (ax + t * dx), py - (ay + t * dy))


def _cross(o: Point, a: Point, b: Point) -> float:
    return (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])


def _segments_cross(a: Point, b: Point, c: Point, d: Point) -> bool:
    d1, d2, d3, d4 = _cross(c, d, a), _cross(c, d, b), _cross(a, b, c), _cross(a, b, d)
    return (d1 > 0) != (d2 > 0) and (d3 > 0) != (d4 > 0) and 0 not in (d1, d2, d3, d4)


def _segment_to_segment(a: Point, b: Point, c: Point, d: Point) -> float:
    if _segments_cross(a, b, c, d):
        return 0.0
    return min(
        _point_to_segment(a, c, d), _point_to_segment(b, c, d),
        _point_to_segment(c, a, b), _point_to_segment(d, a, b),
    )  # fmt: skip


class Shape:
    """A piece of copper: a round or square pad, a via, or a length of track."""

    def __init__(self, net: str, what: str, layers: tuple[str, ...]) -> None:
        self.net = net
        self.what = what
        self.layers = layers

    def distance(self, other: "Shape") -> float:
        """The gap between the two shapes' edges; zero or less if they touch."""
        raise NotImplementedError


class Disc(Shape):
    def __init__(self, net: str, what: str, layers: tuple[str, ...], at: Point, radius: float) -> None:
        super().__init__(net, what, layers)
        self.at = at
        self.radius = radius

    def distance(self, other: Shape) -> float:
        if isinstance(other, Disc):
            return math.dist(self.at, other.at) - self.radius - other.radius
        return other.distance(self)


class Stroke(Shape):
    """A straight piece of track with round ends."""

    def __init__(self, net: str, what: str, layer: str, a: Point, b: Point, width: float) -> None:
        super().__init__(net, what, (layer,))
        self.a = a
        self.b = b
        self.half = width / 2

    def distance(self, other: Shape) -> float:
        if isinstance(other, Disc):
            return _point_to_segment(other.at, self.a, self.b) - self.half - other.radius
        if isinstance(other, Stroke):
            return _segment_to_segment(self.a, self.b, other.a, other.b) - self.half - other.half
        return other.distance(self)


class Square(Shape):
    def __init__(self, net: str, what: str, layers: tuple[str, ...], at: Point, side: float) -> None:
        super().__init__(net, what, layers)
        self.at = at
        h = side / 2
        (x, y) = at
        self.corners = [(x - h, y - h), (x + h, y - h), (x + h, y + h), (x - h, y + h)]
        self.half = h

    def _inside(self, p: Point) -> bool:
        return abs(p[0] - self.at[0]) <= self.half and abs(p[1] - self.at[1]) <= self.half

    def _to_point(self, p: Point) -> float:
        if self._inside(p):
            return 0.0
        edges = zip(self.corners, self.corners[1:] + self.corners[:1])
        return min(_point_to_segment(p, a, b) for a, b in edges)

    def distance(self, other: Shape) -> float:
        edges = list(zip(self.corners, self.corners[1:] + self.corners[:1]))
        if isinstance(other, Disc):
            return self._to_point(other.at) - other.radius
        if isinstance(other, Stroke):
            if self._inside(other.a) or self._inside(other.b):
                return -other.half
            return min(_segment_to_segment(other.a, other.b, a, b) for a, b in edges) - other.half
        if isinstance(other, Square):
            if any(self._inside(c) for c in other.corners) or any(other._inside(c) for c in self.corners):
                return 0.0
            return min(_segment_to_segment(a, b, c, d) for a, b in edges for c, d in zip(other.corners, other.corners[1:] + other.corners[:1]))
        raise TypeError(other)


def copper(board: dict[str, Any]) -> list[Shape]:
    """Every piece of copper on the board. A pad that is on no net is given
    a net of its own, named after it, so that it is kept clear of too."""
    shapes: list[Shape] = []
    for part in board["parts"]:
        for pad in part["pads"]:
            label = f"{part['id']}.{pad['n']}"
            net = pad["net"] if pad["net"] is not None else f"({label})"
            at = (pad["x"], pad["y"])
            if pad["shape"] == "square":
                shapes.append(Square(net, f"pad {label}", LAYERS, at, pad["size"]))
            else:
                shapes.append(Disc(net, f"pad {label}", LAYERS, at, pad["size"] / 2))
    for via in board["vias"]:
        at = (via["x"], via["y"])
        shapes.append(Disc(via["net"], f"via at {at}", LAYERS, at, via["size"] / 2))
    for track in board["tracks"]:
        points = [tuple(point) for point in track["points"]]
        for a, b in zip(points, points[1:]):
            what = f"{track['layer']} track {a} to {b}"
            shapes.append(Stroke(track["net"], what, track["layer"], a, b, track["width"]))
    return shapes


def clearance_problems(board: dict[str, Any]) -> list[str]:
    """Copper of two different nets closer than the board's clearance."""
    wanted = board["rules"]["clearance"]
    problems = []
    for a, b in itertools.combinations(copper(board), 2):
        if a.net == b.net or not set(a.layers) & set(b.layers):
            continue
        gap = a.distance(b)
        if gap < wanted - EPS:
            problems.append(f"{a.what} ({a.net}) and {b.what} ({b.net}) are {gap:.3f} mm apart")
    return problems


def edge_problems(board: dict[str, Any], margin: float = 0.5) -> list[str]:
    """Copper or a part's body too near the edge of the board, or off it."""
    width, height = board["width"], board["height"]
    problems = []

    def check(what: str, x: float, y: float, reach: float) -> None:
        if not (reach + margin <= x <= width - reach - margin and reach + margin <= y <= height - reach - margin):
            problems.append(f"{what} at ({x}, {y}) is too near the edge of a {width} x {height} board")

    for shape in copper(board):
        if isinstance(shape, Stroke):
            check(shape.what, *shape.a, shape.half)
            check(shape.what, *shape.b, shape.half)
        elif isinstance(shape, Disc):
            check(shape.what, *shape.at, shape.radius)
        elif isinstance(shape, Square):
            check(shape.what, *shape.at, shape.half)
    for part in board["parts"]:
        body = part["body"]
        if body["x"] < 0 or body["y"] < 0 or body["x"] + body["width"] > width or body["y"] + body["height"] > height:
            problems.append(f"{part['id']} hangs over the edge")
    return problems


def body_problems(board: dict[str, Any]) -> list[str]:
    """Parts whose bodies, or pads, are on top of one another."""
    problems = []

    def box(part: dict[str, Any]) -> tuple[float, float, float, float]:
        body = part["body"]
        xs = [body["x"], body["x"] + body["width"]] + [pad["x"] for pad in part["pads"]]
        ys = [body["y"], body["y"] + body["height"]] + [pad["y"] for pad in part["pads"]]
        return min(xs), min(ys), max(xs), max(ys)

    for a, b in itertools.combinations(board["parts"], 2):
        (ax0, ay0, ax1, ay1), (bx0, by0, bx1, by1) = box(a), box(b)
        if ax0 < bx1 - EPS and bx0 < ax1 - EPS and ay0 < by1 - EPS and by0 < ay1 - EPS:
            problems.append(f"{a['id']} and {b['id']} overlap")
    return problems


def groups(board: dict[str, Any], net: str) -> list[set[str]]:
    """The pads of a net, grouped by what its copper actually joins."""
    pads = {
        f"{part['id']}.{pad['n']}": (pad["x"], pad["y"])
        for part in board["parts"]
        for pad in part["pads"]
        if pad["net"] == net
    }
    vias = {f"via{index}": (via["x"], via["y"]) for index, via in enumerate(board["vias"]) if via["net"] == net}
    tracks = {
        f"track{index}": (track["layer"], [tuple(point) for point in track["points"]])
        for index, track in enumerate(board["tracks"])
        if track["net"] == net
    }
    parent = {name: name for name in [*pads, *vias, *tracks]}

    def find(name: str) -> str:
        while parent[name] != name:
            parent[name] = parent[parent[name]]
            name = parent[name]
        return name

    def join(a: str, b: str) -> None:
        parent[find(a)] = find(b)

    def on(point: Point, line: list[Point]) -> bool:
        return any(_point_to_segment(point, a, b) < EPS for a, b in zip(line, line[1:]))

    for name, (layer, line) in tracks.items():
        # A pad or a via joins every track that passes through its centre...
        for other, at in [*pads.items(), *vias.items()]:
            if on(at, line):
                join(name, other)
        # ...and a track joins another on its layer where one ends on the other.
        for other, (other_layer, other_line) in tracks.items():
            if other != name and other_layer == layer and (on(line[0], other_line) or on(line[-1], other_line)):
                join(name, other)
    for a, b in itertools.combinations(vias, 2):
        if math.dist(vias[a], vias[b]) < EPS:
            join(a, b)

    found: dict[str, set[str]] = {}
    for pad in pads:
        found.setdefault(find(pad), set()).add(pad)
    return sorted(found.values(), key=sorted)


def connection_problems(board: dict[str, Any]) -> list[str]:
    """Nets whose pads are not all joined, beyond what the board admits to
    in its `unrouted` list."""
    problems = []
    admitted: dict[str, int] = {}
    for gap in board["unrouted"]:
        admitted[gap["net"]] = admitted.get(gap["net"], 0) + 1
    for net in board["nets"]:
        parts = groups(board, net["name"])
        expected = 1 + admitted.get(net["name"], 0)
        if len(parts) != expected:
            problems.append(f"net {net['name']} is in {len(parts)} pieces, not {expected}: {parts}")
        if net["routed"] != (net["name"] not in admitted):
            problems.append(f"net {net['name']} says routed={net['routed']} but unrouted lists {admitted.get(net['name'], 0)}")
    return problems


def lattice_problems(board: dict[str, Any]) -> list[str]:
    """Pads that are not on the 0.1 inch lattice the parts are made for."""
    problems = []
    for part in board["parts"]:
        for pad in part["pads"]:
            for value in (pad["x"], pad["y"]):
                steps = value / 2.54
                if abs(steps - round(steps)) > 1e-6:
                    problems.append(f"{part['id']}.{pad['n']} is off the lattice at ({pad['x']}, {pad['y']})")
    return problems


def problems(board: dict[str, Any]) -> list[str]:
    """Everything that is wrong with the board; empty for a sound one."""
    return [
        *clearance_problems(board),
        *connection_problems(board),
        *edge_problems(board),
        *body_problems(board),
        *lattice_problems(board),
    ]
