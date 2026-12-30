/* Goes to sleep a hundred thousand times a second: a timer wakes it, it
   counts for four microseconds, and sleeps on until the timer's next. That
   comes every 9.92 microseconds, so that it falls asleep now here, now there
   in a slice of the Pi's time. Its pins do not change. */
#include "pi.h"

int main(void) {
    wake_on_timer();
    __asm__ volatile("msr cntp_ctl_el0, %0" : : "r"((uint64_t)1));
    for (uint64_t at = now() + 620;; at += 620) {
        uint64_t count = 2000;
        __asm__ volatile("msr cntp_cval_el0, %0" : : "r"(at));
        __asm__ volatile("1: subs %0, %0, #1\n b.ne 1b" : "+r"(count) : : "cc");
        __asm__ volatile("wfi");
    }
}
