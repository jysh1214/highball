/* A Raspberry Pi with nothing under the program: an LED on GPIO17 (pin 11)
   blinks twice a second, and five times as fast while the button on
   GPIO27 (pin 13) is held. The button is to ground; the pin's own pull-up
   holds it high otherwise. What happens is said on the serial port. */
#include "pi.h"

#define LED 17
#define BUTTON 27

int main(void) {
    serial_on();
    wake_on_timer();
    print("blink: LED on GPIO17, button to ground on GPIO27\n");
    pin_output(LED);
    pin_input(BUTTON, PULL_UP);
    /* A pin that has just been given a pull reads right a moment later. */
    sleep_ms(1);

    int fast = -1;
    for (;;) {
        int held = !pin_read(BUTTON);
        if (held != fast) {
            fast = held;
            print(fast ? "fast\n" : "slow\n");
        }
        pin_write(LED, 1);
        sleep_ms(fast ? 50 : 250);
        pin_write(LED, 0);
        sleep_ms(fast ? 50 : 250);
    }
}
