/* What the ESP32 was strapped to: the levels that six of its pins had at
   the moment it started, which decide how it starts and which it keeps in
   a register. It prints the register and the six, as

       strap 0x13: GPIO12 0, GPIO0 1, GPIO2 0, GPIO4 0, GPIO15 1, GPIO5 1

   (which is what a board with nothing on those pins has), and ends. With
   GPIO15 low the ROM says nothing as it starts, and this line is the first
   on the console; with GPIO0 low the ROM waits for a program to be sent to
   it instead of starting this one. */
#include "esp32.h"

int main(void) {
    /* The register's bits, the highest first. */
    static const char *const pins[6] = {
        ": GPIO12 ", ", GPIO0 ", ", GPIO2 ", ", GPIO4 ", ", GPIO15 ", ", GPIO5 ",
    };
    uint32_t strap = GPIO_STRAP;

    print("strap 0x");
    put("0123456789abcdef"[strap >> 4 & 15]);
    put("0123456789abcdef"[strap & 15]);
    for (int i = 0; i < 6; i++) {
        print(pins[i]);
        put('0' + (strap >> (5 - i) & 1));
    }
    print("\n");
    return 0;
}
