/* Do as told at the console, a character at a time: for an `m`, print a
   megabyte; for a digit, end, with that for an exit code.

   The megabytes are lines of seven digits, numbered from zero on through
   all of them, so that any piece of the console says where in the whole it
   belongs. Each goes out as one request to Spike to write it (see
   escape.c): by the serial port, a character at a time, it would take a
   second or so of real time. */
#include "board.h"

extern volatile uint64_t tohost, fromhost;

#define LINES (1024 * 1024 / 8) /* of eight characters, the line feed included */

static void print_megabyte(void) {
    static uint64_t text[LINES];
    static union {
        char digits[8];
        uint64_t line;
    } next = {{'0', '0', '0', '0', '0', '0', '0', '\n'}};
    for (int n = 0; n < LINES; n++) {
        text[n] = next.line;
        for (int at = 6; at >= 0 && ++next.digits[at] > '9'; at--) next.digits[at] = '0';
    }
    static volatile uint64_t block[8] __attribute__((aligned(64)));
    block[0] = 64 /* write */, block[1] = 1 /* to the console */, block[2] = (uint64_t)text, block[3] = sizeof text;
    tohost = (uint64_t)block;
    while (fromhost == 0) {}
    fromhost = 0;
}

int main(void) {
    listen();
    for (;; sleep_ms(1)) {
        int order = typed();
        if (order == 'm') print_megabyte();
        if (order >= '0' && order <= '9') return order - '0';
    }
}
