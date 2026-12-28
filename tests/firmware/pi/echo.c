/* Say back what is typed, a character at a time, and turn GPIO17 over for
   each: so that the board has the moment every one of them arrived. Ends
   at a full stop. */
#include "pi.h"

int main(void) {
    int level = 0;
    serial_on();
    pin_output(17);
    print("echo\n");
    for (;;) {
        int c = typed();
        if (c < 0)
            continue;
        pin_write(17, level ^= 1);
        put(c);
        if (c == '.')
            break;
    }
    print("\ndone\n");
    return 0;
}
