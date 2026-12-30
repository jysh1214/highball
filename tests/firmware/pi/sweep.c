/* GPIO17 is turned over 5100 times, each time one instruction later in a
   slice of the Pi's time than the time before: so that every instruction of
   a slice has changed the pin, the last among them, which ends with the
   slice. A slice is 5 us, 5000 instructions of 1 ns, and the changes are
   15001 instructions apart.

   With a wire on the board from GPIO17 to GPIO27, GPIO27 follows where the
   slice ends that the change was made in. The thousandth instruction after
   each change reads it, and GPIO18 says whether it has followed by then:
   high if it has. So GPIO18 is high after the changes of the last
   microsecond of a slice, that of its last instruction among them, and low
   after all others.

   It prints "sweep" before the first change and "done" after the last. */
#include "pi.h"

/* sweep(GPIO, bit, says, turns): the pin of the one bit turned over, high
   first, and the pin of the other saying whether GPIO27 has followed.
   Written out an instruction at a time: a loop of N turns is 2N
   instructions, and from one change to the next it is
   1 + 1 + 998 + 1 + 7 + 1 + 13990 + 2 = 15001. */
void sweep(uint64_t gpio, uint32_t bit, uint32_t says, uint64_t turns);
__asm__("    .text\n"
        "    .balign 64\n"
        "    .globl sweep\n"
        "sweep:\n"
        "    mov  x6, #0x1c\n"           /* where a 1 makes a pin high (GPSET0) */
        "    mov  x7, #0x28\n"           /* and where it makes one low (GPCLR0) */
        "    mov  x8, x6\n"              /* what is next for the pin, */
        "    mov  w9, #1\n"              /* and what GPIO27 reads if it follows */
        "1:  str  w1, [x0, x8]\n"
        "    mov  x4, #499\n"
        "2:  subs x4, x4, #1\n"
        "    b.ne 2b\n"
        "    ldr  w5, [x0, #0x34]\n"     /* what the pins read (GPLEV0) */
        "    ubfx w5, w5, #27, #1\n"
        "    cmp  w5, w9\n"
        "    csel x5, x6, x7, eq\n"
        "    str  w2, [x0, x5]\n"
        "    eor  w9, w9, #1\n"
        "    sub  x8, x8, #0x44\n"       /* the other of the two: 0x44 less it */
        "    neg  x8, x8\n"
        "    mov  x4, #6995\n"
        "3:  subs x4, x4, #1\n"
        "    b.ne 3b\n"
        "    subs x3, x3, #1\n"
        "    b.ne 1b\n"
        "    ret\n");

int main(void) {
    serial_on();
    pin_output(17);
    pin_output(18);
    pin_input(27, PULL_OFF);
    print("sweep\n");
    sweep(GPIO, 1u << 17, 1u << 18, 5100);
    print("done\n");
    return 0;
}
