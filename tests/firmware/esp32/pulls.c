/* The pulls and the open drain, tried on pins of each kind: GPIO4 and
   GPIO32, which keep their pulls in the part of the chip that stays awake
   (GPIO32 at another place in it than the rest); GPIO16, which keeps them
   in its pad; and GPIO34, which can only be read, and has none to keep.

   Each pin in turn is taken through seven steps, of a millisecond each and
   the time it takes to print a line:

       up          an input, pulled up
       down        pulled down
       both        pulled up and down at once
       off         not pulled
       open low    an open drain with its pull-up on, written 0: driven low
       open high   written 1: let go, and so pulled up
       input       an input again, not pulled

   At the end of each step the pin is read, and the pin, the step and what
   was read are printed, as "GPIO4 up 1". With nothing on the pins, each of
   the first three reads, step by step: 1, 0, what the board makes of two
   pulls against each other (a real pin is at neither level), 0, 0, 1 and
   0. GPIO34 reads what the board makes it, whatever the step: nothing that
   is done to it here reaches the board.

   It prints "pulls" when it begins and "done" at the end, and ends. */
#include "esp32.h"

static void step(int pin, const char *name) {
    sleep_ms(1);
    print("GPIO");
    print_number(pin);
    print(" ");
    print(name);
    print(pin_read(pin) ? " 1\n" : " 0\n");
}

int main(void) {
    static const int pins[] = {4, 32, 16, 34};

    print("pulls\n");
    for (unsigned i = 0; i < sizeof pins / sizeof pins[0]; i++) {
        int pin = pins[i];
        pin_input(pin);
        pin_pull_up(pin);
        step(pin, "up");
        pin_pull_down(pin);
        step(pin, "down");
        pin_pull(pin, PAD_PULL_UP | PAD_PULL_DOWN);
        step(pin, "both");
        pin_pull_off(pin);
        step(pin, "off");
        pin_write(pin, 0);
        pin_open_drain(pin);
        pin_pull_up(pin);
        step(pin, "open low");
        pin_write(pin, 1);
        step(pin, "open high");
        pin_input(pin);
        pin_pull_off(pin);
        step(pin, "input");
    }
    print("done\n");
    return 0;
}
