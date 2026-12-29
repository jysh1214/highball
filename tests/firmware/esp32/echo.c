/* Say back what is typed, a byte at a time, and turn GPIO2 over for each:
   so that the board has the moment every one of them arrived. It prints
   "echo" when it begins. It ends at a full stop, and then says on a line of
   its own how many bytes it got, the full stop among them, as "got 12
   bytes", and "done". */
#include "esp32.h"

int main(void) {
    int level = 0;
    uint32_t got = 0;
    pin_write(2, 0);
    pin_output(2);
    print("echo\n");
    for (;;) {
        int c = typed();
        if (c < 0) continue;
        pin_write(2, level ^= 1);
        put(c);
        got++;
        if (c == '.') break;
    }
    print("\ngot ");
    print_number(got);
    print(" bytes\ndone\n");
    return 0;
}
