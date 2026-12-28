"""A chip of your own: four switches show 0 to F.

The 74LS48 in bcd_display only knows the digits 0 to 9. This example swaps
it for HEX7SEG, a decoder described in hex7seg.toml, beside this script: a
spec file like the ones highball's own chips are written in, but imported
into this project rather than built in. Importing runs the spec's test
vectors; the saved project carries the chip with it.

    uv run python examples/hex_display/hex_display.py                      # count 0 to F
    uv run python examples/hex_display/hex_display.py --save board.json    # also save the project
    highball serve examples/hex_display/hex_display.json                   # see it in the browser
"""

import argparse
import pathlib
import runpy

import highball as hb

HERE = pathlib.Path(__file__).resolve().parent
SPEC = HERE / "hex7seg.toml"
bcd_display = runpy.run_path(str(HERE.parent / "bcd_display" / "bcd_display.py"))

# What each value should light up.
GLYPHS = {
    0x0: "a b c d e f", 0x1: "b c", 0x2: "a b d e g", 0x3: "a b c d g",
    0x4: "b c f g", 0x5: "a c d f g", 0x6: "a c d e f g", 0x7: "a b c",
    0x8: "a b c d e f g", 0x9: "a b c d f g", 0xA: "a b c e f g", 0xB: "c d e f g",
    0xC: "a d e f", 0xD: "b c d e g", 0xE: "a d e f g", 0xF: "a e f g",
}  # fmt: skip


def build(s: hb.Session) -> None:
    """Import the chip, then build bcd_display's board around it."""
    imported = s.define_chip(SPEC)
    assert imported["tests_passed"] == 16
    # Same socket, same wiring; HEX7SEG has no control inputs to tie off.
    bcd_display["build"](s, decoder="HEX7SEG", tie_controls=False)


def show(s: hb.Session, number: int) -> str:
    """Set the switches to `number`; return the segments that are lit."""
    bcd_display["show"](s, number)
    return s.part("DS1")["state"]["segments"]


def check(s: hb.Session) -> None:
    for number, segments in GLYPHS.items():
        assert show(s, number) == segments, hex(number)
    show(s, 0)
    # The chip travels inside the project: no spec file is needed to open it.
    saved = s.save()
    assert saved["chips"]["HEX7SEG"]["package"] == "DIP-16"
    reopened = hb.Session()
    reopened.load(saved)
    assert show(reopened, 0xA) == GLYPHS[0xA]


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--save", metavar="PATH", help="write the project to this JSON file")
    args = parser.parse_args()

    s = hb.Session()
    build(s)
    if args.save:
        s.save(args.save)
        print(f"saved {args.save}")
    for number in range(16):
        print(f"{number:04b}  {number:X}  {show(s, number)}")
    for diagnostic in s.diagnostics():
        print(f"{diagnostic['severity']}: {diagnostic['message']}")


if __name__ == "__main__":
    main()
