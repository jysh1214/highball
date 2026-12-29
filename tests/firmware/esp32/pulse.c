/* GPIO2 is held high and low for lengths of time measured by the
   processor's own clock: so that the board's time can be set against it.

   From a moment T, GPIO2 is high for 300 us, low for 200 us, high for
   10 us, low for 1490 us, high for 100 ms, and then low for good. T is on
   the processor's clock, which starts from 0 when the ESP32 does: the
   first whole hundredth of a second that is a millisecond or more ahead
   when the program gets to it. (In highball that is 310 ms.)

   Before T it prints "pulse: from tick " and T in the clock's ticks of
   25 ns; after the last change, "done", and it ends.

   Every change comes a little after its moment: by the few instructions
   between the clock's interrupt and the pin, which are the same every
   time, and by a part of one tick (in highball the clock wakes the
   processor a whole number of ticks after it was told when to, wherever
   within a tick that was). So no change is 200 ns late, and any two are as
   far apart as their moments to within 25 ns.

   All the moments are whole multiples of 10 us. The first processor has
   every other slice of 5 us of highball's time, and its clock would wake
   it from the other one's slice only when that is over. */
#include "esp32.h"

#define PIN 2

int main(void) {
    /* When GPIO2 changes, in microseconds from T: to high first. */
    static const uint32_t changes[] = {0, 300, 500, 510, 2000, 102000};
    uint32_t hundredth = 10 * TICKS_PER_MS;
    uint32_t start = (now() + TICKS_PER_MS + hundredth - 1) / hundredth * hundredth;

    pin_write(PIN, 0);
    pin_output(PIN);
    print("pulse: from tick ");
    print_number(start);
    print("\n");
    for (unsigned i = 0; i < sizeof changes / sizeof changes[0]; i++) {
        sleep_until(start + changes[i] * TICKS_PER_US);
        /* The register itself, one store whichever way the pin goes: each
           change is then as many instructions after its moment as every
           other. */
        GPIO_OUT(0) = (~i & 1u) << PIN;
    }
    print("done\n");
    return 0;
}
