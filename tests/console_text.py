"""What a console printed, and what a terminal would end up showing of it.

Console text is cleaned in two places, by `Session.console()` and by the
page: both are put through this one list, so that they stay the same.
"""

CASES = [
    ("a\r\nb\n", "a\nb\n"),
    ("\x1b[1;32mgreen\x1b[0m and \x1b[2Jcleared", "green and cleared"),
    ("\x1b]0;title\x07prompt# ", "prompt# "),
    ("\x1b]0;title\x1b\\prompt# ", "prompt# "),
    ("progress 10%\rprogress 100%\n", "progress 100%\n"),
    ("typo\b\b\bext\n", "text\n"),
    ("bell\x07 and tab\there", "bell and tab\there"),
    # More backspaces than there is to rub out; and the shell's own way of
    # rubbing out, a space over the character.
    ("ab\b\b\b\bc\n", "c\n"),
    ("> ofx\b \bf 0\r\n", "> off 0\n"),
    # Escapes of two characters, and with something in between: save and
    # restore the cursor, keypad modes, a character set, a reset.
    ("\x1b7top\x1b8 \x1b=\x1b>\x1b(Bplain\x1bc", "top plain"),
    # What is still arriving is not shown by halves: a line whose end is on
    # its way keeps its text, and so does a line before half an escape.
    ("first\r\nsecond\r", "first\nsecond"),
    ("waiting 10%\r", "waiting 10%"),
    ("text\x1b", "text"),
    ("text\x1b[1;3", "text"),
    ("text\x1b]0;half a tit", "text"),
    ("text\x1b]0;title\x1b", "text"),
    ("text\x1b(", "text"),
    # An escape that never ends does not swallow the rest for ever.
    ("a\x1b]" + "x" * 300, "a]" + "x" * 300),
    ("one\x1b[", "one"),
    ("", ""),
]
