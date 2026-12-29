/* GPIO2 is turned over 1250 times by the first processor, each time one
   instruction later in a slice of its time than the time before: so that
   every instruction of a slice has changed the pin once, the last among
   them, which ends with the slice. Meanwhile the second processor has
   GPIO33 do what GPIO32 does, as fast as it can go round.

   A processor has every other slice of 5 us of highball's time, which is
   1250 instructions of 4 ns. The changes of GPIO2 are 1251 instructions
   apart: 10004 ns on the board, and 15004 ns after the one that ended a
   slice, since a whole slice of the processor's own then lies between the
   two.

   With a wire on the board from GPIO2 to GPIO32, GPIO33 says when the
   second processor saw each change that the first one made: where its
   own next slice begins, which is where the slice of the change ends. So
   GPIO33 follows every change of GPIO2, 5 us later at the most, and at
   once when it was the last instruction of a slice that made the change.

   It prints "sweep" when both processors are at it, a millisecond before
   the first change, and "done" a millisecond after the last, and ends. */
#include "esp32.h"

#define PIN 2

/* sweep(GPIO, bit): the pin of that bit, 625 times high and low. Written
   out an instruction at a time, as in steps.c: a loop of N turns is 2N
   instructions, and what stands around each makes it 1251 from one change
   to the next. */
void sweep(uint32_t gpio, uint32_t bit);
__asm__("    .text\n"
        "    .balign 4\n"
        "    .globl sweep\n"
        "    .type sweep, @function\n"
        "    .begin no-transform\n"
        "sweep:\n"
        "    entry a1, 16\n"
        "    movi  a5, 625\n"
        "1:  movi  a4, 623\n"
        "2:  addi  a4, a4, -1\n"
        "    bnez  a4, 2b\n"
        "    nop\n"
        "    s32i  a3, a2, 8\n" /* high (GPIO_OUT_SET): 2 + 1 + 1246 + 1 + 1 = 1251 */
        "    movi  a4, 624\n"
        "3:  addi  a4, a4, -1\n"
        "    bnez  a4, 3b\n"
        "    nop\n"
        "    s32i  a3, a2, 12\n" /* low (GPIO_OUT_CLEAR): 1 + 1248 + 1 + 1 = 1251 */
        "    addi  a5, a5, -1\n"
        "    bnez  a5, 1b\n"
        "    retw\n"
        "    .end no-transform\n"
        "    .size sweep, . - sweep\n");

static volatile int over;

static void second(void) {
    pin_output(33);
    pin_input(32);
    while (!over) pin_write(33, pin_read(32));
}

int main(void) {
    pin_write(PIN, 0);
    pin_output(PIN);
    start_second(second);
    print("sweep\n");
    sleep_ms(1);
    sweep(GPIO, 1u << PIN);
    /* The second processor has yet to see the last change. */
    sleep_ms(1);
    over = 1;
    print("done\n");
    return 0;
}
