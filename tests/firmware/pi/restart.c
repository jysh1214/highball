/* Start again at once, the way software does that wants a restart: it gives
   the watchdog ten ticks, which are 153 us. */
#include "pi.h"

int main(void) {
    POWER_WDOG = POWER_PASSWORD | 10;
    POWER_RSTC = POWER_PASSWORD | 0x20;
    for (;;) __asm__ volatile("wfi");
}
