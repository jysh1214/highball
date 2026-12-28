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
    # A backspace moves back and rubs nothing out, and stops at the start of
    # the line; the shell's own way of rubbing out is a space over the
    # character.
    ("ab\b\b\b\bc\n", "cb\n"),
    ("> ofx\b \bf 0\r\n", "> off 0\n"),
    # A carriage return goes back to the start of the line and leaves the
    # line as it is: what follows is written over it. A terminal's line ends
    # with two of them at times (what `login` makes of Enter).
    ("raspberrypi login: root\r\r\nPassword: ", "raspberrypi login: root\nPassword: "),
    ("abcdef\rxy\n", "xycdef\n"),
    # The escapes that change the text: rub out the rest of the line (or
    # "of the screen", which a shell says when it writes its line again),
    # its start, all of it; and the cursor moved along the line.
    ("loading 100%\rdone\x1b[K\n", "done\n"),
    ("$ old command\r\x1b[J$ new\n", "$ new\n"),
    ("12345\x1b[1Kab\n", "     ab\n"),
    ("12345\r\x1b[2Kab\n", "ab\n"),
    ("$ cat x\x1b[D\x1b[0Ky\n", "$ cat y\n"),
    ("abc\x1b[2D\x1b[1CX\n", "abX\n"),
    ("a\x1b[3Cb\n", "a   b\n"),
    # A terminal is eighty columns wide, as far as a program on a serial
    # port can tell, and a line longer than that goes on in the next row:
    # still one line. A carriage return goes back to the start of the row
    # the cursor is in, and a backspace no further than that.
    ("x" * 85 + "\n", "x" * 85 + "\n"),
    ("a" * 80 + "\rb\n", "b" + "a" * 79 + "\n"),
    ("a" * 81 + "\rb\n", "a" * 80 + "b\n"),
    ("a" * 80 + "\b\bcd\n", "a" * 77 + "cda\n"),
    # The cursor goes up and down between rows, and "the rest of the
    # screen" takes the rows below with it. A row that has been cut short
    # no longer goes on in the next one.
    ("one\r\ntwo\x1b[Aup\r\n", "oneup\ntwo"),
    ("top\r\nbottom\x1b[A\r\x1b[Jgone\n", "gone\n"),
    ("a" * 80 + "bcd\x1b[A\r\x1b[Kshort\r\nnext\n", "short\nnext\n"),
    # What shells really send, taken down from two of them: a command
    # longer than the row, typed; and then rubbed out, back up into the row
    # above, and ended otherwise.
    # Bash, a line longer than its row is wide, typed.
    (
        'root@raspberrypi:/# echo 0123456789 123456789 223456789 323456789 423456789 52345\r56789 623456789 723456789\r\n\x1b[?2004l\r0123456789 123456789 223456789 323456789 423456789 523456789 623456789 723456789\r\n\x1b[?2004hroot@raspberrypi:/# ',
        'root@raspberrypi:/# echo 0123456789 123456789 223456789 323456789 423456789 523456789 623456789 723456789\n0123456789 123456789 223456789 323456789 423456789 523456789 623456789 723456789\nroot@raspberrypi:/# ',
    ),
    # Bash, that line rubbed out back into the row above and ended otherwise.
    (
        'root@raspberrypi:/# echo 0123456789 123456789 223456789 323456789 423456789 52345\r56789 623456789 723456789\x08 \x08\x08 \x08\x08 \x08\x08 \x08\x08 \x08\x08 \x08\x08 \x08\x08 \x08\x08 \x08\x08 \x08\x08 \x08\x08 \x08\x08 \x08\x08 \x08\x08 \x08\x08 \x08\x08 \x08\x08 \x08\x08 \x08\x08 \x08\x08 \x08\x08 \x08\x08 \x08\x08 \x08\x08 \x08\x1b[Aroot@raspberrypi:/# echo 0123456789 123456789 223456789 323456789 423456789 5234 \r\x1b[K\x1b[Aroot@raspberrypi:/# echo 0123456789 123456789 223456789 323456789 423456789 523\x1b[K\r\n\r\x1b[K\x1b[Aroot@raspberrypi:/# echo 0123456789 123456789 223456789 323456789 423456789 523\x08 \x08\x08 \x08\x08 \x08\x08 \x08END\r\n\x1b[?2004l\r0123456789 123456789 223456789 323456789 423456789END\r\n\x1b[?2004hroot@raspberrypi:/# ',
        'root@raspberrypi:/# echo 0123456789 123456789 223456789 323456789 423456789END \n0123456789 123456789 223456789 323456789 423456789END\nroot@raspberrypi:/# ',
    ),
    # BusyBox, which ends a full row itself.
    (
        '~ # echo 0123456789 123456789 223456789 323456789 423456789 523456789 623456789 \r\r\n723456789\r\n0123456789 123456789 223456789 323456789 423456789 523456789 623456789 723456789\r\n~ # ',
        '~ # echo 0123456789 123456789 223456789 323456789 423456789 523456789 623456789 \n723456789\n0123456789 123456789 223456789 323456789 423456789 523456789 623456789 723456789\n~ # ',
    ),
    # BusyBox, rubbing out back into the row above.
    (
        '~ # echo 0123456789 123456789 223456789 323456789 423456789 523456789 623456789 \r\r\n723456789\x08\x1b[J\x08\x1b[J\x08\x1b[J\x08\x1b[J\x08\x1b[J\x08\x1b[J\x08\x1b[J\x08\x1b[J\x08\x1b[J\r\x1b[1A\x1b[79C\x1b[J\x08\x1b[J\x08\x1b[J\x08\x1b[J\x08\x1b[J\x08\x1b[J\x08\x1b[J\x08\x1b[J\x08\x1b[J\x08\x1b[J\x08\x1b[J\x08\x1b[J\x08\x1b[J\x08\x1b[J\x08\x1b[J\x08\x1b[J\x08\x1b[J\x08\x1b[J\x08\x1b[J\x08\x1b[J\x08\x1b[JEND\r\n0123456789 123456789 223456789 323456789 423456789END\r\n~ # ',
        '~ # echo 0123456789 123456789 223456789 323456789 423456789END\n0123456789 123456789 223456789 323456789 423456789END\n~ # ',
    ),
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
    # A 0 in these escapes says the same as no number at all.
    ("abcdef\r\x1b[0Kok\n", "ok\n"),
    ("one\r\ntwo\x1b[A\r\x1b[0Jok\n", "ok\n"),
    # However far the cursor is sent, it stops in the last column.
    ("\x1b[999CX\n", " " * 79 + "X\n"),
    # Rows that were rubbed out leave nothing behind: what is printed there
    # next is a line of its own.
    ("a" * 80 + "bcd\x1b[A\r\x1b[Jshort\r\nnext\n", "short\nnext\n"),
    # A line that goes on into a row that is there already is written over
    # it, and what is left of that row is part of the line.
    ("one\r\ntwo\x1b[A\r" + "x" * 81 + "\n", "x" * 81 + "wo\n"),
]
