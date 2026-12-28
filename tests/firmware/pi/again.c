/* Start again, as `reboot` does, for as long as GPIO27 reads high (its
   pull-up is on, so: until something holds it low); then switch off. Each
   start says so, and holds GPIO17 high while it lasts. */
#include "pi.h"

int main(void) {
    serial_on();
    wake_on_timer();
    pin_output(17);
    pin_write(17, 1);
    pin_input(27, PULL_UP);
    sleep_ms(1);
    if (!pin_read(27)) {
        print("off\n");
        return 0;
    }
    print("again\n");
    /* The watchdog, without the mark that says to stay off. */
    POWER_WDOG = POWER_PASSWORD | 10;
    POWER_RSTC = POWER_PASSWORD | 0x20;
    for (;;) __asm__ volatile("wfi");
}
