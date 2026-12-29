/* General timers whose alarm is set late, or far away, or otherwise than
   most programs do it.

   The ESP32 has two groups of timers, with two general ones in each and a
   third of the same kind, by which ESP-IDF tells the time. An alarm comes
   when the count of its timer gets to a value: at once, if the count is
   there already or past it. It turns itself off as it comes, and can set
   the count back to another value.

   This sets alarms on the first group's timers, and prints how many
   microseconds each of them took to come:

       late: 0 0 0 0 0 0 0 0
       on time: 50 300 100
       changed on the way: 200 90 150 900 500
       over the end: 100 100
       a thousand of 7: 7000
       far: none none none none none
       told later: 0 1 0 0
       ticks: 10
       clock: 10 10 30 2500
       done

   "late" is an alarm that is passed when it is turned on, by each of the
   three timers, counting up; by the first counting down; one that is just
   reached; two that are passed as soon as the lower and the upper half of
   their value are written; and one that is passed when its timer starts.

   "on time" is an alarm that is left alone, one that is put off from 100
   to 300 and one that is brought forward from 300 to 100, both after 50.
   "changed on the way" is an alarm at 100 whose timer stands still for 100
   after 50; one at 10 on a timer that is turned round at 50, to count down;
   and one at 100 on a timer whose ticks are twice as long after 50. (The
   chip wants a timer to be off for that.) The last two are on a timer that
   counts down from 1000, and after 100 one is put off from 500 to 100 and
   the other brought forward from 100 to 500. "over the end" is an
   alarm that a timer gets to by way of the highest count there is, going up,
   and by way of 0, going down.

   "a thousand of 7" is how long a thousand alarms take, each of which sets
   the count back and is turned on again. (In highball half of them come
   while it is the other processor's turn, and each has to come on time.)
   "far" is one that is 584 years away; one at the highest count there is,
   going up from 0; one at 0, going down from there; and, on a timer that has
   just gone over its end, one at a count that it had before that, going up
   and going down.

   "told later" is whether an interrupt is asked for after an alarm that came
   while its interrupt was not enabled; and when it has been enabled since;
   and the same if the alarm is cleared before that, or another one turned on
   and off again.

   "ticks" is what a timer with a tick every 100 microseconds counts in 1000
   of them while its settings, and those of the clocks, are written all the
   time as they are. "clock" is what it counts in 1000, and what it has
   counted when the clock that it goes by then changes from 40 to 80 MHz;
   what it has after 1000 more; and when an alarm at 40 comes.

   Then it leaves an alarm that has come, with its interrupt, and one without,
   and restarts. A timer that has been reset has none of that:

       after a restart: 0 0 0 0 0
       done

   are the alarms that have come, the interrupts that are enabled, whether
   one is asked for, what the timer has counted; and the alarms that have
   come once the second's interrupt is enabled. */
#include "esp32.h"

#define TIMERS 0x3ff5f000u
enum { FIRST = 0x00, SECOND = 0x24, THIRD = 0x74 };
#define CONFIG(timer) REG(TIMERS + ((timer) == THIRD ? 0x70 : (timer)))
#define COUNT(timer) REG(TIMERS + (timer) + 0x04) /* as it was when last taken */
#define COUNT_TAKE(timer) REG(TIMERS + (timer) + 0x0c)
#define ALARM(timer, half) REG(TIMERS + (timer) + 0x10 + 4 * (half))
#define LOAD(timer, half) REG(TIMERS + (timer) + 0x18 + 4 * (half))
#define LOAD_NOW(timer) REG(TIMERS + (timer) + 0x20)
/* CONFIG */
#define COUNTS (1u << 31)
#define UP (1u << 30)
#define SET_BACK (1u << 29)
#define A_TICK(us) ((us) * TICKS_PER_US << 13)
#define TELLS (1u << 11) /* the interrupt is enabled */
#define ALARM_ON (1u << 10)
#define ALARMS (COUNTS | A_TICK(1) | TELLS | ALARM_ON)

