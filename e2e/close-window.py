"""Asks the window with this exact title to close, as its X button does (X11)."""

import sys

from Xlib import X, display
from Xlib.protocol.event import ClientMessage

screen = display.Display()


def windows(parent):
    for window in parent.query_tree().children:
        yield window
        yield from windows(window)


found = [w for w in windows(screen.screen().root) if w.get_wm_name() == sys.argv[1]]
assert len(found) == 1, f"{len(found)} windows are called {sys.argv[1]}"
message = ClientMessage(
    window=found[0],
    client_type=screen.intern_atom("WM_PROTOCOLS"),
    data=(32, [screen.intern_atom("WM_DELETE_WINDOW"), X.CurrentTime, 0, 0, 0]),
)
found[0].send_event(message)
screen.sync()
