/* GPIO17 does what GPIO27 does, as fast as the program can go round: so
   that the board has the moment the Pi saw each change of its input. Ends
   when a full stop is typed. */
#include "pi.h"

int main(void) {
    serial_on();
    pin_output(17);
    pin_input(27, PULL_UP);
    while (typed() != '.')
        pin_write(17, pin_read(27));
    return 0;
}
