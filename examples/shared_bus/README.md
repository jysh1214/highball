# shared_bus: several outputs on one wire

Two ways for several outputs to share a line, and one way not to.

On the left, open drain (74HC03): each output can only pull the line low,
and a resistor pulls it high when none does. Any number of them can share a
line; they cannot fight. `PULL1` and `PULL2` each pull the line low.

On the right, tri-state (74HC125): each output drives the line both ways
but can be switched off. `EN1` puts a 1 on the line, `EN2` a 0. With
neither, the line floats. With both, two outputs drive it in opposite
directions: the level is unknown, and highball reports the contention.

`LINE1` and `LINE2` are LEDs on the two lines.

## What it takes

Nothing but highball itself.

## Running it

```sh
uv run python examples/shared_bus/shared_bus.py                      # walk through it
uv run python examples/shared_bus/shared_bus.py --save board.json    # also save the project
highball serve examples/shared_bus/shared_bus.json                   # see it in the browser
```

(From the top of the repository; `highball` is the built program: see
[Running an example](../README.md#running-an-example).)

In the browser, switch to **Interact**, close `EN1` and `EN2` together, and
look at the diagnostics.

## What is here

| File | |
|---|---|
| [`shared_bus.py`](shared_bus.py) | Builds both halves and walks through them: every way of pulling the first line low, and the second line driven by one output, by none, and by two |
| [`shared_bus.json`](shared_bus.json) | The same circuit, as a saved project |
