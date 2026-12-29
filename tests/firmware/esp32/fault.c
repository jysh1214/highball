/* A program that goes wrong: it prints "fault" and reads where there is
   nothing, at address 0x10. start.S says what happened, as

       fault 28 at 0x40080655, address 0x00000010

   (28 is a read that is not allowed; the first address is the
   instruction's, in the fault.elf kept here), and the processor stops for
   good. GPIO2 is driven high before the read and stays so; "after" is
   never printed. */
#include "esp32.h"

/* An address the compiler is not let know, or it would say so itself. */
static volatile uint32_t *volatile nothing = (volatile uint32_t *)0x10;

int main(void) {
    pin_write(2, 1);
    pin_output(2);
    print("fault\n");
    if (*nothing) put('?');
    print("after\n");
    return 0;
}
