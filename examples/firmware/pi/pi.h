/* What a program needs to know of the Raspberry Pi 4 it runs on, with
   nothing under it: where the pins, the serial port and the timer are, and
   how to print and to sleep. Pins are called by their GPIO numbers.

   The program starts as the Pi's most privileged code, with interrupts
   off, and stays that way: it does not take interrupts, it waits for them
   (see sleep_until). */
#ifndef HIGHBALL_PI_H
#define HIGHBALL_PI_H

#include <stdint.h>

#define PERIPHERALS 0xfe000000ul
#define REG(at) (*(volatile uint32_t *)(at))

/* The pins: ten to a function register, three bits each; one bit a pin to
   set, clear and read; two bits a pin for its pull. */
#define GPIO (PERIPHERALS + 0x200000)
#define GPFSEL(n) REG(GPIO + 4 * (n))
#define GPSET0 REG(GPIO + 0x1c)
#define GPCLR0 REG(GPIO + 0x28)
#define GPLEV0 REG(GPIO + 0x34)
#define GPPULL(n) REG(GPIO + 0xe4 + 4 * (n))
enum { PULL_OFF, PULL_UP, PULL_DOWN };

static inline void pin_function(int pin, uint32_t function) {
    GPFSEL(pin / 10) = (GPFSEL(pin / 10) & ~(7u << (pin % 10 * 3))) | (function << (pin % 10 * 3));
}
static inline void pin_output(int pin) { pin_function(pin, 1); }
static inline void pin_input(int pin, uint32_t pull) {
    pin_function(pin, 0);
    GPPULL(pin / 16) = (GPPULL(pin / 16) & ~(3u << (pin % 16 * 2))) | (pull << (pin % 16 * 2));
}
static inline void pin_write(int pin, int high) {
    if (high) GPSET0 = 1u << pin;
    else GPCLR0 = 1u << pin;
}
static inline int pin_read(int pin) { return (GPLEV0 >> pin) & 1; }

/* The serial port on GPIO14 and GPIO15, which is the console. */
#define UART (PERIPHERALS + 0x201000)
#define UART_DATA REG(UART + 0x00)
#define UART_FLAGS REG(UART + 0x18)
#define UART_LINE REG(UART + 0x2c)
#define UART_CONTROL REG(UART + 0x30)
#define UART_FULL (1u << 5)  /* no room to send */
#define UART_EMPTY (1u << 4) /* nothing has arrived */

static inline void serial_on(void) {
    UART_CONTROL = 0;
    UART_LINE = 0x70;      /* eight bits a character, and room for sixteen */
    UART_CONTROL = 0x301;  /* on, sending and receiving */
}
static inline void put(char c) {
    while (UART_FLAGS & UART_FULL) {}
    UART_DATA = (uint32_t)c;
}
static inline void print(const char *text) {
    for (; *text; text++) {
        if (*text == '\n') put('\r');
        put(*text);
    }
}
static inline void print_number(uint64_t n) {
    char digits[20];
    int count = 0;
    do {
        digits[count++] = '0' + n % 10;
        n /= 10;
    } while (n);
    while (count) put(digits[--count]);
}
/* What has been typed, a character at a time; -1 if nothing has. */
static inline int typed(void) { return UART_FLAGS & UART_EMPTY ? -1 : (int)(UART_DATA & 0xff); }

/* Time: the processor's own counter, and how fast it counts. */
static inline uint64_t now(void) {
    uint64_t ticks;
    __asm__ volatile("mrs %0, cntpct_el0" : "=r"(ticks));
    return ticks;
}
static inline uint64_t ticks_per_second(void) {
    uint64_t rate;
    __asm__ volatile("mrs %0, cntfrq_el0" : "=r"(rate));
    return rate;
}

/* The interrupt controller, as far as it takes to be woken: with
   interrupts off the processor takes none, but one that is waiting still
   ends a `wfi`. Sleeping that way costs nothing, where counting to pass
   the time costs an instruction a nanosecond. */
#define GIC 0xff840000ul
#define GIC_ON REG(GIC + 0x1000)
#define GIC_ENABLE0 REG(GIC + 0x1100)
#define GIC_CPU_ON REG(GIC + 0x2000)
#define GIC_CPU_MASK REG(GIC + 0x2004)
#define TIMER_INTERRUPT 30

static inline void wake_on_timer(void) {
    GIC_ON = 1;
    GIC_CPU_MASK = 0xff;
    GIC_CPU_ON = 1;
    GIC_ENABLE0 = 1u << TIMER_INTERRUPT;
}

/* Sleep until the counter says `ticks`. (wake_on_timer() first.) */
static inline void sleep_until(uint64_t ticks) {
    __asm__ volatile("msr cntp_cval_el0, %0" : : "r"(ticks));
    __asm__ volatile("msr cntp_ctl_el0, %0" : : "r"((uint64_t)1));
    while (now() < ticks) __asm__ volatile("wfi");
    __asm__ volatile("msr cntp_ctl_el0, %0" : : "r"((uint64_t)0));
}
static inline void sleep_ms(uint64_t ms) { sleep_until(now() + ms * ticks_per_second() / 1000); }

/* Switching off, the Pi's way: the watchdog is let run out, with a mark
   that says not to start again. */
#define POWER (PERIPHERALS + 0x100000)
#define POWER_RSTC REG(POWER + 0x1c)
#define POWER_RSTS REG(POWER + 0x20)
#define POWER_WDOG REG(POWER + 0x24)
#define POWER_PASSWORD 0x5a000000u

static inline void power_off(void) {
    POWER_RSTS = POWER_PASSWORD | 0x555;
    POWER_WDOG = POWER_PASSWORD | 10;
    POWER_RSTC = POWER_PASSWORD | 0x20;
    for (;;) __asm__ volatile("wfi");
}

#endif
