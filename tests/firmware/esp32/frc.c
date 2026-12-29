/* The two timers of the ESP32 that are older than its timer groups.

   They have 32 bits and count up, once for every 1, 16 or 256 ticks of the
   clock, which is the crystal's 40 MHz here; and their alarm comes when the
   count gets to a value. Espressif's manual does not have them, and ESP-IDF
   only their registers. This prints

       at first: 2000 2000
       counts: 2000 2000 2000 2000 2000 2000
       alarms: 2000 2000 2000
       off: none
       from 0 again: 600
       put off: 800
       clock: 160 160 2000
       done

   "at first" is what each of the two makes of 2000 microseconds, as
   microseconds again, before anything is written to the register that sets
   the clock. "counts" is the same at each of the three rates, with that
   register written as it is all the while; and "alarms", after how many
   microseconds an alarm comes that is set for 2000, at each rate. (All of
   these are to the nearest 10.)

   "off" is an alarm of a timer that was turned off before it came, and which
   is then set for another moment. An alarm 400 microseconds away comes after
   600 if the count is set back to 0 after 200, and after 800 if it is put
   off to 800 meanwhile.

   "clock" is the count after 1000 microseconds at the slowest rate, and
   again when the clock has changed to 80 MHz, both to the nearest 10; and
   how long an alarm takes that is three times as far as the first count.

   Then it leaves one timer with an alarm that has come and restarts. A timer
   that has been reset has nothing in its registers:

       after a restart: 0 0 0 0
       done */
#include "esp32.h"

#define OLD(timer) (0x3ff47000u + 0x20 * (timer))
#define LOAD(timer) REG(OLD(timer) + 0x00) /* what is written here is the count */
#define COUNT(timer) REG(OLD(timer) + 0x04)
#define CONTROL(timer) REG(OLD(timer) + 0x08)
#define CAME_CLEAR(timer) REG(OLD(timer) + 0x0c)
#define ALARM(timer) REG(OLD(timer) + 0x10)
/* CONTROL */
#define CAME (1u << 8) /* the alarm; there until it is cleared */
#define COUNTS (1u << 7)
#define RATE(n) ((uint32_t)(n) << 2) /* 0, 1 and 2: a tick in 1, 16 and 256 */
#define STAYS (1u << 0)

#define RTC_CLOCKS REG(RTC + 0x70)
#define FROM_THE_PLL (1u << 27) /* 80 MHz, where the crystal has 40 */

static uint32_t clocks_a_tick(int rate) { return 1u << 4 * rate; }

static void to_the_nearest_10(uint32_t n) {
    print(" ");
    print_number((n + 5) / 10 * 10);
}

static void set(int timer, uint32_t alarm) {
    CONTROL(timer) = 0;
    LOAD(timer) = 0;
    ALARM(timer) = alarm;
    CAME_CLEAR(timer) = 1;
}

static void pass(uint32_t since, uint32_t us) {
    while (now() - since < us * TICKS_PER_US) RTC_CLOCKS = RTC_CLOCKS;
}

/* How many microseconds after `since` the second timer's alarm comes. */
static void comes(uint32_t since) {
    while (!(CONTROL(1) & CAME))
        if (now() - since > 3000 * TICKS_PER_US) {
            print(" none");
            return;
        }
    to_the_nearest_10((now() - since) / TICKS_PER_US);
}

int main(void) {
    uint32_t since;

    if (started_by() == BY_RESTART) {
        print("after a restart: ");
        print_number(CONTROL(1));
        print(" ");
        print_number(COUNT(1));
        print(" ");
        print_number(ALARM(1));
        print(" ");
        print_number(LOAD(1));
        print("\ndone\n");
        return 0;
    }

    print("at first:");
    for (int timer = 0; timer < 2; timer++) {
        set(timer, 0);
        since = now();
        CONTROL(timer) = COUNTS;
        while (now() - since < 2000 * TICKS_PER_US) {}
        to_the_nearest_10(COUNT(timer) / TICKS_PER_US);
    }

    print("\ncounts:");
    for (int timer = 0; timer < 2; timer++)
        for (int rate = 0; rate < 3; rate++) {
            set(timer, 0);
            since = now();
            CONTROL(timer) = COUNTS | RATE(rate);
            pass(since, 2000);
            to_the_nearest_10(COUNT(timer) * clocks_a_tick(rate) / TICKS_PER_US);
        }

    print("\nalarms:");
    for (int rate = 0; rate < 3; rate++) {
        set(1, 2000 * TICKS_PER_US / clocks_a_tick(rate));
        since = now();
        CONTROL(1) = COUNTS | RATE(rate) | STAYS;
        comes(since);
    }

    print("\noff:");
    set(1, 400 * TICKS_PER_US);
    since = now();
    CONTROL(1) = COUNTS | STAYS;
    pass(since, 200);
    CONTROL(1) = STAYS;
    ALARM(1) = 800 * TICKS_PER_US;
    comes(since);

    print("\nfrom 0 again:");
    set(1, 400 * TICKS_PER_US);
    since = now();
    CONTROL(1) = COUNTS | STAYS;
    pass(since, 200);
    LOAD(1) = 0;
    comes(since);

    print("\nput off:");
    set(1, 400 * TICKS_PER_US);
    since = now();
    CONTROL(1) = COUNTS | STAYS;
    pass(since, 200);
    ALARM(1) = 800 * TICKS_PER_US;
    comes(since);

    /* (The processor's own clock changes with that of the timers.) */
    print("\nclock:");
    set(1, 3 * 1000 * TICKS_PER_US / clocks_a_tick(2));
    since = now();
    CONTROL(1) = COUNTS | RATE(2) | STAYS;
    pass(since, 1000);
    uint32_t before = COUNT(1);
    RTC_CLOCKS |= FROM_THE_PLL;
    since = now();
    uint32_t after = COUNT(1);
    while (!(CONTROL(1) & CAME) && now() - since < 2 * 3000 * TICKS_PER_US) {}
    uint32_t took = 1000 + (now() - since) / (2 * TICKS_PER_US);
    RTC_CLOCKS &= ~FROM_THE_PLL;
    to_the_nearest_10(before);
    to_the_nearest_10(after);
    to_the_nearest_10(took);
    print("\n");

    set(1, 400 * TICKS_PER_US);
    LOAD(1) = 1;
    CONTROL(1) = COUNTS | STAYS;
    sleep_ms(1);
    restart();
}
