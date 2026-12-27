"""highball: a breadboard hardware simulator you can script.

    import highball as hb

    s = hb.Session()                          # an empty half-size breadboard
    s.place("power", vcc="T+1", gnd="T-1")
    s.place("74HC00", at="F10")               # -> "U1"
    s.connect("U1.VCC", "T+")
    s.connect("U1.GND", "T-")
    s.drive("U1.1A", 1)
    s.drive("U1.1B", 1)
    s.settle()
    assert s.read("U1.1Y") == "0"
    print(s.diagnostics())

``hb.attach("http://127.0.0.1:7878")`` gives the same API on the session a
running ``highball serve`` is showing in the browser. See ``help(hb.Session)``.
"""

from ._core import __version__
from ._session import HighballError, Picture, Session, attach, load

__all__ = ["HighballError", "Picture", "Session", "attach", "load", "__version__"]
