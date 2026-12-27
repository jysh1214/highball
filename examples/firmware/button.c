/* Count the presses of a button without ever looking at it. The button
   ties GP1 to ground; the pin interrupts when it goes low, and until then
   the processor sleeps. Every press turns the LED on GP0 on or off. */
#include "board.h"

#define LED GP(0)
#define BUTTON GP(1)
#define BUTTON_IRQ GPIO_IRQ(1)

int main(void) {
    GPIO_OUTPUT_EN = LED;
    GPIO_INPUT_EN = BUTTON;
    GPIO_PULLUP = BUTTON;
    sleep_ms(1); /* let the pull-up do its work */

    GPIO_FALL_IP = BUTTON; /* forget whatever the pin did while it settled */
    GPIO_FALL_IE = BUTTON;
    PLIC_PRIORITY(BUTTON_IRQ) = 1;
    PLIC_ENABLE = 1u << BUTTON_IRQ;
    PLIC_THRESHOLD = 0;
    wake_on(WAKE_ON_DEVICES);
    print("button: press the button on GP1\n");

    unsigned long presses = 0;
    for (;;) {
        sleep();
        unsigned irq = PLIC_CLAIM;
        if (irq == BUTTON_IRQ) {
            GPIO_OUTPUT ^= LED;
            print("pressed ");
            print_number(++presses);
            print("\n");
            GPIO_FALL_IP = BUTTON;
        }
        if (irq) PLIC_CLAIM = irq;
    }
}