/* The alarms that have come, a bit a timer */
#define ENABLED REG(TIMERS + 0x98)
#define CAME REG(TIMERS + 0x9c)
#define CAME_CLEAR REG(TIMERS + 0xa4)
#define BIT(timer) ((timer) == FIRST ? 1u : (timer) == SECOND ? 2u : 8u)
/* What asks for an interrupt: number 14 is the first timer. */
#define ASKED (REG(DPORT + 0xec) >> 14 & 1)

#define RTC_CLOCKS REG(RTC + 0x70)
#define FROM_THE_PLL (1u << 27) /* 80 MHz, where the crystal has 40 */

static uint32_t since; /* when the last timer was set */

/* In highball the two processors take turns of 5 microseconds, and one that
   waits for something in the other's turn finds it when its own begins. So
   that this has no part in the numbers, each of them is counted from the
   beginning of a turn: where the time has just made a leap. */
static void a_turn_begins(void) {
    for (uint32_t last = now(), time; (time = now()) - last < 2 * TICKS_PER_US; last = time) {}
}

static void set(uint32_t timer, uint64_t count, uint64_t alarm, uint32_t config) {
    CONFIG(timer) = 0;
    LOAD(timer, 1) = count >> 32;
    LOAD(timer, 0) = count;
    LOAD_NOW(timer) = 1;
    ALARM(timer, 1) = alarm >> 32;
    ALARM(timer, 0) = alarm;
    CAME_CLEAR = BIT(timer);
    a_turn_begins();
    since = now();
    CONFIG(timer) = config;
}

static uint32_t count(uint32_t timer) {
    COUNT_TAKE(timer) = 1;
    return COUNT(timer);
}

static void number(uint32_t n) {
    print(" ");
    print_number(n);
}

/* Wait until so many microseconds have passed since then; and half of one,
   so that what a timer has counted by now is certain. */
static void pass(uint32_t us) {
    while (now() - since < us * TICKS_PER_US + TICKS_PER_US / 2) {}
}

/* Wait for the alarm, for 5000 microseconds, and print when it came. */
static void comes(uint32_t timer) {
    while (!(CAME & BIT(timer)))
        if (now() - since > 5000 * TICKS_PER_US) {
            print(" none");
            return;
        }
    number((now() - since) / TICKS_PER_US);
    if (CONFIG(timer) & ALARM_ON) print(" (and is still on)");
}

static void not_yet(void) {
    if (CAME & BIT(FIRST)) print(" (too soon)");
    since = now();
}

