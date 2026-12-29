/* Three pins, each with its interrupt on another kind of edge: GPIO4 when
   it rises, GPIO16 when it falls, GPIO35 on either. GPIO4 and GPIO16 have
   their pull-ups on; GPIO35 can only be read and has none, so it is at
   whatever the board makes it.

   The processor sleeps until one of the three comes. Each time it wakes it
   counts what has happened on each pin, turns GPIO2 over (so that the
   board has the moment it woke), and prints the counts so far, as

       rising 1, falling 0, either 2

   It prints "edges" when it begins to notice, a millisecond after the
   pull-ups went on, and goes on for ever. */
#include "esp32.h"

#define RISES 4
#define FALLS 16
#define CHANGES 35

int main(void) {
    uint32_t rising = 0, falling = 0, either = 0;
    int level = 0;

    pin_write(2, 0);
    pin_output(2);
    pin_input(RISES);
    pin_pull_up(RISES);
    pin_input(FALLS);
    pin_pull_up(FALLS);
    pin_input(CHANGES);
    /* The pulls have done their work before anything is noticed. */
    sleep_ms(1);
    pin_interrupt(RISES, WHEN_RISING);
    pin_interrupt(FALLS, WHEN_FALLING);
    pin_interrupt(CHANGES, WHEN_EITHER);
    print("edges\n");
    for (;;) {
        wait_for(WAKE_ON_PINS);
        rising += pin_interrupted(RISES);
        falling += pin_interrupted(FALLS);
        either += pin_interrupted(CHANGES);
        pin_write(2, level ^= 1);
        print("rising ");
        print_number(rising);
        print(", falling ");
        print_number(falling);
        print(", either ");
        print_number(either);
        print("\n");
    }
}
