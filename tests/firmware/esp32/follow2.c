/* As follow.c, with both processors at it, each as fast as it can go round:
   the first has GPIO2 do what GPIO4 does, the second has GPIO33 do what
   GPIO5 does. Both inputs have their pull-ups on. So the board has the
   moment each processor saw a change of its own input: the two are never
   at work at once, each has every other slice of 5 us of highball's time.

   The first prints "follow2" when both are at it. When a full stop is
   typed both leave off, and the first prints "done". */
#include "esp32.h"

static volatile int over;

static void second(void) {
    pin_output(33);
    pin_input(5);
    pin_pull_up(5);
    while (!over) pin_write(33, pin_read(5));
}

int main(void) {
    pin_output(2);
    pin_input(4);
    pin_pull_up(4);
    start_second(second);
    print("follow2\n");
    while (typed() != '.') pin_write(2, pin_read(4));
    over = 1;
    print("done\n");
    return 0;
}
