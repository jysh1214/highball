/* Hold GP0 high for 300 us, and end. The pin has to be let go when the
   program ends, at that moment and at no other: not when whoever runs the
   board next looks. */
#include "board.h"

int main(void) {
    GPIO_OUTPUT = GP(0);
    GPIO_OUTPUT_EN = GP(0);
    sleep_until(now() + 300 * TICKS_PER_US);
    return 0;
}
