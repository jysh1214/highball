/* Hold GPIO17 high for 300 us, and end, which for a Pi is switching
   itself off. The pin has to be let go at that moment and at no other. */
#include "pi.h"

int main(void) {
    serial_on();
    wake_on_timer();
    print("pulse\n");
    pin_output(17);
    pin_write(17, 1);
    sleep_until(now() + 300 * ticks_per_second() / 1000000);
    return 0;
}
