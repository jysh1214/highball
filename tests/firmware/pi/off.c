/* Switches the Pi off, as many instructions later as the board says: the
   levels of the pins, read once at the start, are the number, GPIO0 the
   lowest bit of it. */
#include "pi.h"

int main(void) {
    uint32_t levels = GPLEV0 & 0x0fffffff;

    __asm__ volatile("tbz %w0, #0, 1f\n nop\n 1: lsr %w0, %w0, #1\n cbz %w0, 3f\n"
                     "2: subs %w0, %w0, #1\n b.ne 2b\n 3:" : "+r"(levels) : : "cc");
    power_off();
}
