/* The ESP32 is reset by a watchdog that nobody feeds, while it sleeps.

   When the power has come on (reset 1) it prints "watchdog: set", drives
   GPIO2 high, sets the first timer group's watchdog to reset the whole
   chip 20 ms later, and goes to sleep with nothing to wake it. The
   watchdog's reset lets go of GPIO2, 20 ms after it was driven high to
   within 250 ns, and the ROM loads the program again and says why
   ("rst:0x7 (TG0WDT_SYS_RESET)").

   Started by anything else, it prints "watchdog: reset " and the ROM's
   number for why the processor started, which is 7, and "done", and ends.
   (It is start.S that stops the watchdog on this second start, as on
   every one: the chip sets it running whenever it starts from its flash.) */
#include "esp32.h"

#define WATCHDOG 0x3ff5f000u
#define WATCHDOG_CONFIG REG(WATCHDOG + 0x48)
#define WATCHDOG_PRESCALE REG(WATCHDOG + 0x4c)
#define WATCHDOG_AFTER REG(WATCHDOG + 0x50)
#define WATCHDOG_FEED REG(WATCHDOG + 0x60)
#define WATCHDOG_KEY REG(WATCHDOG + 0x64)

int main(void) {
    if (started_by() != BY_POWER) {
        print("watchdog: reset ");
        print_number(started_by());
        print("\ndone\n");
        return 0;
    }
    print("watchdog: set\n");
    pin_write(2, 1);
    pin_output(2);
    WATCHDOG_KEY = 0x50d83aa1;
    WATCHDOG_PRESCALE = 40000u << 16; /* a tick a millisecond */
    WATCHDOG_AFTER = 20;
    /* On, and what it does when it runs out: reset the chip. (The other
       two bits are how long a reset is held, as the chip starts with them.) */
    WATCHDOG_CONFIG = 1u << 31 | 3u << 29 | 1u << 18 | 1u << 15;
    WATCHDOG_FEED = 1;
    WATCHDOG_KEY = 0;
    wait_for(0);
    return 0;
}