int main(void) {
    if (started_by() == BY_RESTART) {
        print("after a restart:");
        number(CAME);
        number(ENABLED);
        number(ASKED);
        number(count(FIRST));
        CONFIG(SECOND) = TELLS;
        number(CAME);
        print("\ndone\n");
        return 0;
    }

    print("late:");
    static const uint32_t timers[] = {FIRST, SECOND, THIRD, FIRST, FIRST};
    for (int i = 0; i < 5; i++) {
        set(timers[i], 1000, i < 3 ? 500 : i == 3 ? 2000 : 1000, COUNTS | A_TICK(1000) | (i == 3 ? 0 : UP));
        since = now();
        CONFIG(timers[i]) |= TELLS | ALARM_ON;
        comes(timers[i]);
    }
    for (int half = 0; half < 2; half++) {
        set(FIRST, 1000, half ? 1ull << 32 | 500 : 5000, ALARMS | UP);
        not_yet();
        ALARM(FIRST, half) = half ? 0 : 500;
        comes(FIRST);
    }
    set(FIRST, 1000, 500, (ALARMS | UP) & ~COUNTS);
    pass(100);
    not_yet();
    CONFIG(FIRST) |= COUNTS;
    comes(FIRST);

    print("\non time:");
    for (int i = 0; i < 3; i++) {
        set(FIRST, 0, i == 0 ? 50 : i == 1 ? 100 : 300, ALARMS | UP);
        if (i > 0) {
            pass(50);
            ALARM(FIRST, 0) = i == 1 ? 300 : 100;
        }
        comes(FIRST);
    }

    print("\nchanged on the way:");
    set(FIRST, 0, 100, ALARMS | UP);
    pass(50);
    CONFIG(FIRST) &= ~COUNTS;
    pass(150);
    CONFIG(FIRST) |= COUNTS;
    comes(FIRST);
    set(FIRST, 0, 10, COUNTS | A_TICK(1) | UP);
    pass(50);
    CONFIG(FIRST) = ALARMS;
    comes(FIRST);
    set(FIRST, 0, 100, ALARMS | UP);
    pass(50);
    CONFIG(FIRST) = COUNTS | A_TICK(2) | UP | TELLS | ALARM_ON;
    comes(FIRST);
    for (int i = 0; i < 2; i++) {
        set(FIRST, 1000, i == 0 ? 500 : 100, ALARMS);
        pass(100);
        ALARM(FIRST, 0) = i == 0 ? 100 : 500;
        comes(FIRST);
    }

    print("\nover the end:");
    set(FIRST, -50ull, 50, ALARMS | UP);
    comes(FIRST);
    set(FIRST, 50, -50ull, ALARMS);
    comes(FIRST);

    print("\na thousand of 7:");
    set(FIRST, 0, 7, ALARMS | UP | SET_BACK);
    for (int i = 0; i < 1000; i++) {
        while (!(CAME & BIT(FIRST)) && now() - since < 20000 * TICKS_PER_US) {}
        CAME_CLEAR = BIT(FIRST);
        CONFIG(FIRST) |= ALARM_ON;
    }
    number((now() - since) / TICKS_PER_US);

    /* 2^64 nanoseconds, and 384 */
    print("\nfar:");
    set(FIRST, 0, 0x4189374bc6a7f0, ALARMS | UP);
    comes(FIRST);
    set(FIRST, 0, -1ull, ALARMS | UP);
    comes(FIRST);
    set(FIRST, -1ull, 0, ALARMS);
    comes(FIRST);
    for (int up = 1; up >= 0; up--) {
        set(FIRST, up ? -50ull : 50, 0, COUNTS | A_TICK(1) | (up ? UP : 0));
        pass(100);
        ALARM(FIRST, 1) = up ? -1u : 0;
        ALARM(FIRST, 0) = up ? -20u : 20;
        since = now();
        CONFIG(FIRST) |= TELLS | ALARM_ON;
        comes(FIRST);
    }

    print("\ntold later:");
    ENABLED = BIT(FIRST);
    for (int i = 0; i < 3; i++) {
        set(FIRST, 1000, 500, (ALARMS | UP) & ~TELLS);
        if (i == 0) number(ASKED);
        if (i == 1) CAME_CLEAR = BIT(FIRST);
        if (i == 2) {
            ALARM(FIRST, 0) = 5000;
            CONFIG(FIRST) |= ALARM_ON;
            CONFIG(FIRST) &= ~ALARM_ON;
        }
        CONFIG(FIRST) |= TELLS;
        number(ASKED);
    }

    print("\nticks:");
    set(FIRST, 0, 0, COUNTS | A_TICK(100) | UP);
    while (now() - since < 1000 * TICKS_PER_US) {
        CONFIG(FIRST) = CONFIG(FIRST);
        RTC_CLOCKS = RTC_CLOCKS;
    }
    number(count(FIRST));

    /* (The processor's own clock changes with that of the timers.) */
    print("\nclock:");
    set(FIRST, 0, 40, COUNTS | A_TICK(100) | UP | TELLS | ALARM_ON);
    pass(1000);
    uint32_t counted[3];
    counted[0] = count(FIRST);
    RTC_CLOCKS |= FROM_THE_PLL;
    since = now();
    counted[1] = count(FIRST);
    pass(2 * 1000);
    counted[2] = count(FIRST);
    while (!(CAME & BIT(FIRST)) && now() - since < 2 * 5000 * TICKS_PER_US) {}
    uint32_t took = (now() - since) / (2 * TICKS_PER_US);
    RTC_CLOCKS &= ~FROM_THE_PLL;
    for (int i = 0; i < 3; i++) number(counted[i]);
    number(1000 + took);
    print("\ndone\n");

    set(FIRST, 1000, 500, ALARMS | UP);
    set(SECOND, 1000, 500, (ALARMS | UP) & ~TELLS);
    restart();
}
