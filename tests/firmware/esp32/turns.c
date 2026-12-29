/* What comes in the middle of a processor's turn, and at the very end of
   one.

   In highball the two processors of the ESP32 are never at work at once:
   each has every other slice of 5 us, the first the first (see dual.c).
   A processor that has nothing more to do in its turn does not give the
   rest of it away, and what comes within a slice, a timer or a reset,
   comes at its moment, whoever's turn it is.

   When the power has come on it prints "turns", and both processors turn
   a pin over for a millisecond: GPIO2 the first and GPIO4 the second, both
   low before it and after it. The second is busy with nothing else; the
   first sleeps for 1.5 us after every change, and so in the middle of its
   turns. GPIO2 changes in the first processor's slices alone, and GPIO4 in
   the second's.

   Then the second sleeps for good. Where a slice of its own begins, the
   first drives GPIO2 high and sets a watchdog to reset the chip 1005 us
   later, which is where a slice of the second's begins. The reset lets go
   of GPIO2, 1005 us after it was driven high to within 250 ns.

   Started by the watchdog, it drives GPIO2 high again, and asks for a
   restart with the last instruction of a slice. That lets go of GPIO2 at
   the moment at which the slice ends.

   Started by that, it prints "done", and ends. */
#include "esp32.h"

#define WATCHDOG 0x3ff5f000u
#define WATCHDOG_CONFIG REG(WATCHDOG + 0x48)
#define WATCHDOG_PRESCALE REG(WATCHDOG + 0x4c)
#define WATCHDOG_AFTER REG(WATCHDOG + 0x50)
#define WATCHDOG_FEED REG(WATCHDOG + 0x60)
#define WATCHDOG_KEY REG(WATCHDOG + 0x64)

static volatile int through;

static void turns(void) {
    int me = processor();
    int pin = me ? 4 : 2;
    uint32_t since = now();

    pin_write(pin, 0);
    pin_output(pin);
    for (uint32_t round = 1; now() - since < TICKS_PER_MS; round++) {
        if (me && round % 8) continue;
        pin_write(pin, me ? round >> 3 & 1 : round & 1);
        if (!me) sleep_until(now() + 3 * TICKS_PER_US / 2);
    }
    pin_write(pin, 0);
    if (me) through = 1;
}

/* Return where a slice of this processor's own begins, or a few
   instructions on: the clock has then gone on by the slice of the other. */
static void begin_slice(void) {
    uint32_t before, time = now();
    do {
        before = time;
        time = now();
    } while (time - before < 2 * TICKS_PER_US);
}

/* write_last(when, at, value): sleep until `when`, and write to the
   register with the last instruction of a slice. If it is the turn of the
   other processor by then, what a sleeping processor does first on waking
   is the first instruction of its own next slice. Of the 1250 in a slice,
   8 are those of _wake in start.S. */
void write_last(uint32_t when, uint32_t at, uint32_t value);
__asm__("    .text\n"
        "    .balign 4\n"
        "    .globl write_last\n"
        "    .type write_last, @function\n"
        "    .begin no-transform\n"
        "write_last:\n"
        "    entry a1, 16\n"
        "    wsr.ccompare0 a2\n"
        "    movi  a5, 64\n" /* WAKE_ON_CLOCK */
        "    movi  a6, 620\n"
        "    rsil  a7, 1\n"
        "    wsr.intenable a5\n"
        "    rsync\n"
        "    waiti 0\n"
        "    nop\n"
        "1:  addi  a6, a6, -1\n"
        "    bnez  a6, 1b\n"
        "    s32i  a4, a3, 0\n" /* 8 + 1 + 1240 + 1 = 1250 */
        "2:  j     2b\n"
        "    .end no-transform\n"
        "    .size write_last, . - write_last\n");

int main(void) {
    if (started_by() == BY_RESTART) {
        print("done\n");
        return 0;
    }
    if (started_by() == BY_WATCHDOG) {
        pin_write(2, 1);
        pin_output(2);
        begin_slice();
        write_last(now() + 15 * TICKS_PER_US / 2, RTC, RTC_OPTIONS | 1u << 31);
    }

    print("turns\n");
    start_second(turns);
    turns();
    while (!through) {}

    WATCHDOG_KEY = 0x50d83aa1;
    WATCHDOG_PRESCALE = 40u << 16; /* a tick a microsecond */
    WATCHDOG_AFTER = 1005;
    begin_slice();
    pin_write(2, 1);
    WATCHDOG_CONFIG = 1u << 31 | 3u << 29 | 1u << 18 | 1u << 15; /* as in watchdog.c */
    WATCHDOG_FEED = 1;
    wait_for(0);
    return 0;
}
