/* Print the first four numbers that the Pi's random number generator
   gives. */
#include "pi.h"

#define RANDOM (PERIPHERALS + 0x104000)
#define RANDOM_ON REG(RANDOM + 0x00)
#define RANDOM_BITS REG(RANDOM + 0x10) /* how many it may give in all */
#define RANDOM_NUMBER REG(RANDOM + 0x20)
#define RANDOM_READY REG(RANDOM + 0x24) /* how many numbers are waiting */

int main(void) {
    serial_on();
    RANDOM_BITS = 0x40000;
    RANDOM_ON = 1;
    for (int i = 0; i < 4; i++) {
        while (!(RANDOM_READY & 0xff)) {}
        print_number(RANDOM_NUMBER);
        print("\n");
    }
    return 0;
}
