# full_adder: A + B + carry, from three chips

A full adder: three switches (`A`, `B`, `CIN`) set the inputs, and two LEDs
show the two-bit result, `SUM` and `COUT`.

    sum       = A xor B xor Cin                     (74HC86)
    carry out = (A and B) or (Cin and (A xor B))    (74HC08, 74HC32)

It is on a full-size board, with the inputs running along the top to reach
the second chip, so that no wire lies on top of another.

## What it takes

Nothing but highball itself.

## Running it

```sh
uv run python examples/full_adder/full_adder.py                      # check all eight cases
uv run python examples/full_adder/full_adder.py --save board.json    # also save the project
highball serve examples/full_adder/full_adder.json                   # see it in the browser
```

(From the top of the repository; `highball` is the built program: see
[Running an example](../README.md#running-an-example).)

In the browser, switch to **Interact** and click the three switches. **PCB**
shows the same circuit as a circuit board, laid out automatically.

## What is here

| File | |
|---|---|
| [`full_adder.py`](full_adder.py) | Builds the adder and checks that all eight combinations of its inputs add up |
| [`full_adder.json`](full_adder.json) | The same circuit, as a saved project |
