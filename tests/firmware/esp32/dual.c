/* The two processors of the ESP32 at the same thing at once, with nothing
   to keep them out of each other's way: so that what comes of it tells how
   the instructions of the one fell between those of the other.

   The first processor starts the second, and each then goes round 40000
   times. Every time round it reads a number that both keep, adds what it
   read into a sum of its own (the sum so far times 31, plus the number),
   and writes the number back one higher. Where the other has written in
   between, that is lost. Every 256 times round it turns over a pin of its
   own, GPIO2 the first processor and GPIO4 the second, both low to begin
   with.

   When both are through, the first prints the number, which is 80000 less
   what was lost, and the two sums:

       dual: 56968 of 80000, first 3331220832, second 2735871342

   and "done", and ends. Before it starts the second it prints "dual".
   (Those are the numbers that highball makes of the dual.elf kept here,
   every time. They hang on every instruction: of another build, or under
   another way of giving the two processors their turns, they are others.)

   (What the ROM does to start the second processor is said in start.S, at
   _start_second.) In highball the two are never at work at once: each has
   every other slice of 5 us, the first the first. So GPIO2 changes in one
   slice and GPIO4 in the next, and what one processor adds in a slice is
   lost if the slice began between the other's reading and its writing. */
#include "esp32.h"

#define ROUNDS 40000

static volatile uint32_t number;
static volatile uint32_t sums[2];
static volatile int through[2];

static void rounds(void) {
    int me = processor();
    int pin = me ? 4 : 2;
    uint32_t sum = 0;

    for (uint32_t round = 1; round <= ROUNDS; round++) {
        uint32_t read = number;
        sum = sum * 31 + read;
        number = read + 1;
        if (round % 256 == 0) pin_write(pin, round >> 8 & 1);
    }
    sums[me] = sum;
    through[me] = 1;
}

int main(void) {
    pin_write(2, 0);
    pin_output(2);
    pin_write(4, 0);
    pin_output(4);
    print("dual\n");
    start_second(rounds);
    rounds();
    while (!through[1]) {}
    print("dual: ");
    print_number(number);
    print(" of ");
    print_number(2 * ROUNDS);
    print(", first ");
    print_number(sums[0]);
    print(", second ");
    print_number(sums[1]);
    print("\ndone\n");
    return 0;
}
