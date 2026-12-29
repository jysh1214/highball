/* The Boot button of the ESP32's board as a button of the program's, as
   many programs have it: once the ESP32 has started, GPIO0 is a pin like
   any other. It prints "button" when it begins, "pressed" each time GPIO0
   goes low and "let go" each time it goes high again, and ends, with
   "done", when a full stop is typed.

   GPIO2 does what GPIO0 does, as fast as the program can go round: so that
   the board has the moment the ESP32 saw each change. GPIO0 has its
   pull-up on, as it has when the chip starts. */
#include "esp32.h"

int main(void) {
    int high = 1;
    pin_output(2);
    pin_input(0);
    pin_pull_up(0);
    print("button\n");
    while (typed() != '.') {
        int reads = pin_read(0);
        pin_write(2, reads);
        if (reads != high) print(reads ? "let go\n" : "pressed\n");
        high = reads;
    }
    print("done\n");
    return 0;
}
