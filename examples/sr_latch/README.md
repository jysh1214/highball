# sr_latch: two gates that remember

Two NAND gates, each one's output on an input of the other: an SR latch.
Pressing `S` turns the LED on Q on, and it stays on after the button is let
go; pressing `R` turns it off again, and the LED on the other output on.
Until one of them has been pressed, nothing has decided what Q is, and the
simulator says so: the output reads `X`, and neither LED is lit.

## What it takes

Nothing but highball itself.

## Running it

```sh
uv run python examples/sr_latch/sr_latch.py                      # try it
uv run python examples/sr_latch/sr_latch.py --save board.json    # also save the project
highball serve examples/sr_latch/sr_latch.json                   # see it in the browser
```

(From the top of the repository; `highball` is the built program: see
[Running an example](../README.md#running-an-example).)

In the browser, switch to **Interact** and press `S`, then `R`. The buttons
are momentary: they are closed only while the mouse button is held.

## What is here

| File | |
|---|---|
| [`sr_latch.py`](sr_latch.py) | Builds the latch and walks it through its states: unknown, set, reset, and both buttons at once |
| [`sr_latch.json`](sr_latch.json) | The same circuit, as a saved project |
