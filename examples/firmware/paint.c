/* A picture without an operating system: color bars across the top of the
   screen, and under them a lamp for each pin that is lit while the pin
   reads 1. Every pin is an input with its pull-up on, so a pin with nothing
   on it reads 1 and one that a switch ties to ground reads 0. */
#include "board.h"

#define PINS 16
#define LAMP 30
#define GAP 8
#define LEFT ((SCREEN_WIDTH - PINS * LAMP - (PINS - 1) * GAP) / 2)
#define TOP 300

static void lamps(uint32_t levels) {
    for (int pin = 0; pin < PINS; pin++) {
        uint32_t color = levels >> pin & 1 ? RGB(60, 220, 90) : RGB(40, 44, 52);
        fill(LEFT + pin * (LAMP + GAP), TOP, LAMP, LAMP, color);
    }
}

int main(void) {
    static const uint32_t bars[8] = {
        RGB(255, 255, 255), RGB(255, 255, 0), RGB(0, 255, 255), RGB(0, 255, 0),
        RGB(255, 0, 255),   RGB(255, 0, 0),   RGB(0, 0, 255),   RGB(0, 0, 0),
    };
    GPIO_INPUT_EN = 0xffff;
    GPIO_PULLUP = 0xffff;
    fill(0, 0, SCREEN_WIDTH, SCREEN_HEIGHT, RGB(16, 18, 24));
    for (int bar = 0; bar < 8; bar++) fill(bar * (SCREEN_WIDTH / 8), 0, SCREEN_WIDTH / 8, 200, bars[bar]);
    print("paint: color bars, and a lamp for each pin\n");
    sleep_ms(1); /* let the pull-ups do their work before reading the pins */

    uint32_t shown = ~0u;
    for (;;) {
        uint32_t levels = GPIO_INPUT;
        if (levels != shown) {
            shown = levels;
            lamps(levels);
        }
        sleep_ms(1);
    }
}
