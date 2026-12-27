/* Blink the LED on GP0 twice a second, and five times as fast while the
   switch on GP1 is closed. The switch goes to ground: the pin's own
   pull-up makes it read 1 when the switch is open. */
#include "board.h"

#define LED GP(0)
#define SWITCH GP(1)

int main(void) {
    GPIO_OUTPUT_EN = LED;
    GPIO_INPUT_EN = SWITCH;
    GPIO_PULLUP = SWITCH;
    print("blink: LED on GP0, switch to ground on GP1\n");
    sleep_ms(1); /* let the pull-up do its work before reading the pin */

    int fast = -1;
    uint64_t next = now();
    for (;;) {
        int closed = !(GPIO_INPUT & SWITCH);
        if (closed != fast) {
            fast = closed;
            print(fast ? "fast\n" : "slow\n");
            next = now(); /* the new pace starts here and now */
        }
        if ((int64_t)(now() - next) >= 0) {
            GPIO_OUTPUT ^= LED;
            next += (fast ? 50 : 250) * TICKS_PER_MS;
        }
        /* Look at the switch again in a millisecond, or sooner if the
           LED is due. */
        uint64_t look = now() + TICKS_PER_MS;
        sleep_until((int64_t)(next - look) < 0 ? next : look);
    }
}
