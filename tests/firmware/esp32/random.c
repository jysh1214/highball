/* Print the first four numbers that the ESP32's random number generator
   gives, a line each, and end. */
#include "esp32.h"

#define RANDOM REG(0x3ff75144u)

int main(void) {
    for (int i = 0; i < 4; i++) {
        print_number(RANDOM);
        print("\n");
    }
    return 0;
}
