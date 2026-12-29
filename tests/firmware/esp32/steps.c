/* GPIO2 is changed by instructions that are a known number apart: so that
   the board's time can be set against the instructions themselves, each of
   which takes 4 ns of highball's time.

   It sleeps until T, a moment that pulse.c says more of (the first whole
   hundredth of a second on the processor's clock that is a millisecond or
   more ahead), and a few instructions after it wakes, GPIO2 goes

       high, and low 1 instruction later, high 2 later, low 3 later,
       high 10 later, low 100 later,

   and then twenty times more, high and low in turn, each change 250
   instructions after the one before. On the board that is 4, 8, 12, 40
   and 400 ns, and then 1000 ns twenty times: but 6000 ns wherever a slice
   of the processor's ends between two changes, which is before every
   fifth of the twenty. The first processor has every other slice of 5 us,
   counted from when the ESP32 started, and T is where one of its own
   begins: it executes 1250 instructions, and then 5 us pass with none.

   It prints "steps" before it sleeps and "done" after the last change, and
   ends. */
#include "esp32.h"

#define PIN 2

/* steps(GPIO, bit): the pin of that bit, as said above. Written out an
   instruction at a time, and the assembler told to leave them as they
   stand: it is their number that counts. A loop of N turns is 2N
   instructions, and the one before it that sets N makes it 2N + 1. */
void steps(uint32_t gpio, uint32_t bit);
__asm__("    .text\n"
        "    .balign 4\n"
        "    .globl steps\n"
        "    .type steps, @function\n"
        "    .begin no-transform\n"
        "steps:\n"
        "    entry a1, 16\n"
        "    s32i  a3, a2, 8\n" /* high (GPIO_OUT_SET) */
        "    s32i  a3, a2, 12\n" /* low (GPIO_OUT_CLEAR): 1 */
        "    nop\n"
        "    s32i  a3, a2, 8\n" /* high: 2 */
        "    nop\n"
        "    nop\n"
        "    s32i  a3, a2, 12\n" /* low: 3 */
        "    movi  a4, 4\n"
        "1:  addi  a4, a4, -1\n"
        "    bnez  a4, 1b\n"
        "    s32i  a3, a2, 8\n" /* high: 1 + 8 + 1 = 10 */
        "    movi  a4, 49\n"
        "2:  addi  a4, a4, -1\n"
        "    bnez  a4, 2b\n"
        "    s32i  a3, a2, 12\n" /* low: 1 + 98 + 1 = 100 */
        "    movi  a5, 10\n" /* ten times high and low */
        "    nop\n"
        "3:  movi  a4, 123\n"
        "4:  addi  a4, a4, -1\n"
        "    bnez  a4, 4b\n"
        "    s32i  a3, a2, 8\n" /* high: 2 + 1 + 246 + 1 = 250 */
        "    movi  a4, 124\n"
        "5:  addi  a4, a4, -1\n"
        "    bnez  a4, 5b\n"
        "    s32i  a3, a2, 12\n" /* low: 1 + 248 + 1 = 250 */
        "    addi  a5, a5, -1\n"
        "    bnez  a5, 3b\n"
        "    retw\n"
        "    .end no-transform\n"
        "    .size steps, . - steps\n");

int main(void) {
    uint32_t hundredth = 10 * TICKS_PER_MS;
    uint32_t start = (now() + TICKS_PER_MS + hundredth - 1) / hundredth * hundredth;

    pin_write(PIN, 0);
    pin_output(PIN);
    print("steps\n");
    sleep_until(start);
    steps(GPIO, 1u << PIN);
    print("done\n");
    return 0;
}
