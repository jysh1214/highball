/* An ESP32 with nothing under the program: an LED on GPIO2 blinks twice a
   second, and five times as fast while the button on GPIO4 is held. The
   button is to ground; the pin's own pull-up holds it high otherwise. What
   happens is said on the serial port. */
#include "esp32.h"

#define LED 2
#define BUTTON 4

int main(void) {
    print("blink: LED on GPIO2, button to ground on GPIO4\n");
    pin_output(LED);
    pin_input(BUTTON);
    pin_pull_up(BUTTON);
    /* A pin that has just been given a pull reads right a moment later. */
    sleep_ms(1);

    /* The LED is turned over at moments counted on from the first, not
       from whenever the last one was done with: what is done in between
       does not add up, and the blink is on time after an hour too. */
    int fast = -1;
    uint32_t next = now();
    for (int lit = 1;; lit = !lit) {
        int held = !pin_read(BUTTON);
        if (held != fast) {
            fast = held;
            print(fast ? "fast\n" : "slow\n");
            next = now(); /* the new pace starts here and now */
        }
        pin_write(LED, lit);
        next += (fast ? 50 : 250) * TICKS_PER_MS;
        sleep_until(next);
    }
}
