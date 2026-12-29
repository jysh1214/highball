/* GPIO2 does what GPIO4 does, as fast as the program can go round: so that
   the board has the moment the ESP32 saw each change of its input. GPIO4
   has its pull-up on. It prints "follow" when it begins, and ends, with
   "done", when a full stop is typed. */
#include "esp32.h"

int main(void) {
    pin_output(2);
    pin_input(4);
    pin_pull_up(4);
    print("follow\n");
    while (typed() != '.') pin_write(2, pin_read(4));
    print("done\n");
    return 0;
}
