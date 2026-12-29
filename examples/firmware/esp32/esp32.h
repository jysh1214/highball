/* What a program needs to know of the ESP32 it runs on, with nothing under
   it: where the pins, the serial port and the clock are, and how to print
   and to sleep. Pins are called by their GPIO numbers.

   The program runs on the first of the ESP32's two processors; the second
   is off until it is started (see start_second). Interrupts are not taken,
   they are waited for: see wait_for, and start.S for the little that
   happens when one comes. */
#ifndef HIGHBALL_ESP32_H
#define HIGHBALL_ESP32_H

#include <stdint.h>

#define REG(at) (*(volatile uint32_t *)(at))

/* Which of the two processors this is: 0 the first, 1 the second. */
static inline int processor(void) {
    uint32_t id;
    __asm__ volatile("rsr.prid %0" : "=r"(id));
    return id >> 13 & 1;
}

/* The pins. Each register has a bit a pin, and comes twice: `half` 0 is
   GPIO0 to GPIO31, `half` 1 is GPIO32 to GPIO39. Writing a 1 to a SET or a
   CLEAR register changes that pin and leaves the others. */
#define GPIO 0x3ff44000u
#define GPIO_OUT(half) REG(GPIO + 0x04 + 12 * (half))
#define GPIO_OUT_SET(half) REG(GPIO + 0x08 + 12 * (half))
#define GPIO_OUT_CLEAR(half) REG(GPIO + 0x0c + 12 * (half))
#define GPIO_ENABLE(half) REG(GPIO + 0x20 + 12 * (half))
#define GPIO_ENABLE_SET(half) REG(GPIO + 0x24 + 12 * (half))
#define GPIO_ENABLE_CLEAR(half) REG(GPIO + 0x28 + 12 * (half))
#define GPIO_STRAP REG(GPIO + 0x38) /* what six of the pins read as the ESP32 started */
#define GPIO_IN(half) REG(GPIO + 0x3c + 4 * (half))
#define GPIO_STATUS(half) REG(GPIO + 0x44 + 12 * (half)) /* the pins whose interrupt has come */
#define GPIO_STATUS_CLEAR(half) REG(GPIO + 0x4c + 12 * (half))
/* A register a pin: how it drives, and its interrupt. */
#define GPIO_PIN(pin) REG(GPIO + 0x88 + 4 * (pin))
#define PIN_OPEN_DRAIN (1u << 2)
#define PIN_WHEN(when) ((uint32_t)(when) << 7)
#define PIN_TO_SECOND (1u << 13) /* the interrupt goes to the second processor */
#define PIN_TO_FIRST (1u << 15)  /* or to the first */
/* What drives a pin when it is an output: 0x100 is its bit in GPIO_OUT. */
#define GPIO_OUT_SELECT(pin) REG(GPIO + 0x530 + 4 * (pin))

/* A pin's pad: which of the chip's functions has the pin (2 is "a GPIO"
   for every pin), how hard it drives, whether it is read, and its pull.
   The pads are not in the order of the pins, and some numbers have no
   pin: 24 and 28 to 31 (and 20, in all but one kind of ESP32). */
#define IO_MUX 0x3ff49000u
#define PAD_GPIO (2u << 12)
#define PAD_DRIVE (2u << 10)
#define PAD_READ (1u << 9)
#define PAD_PULL_UP (1u << 8)
#define PAD_PULL_DOWN (1u << 7)

static inline volatile uint32_t *pin_pad(int pin) {
    static const uint8_t at[40] = {
        0x44, 0x88, 0x40, 0x84, 0x48, 0x6c, 0x60, 0x64, 0x68, 0x54, /* GPIO0 to GPIO9 */
        0x58, 0x5c, 0x34, 0x38, 0x30, 0x3c, 0x4c, 0x50, 0x70, 0x74, /* GPIO10 to GPIO19 */
        0x78, 0x7c, 0x80, 0x8c, 0x00, 0x24, 0x28, 0x2c, 0x00, 0x00, /* GPIO20 to GPIO27, less 24 */
        0x00, 0x00, 0x1c, 0x20, 0x14, 0x18, 0x04, 0x08, 0x0c, 0x10, /* GPIO32 to GPIO39 */
    };
    return pin >= 0 && pin < 40 && at[pin] ? &REG(IO_MUX + at[pin]) : 0;
}

/* Twelve of the pins can also be worked by the part of the chip that stays
   awake when the rest sleeps, and those have their pulls there, not in
   their pads: a bit for the pull-up, and the next one for the pull-down.
   (GPIO34 to GPIO39 can only be read, and have no pulls at all.) */
#define RTC_IO 0x3ff48400u

static inline volatile uint32_t *pin_rtc_pulls(int pin, int *up) {
    *up = 27;
    switch (pin) {
    case 25: return &REG(RTC_IO + 0x84);
    case 26: return &REG(RTC_IO + 0x88);
    case 33: return &REG(RTC_IO + 0x8c);
    case 32: *up = 22; return &REG(RTC_IO + 0x8c);
    case 4: return &REG(RTC_IO + 0x94);
    case 0: return &REG(RTC_IO + 0x98);
    case 2: return &REG(RTC_IO + 0x9c);
    case 15: return &REG(RTC_IO + 0xa0);
    case 13: return &REG(RTC_IO + 0xa4);
    case 12: return &REG(RTC_IO + 0xa8);
    case 14: return &REG(RTC_IO + 0xac);
    case 27: return &REG(RTC_IO + 0xb0);
    default: return 0;
    }
}

/* A pin's pull, wherever this pin keeps it: `pull` is PAD_PULL_UP,
   PAD_PULL_DOWN, 0, or both of them at once (which leaves a pin with
   nothing else on it at neither level). The other bits of the register
   stay as they are. */
static inline void pin_pull(int pin, uint32_t pull) {
    int up;
    volatile uint32_t *pulls = pin_rtc_pulls(pin, &up);
    volatile uint32_t *pad = pin_pad(pin);
    if (pulls) {
        uint32_t bits = (pull & PAD_PULL_UP ? 1u : 0) | (pull & PAD_PULL_DOWN ? 2u : 0);
        *pulls = (*pulls & ~(3u << up)) | bits << up;
    } else if (pad && pin < 34) {
        *pad = (*pad & ~(PAD_PULL_UP | PAD_PULL_DOWN)) | (pull & (PAD_PULL_UP | PAD_PULL_DOWN));
    }
}
static inline void pin_pull_up(int pin) { pin_pull(pin, PAD_PULL_UP); }
static inline void pin_pull_down(int pin) { pin_pull(pin, PAD_PULL_DOWN); }
static inline void pin_pull_off(int pin) { pin_pull(pin, 0); }

/* The pin is a GPIO, read, and with the pull it had. `drives` says whether
   it is an output, and `drive` of which kind: PIN_OPEN_DRAIN, or 0 for one
   that drives both ways. */
static inline void pin_mode(int pin, int drives, uint32_t drive) {
    volatile uint32_t *pad = pin_pad(pin);
    if (!pad || (drives && pin >= 34)) return;
    if (!drives) GPIO_ENABLE_CLEAR(pin / 32) = 1u << (pin % 32);
    *pad = (*pad & (PAD_PULL_UP | PAD_PULL_DOWN)) | PAD_GPIO | PAD_DRIVE | PAD_READ;
    if (!drives) return;
    GPIO_PIN(pin) = (GPIO_PIN(pin) & ~PIN_OPEN_DRAIN) | drive;
    GPIO_OUT_SELECT(pin) = 0x100;
    GPIO_ENABLE_SET(pin / 32) = 1u << (pin % 32);
}
/* An output can be read back as well: pin_read() says what is on the pin. */
static inline void pin_output(int pin) { pin_mode(pin, 1, 0); }
/* An output that drives low and never high: written 1, it lets the pin go,
   to where a pull or another such output takes it. */
static inline void pin_open_drain(int pin) { pin_mode(pin, 1, PIN_OPEN_DRAIN); }
/* An input keeps the pull it has: an ESP32 starts with some pins pulled up
   and some down, so say which is wanted (pin_pull_up and the like) and do
   not count on it. */
static inline void pin_input(int pin) { pin_mode(pin, 0, 0); }
static inline void pin_write(int pin, int high) {
    if (high) GPIO_OUT_SET(pin / 32) = 1u << (pin % 32);
    else GPIO_OUT_CLEAR(pin / 32) = 1u << (pin % 32);
}
/* (A pin that has been made neither an input nor an output may read 0
   whatever is on it: half of them start out not being read.) */
static inline int pin_read(int pin) { return (GPIO_IN(pin / 32) >> (pin % 32)) & 1; }

/* The serial port on GPIO1 and GPIO3, which is the console: 115200 baud,
   as the ROM leaves it. It holds 128 characters each way. Both processors
   print here, a character at a time: what two of them print at once comes
   out mixed. */
#define UART 0x3ff40000u
#define UART_DATA REG(UART + 0x00)
#define UART_STATUS REG(UART + 0x1c)
#define UART_ARRIVED (UART_STATUS & 0xff)        /* characters waiting to be read */
#define UART_LEAVING (UART_STATUS >> 16 & 0xff)  /* characters waiting to be sent */

static inline void put(char c) {
    while (UART_LEAVING >= 126) {}
    UART_DATA = (uint8_t)c;
}
static inline void print(const char *text) {
    for (; *text; text++) {
        if (*text == '\n') put('\r');
        put(*text);
    }
}
static inline void print_number(uint32_t n) {
    char digits[10];
    int count = 0;
    do {
        digits[count++] = '0' + n % 10;
        n /= 10;
    } while (n);
    while (count) put(digits[--count]);
}
/* What has been typed, a character at a time; -1 if nothing has. */
static inline int typed(void) { return UART_ARRIVED ? (int)(UART_DATA & 0xff) : -1; }

/* Time: a processor counts the ticks of its own clock, which is the
   board's 40 MHz crystal as long as nobody has changed it: 25 ns a tick.
   The count is 32 bits: it is back where it was after 107 seconds, so
   times are told apart by their difference, and no more than 53 seconds
   ahead. */
#define TICKS_PER_MS 40000u
#define TICKS_PER_US 40u

static inline uint32_t now(void) {
    uint32_t ticks;
    __asm__ volatile("rsr.ccount %0" : "=r"(ticks));
    return ticks;
}

/* A processor's own interrupts, a bit each: which of them may wake it. The
   clock's is number 6: it comes when the count reaches what
   `wsr.ccompare0` was given. The pins' is number 2 once pin_interrupt()
   has been called. */
#define WAKE_ON_PINS (1u << 2)
#define WAKE_ON_CLOCK (1u << 6)

/* Sleep until one of the interrupts `which` comes, or go on at once if it
   is there already; with none, sleep for good. Sleeping costs nothing,
   where going round and round to pass the time keeps the processor (and
   whatever stands in for it) busy.

   When one comes, start.S turns them all off again and the program goes
   on from here: it does not see the interrupt, it only looks for itself
   what has happened. They are held off until the very instruction that
   sleeps lets them in: one that came just before it would otherwise be
   lost, and the sleep would not end. */
static inline void wait_for(uint32_t which) {
    uint32_t before;
    __asm__ volatile("rsil %0, 1\n wsr.intenable %1\n rsync\n waiti 0"
                     : "=&r"(before) : "r"(which));
}

/* Sleep until the clock reads `when`. */
static inline void sleep_until(uint32_t when) {
    __asm__ volatile("wsr.ccompare0 %0\n esync" : : "r"(when));
    while ((int32_t)(now() - when) < 0) wait_for(WAKE_ON_CLOCK);
}
/* Sleep for so long from now. A program that has to keep step (a blink
   that is to be on time after an hour too) says when instead, with
   sleep_until(): see blink.c. */
static inline void sleep_ms(uint32_t ms) {
    uint32_t when = now();
    while (ms) {
        uint32_t step = ms > 1000 ? 1000 : ms;
        when += step * TICKS_PER_MS;
        sleep_until(when);
        ms -= step;
    }
}

/* A pin's interrupt: what on the pin is to be noticed. It is noticed from
   now on, and kept until pin_interrupted() is asked about that pin; until
   then it wakes the processor that called this from wait_for(WAKE_ON_PINS).
   (A level is noticed for as long as it lasts, and so again as soon as it
   has been asked about.) An input needs it most, and any pin that is read
   can have it. */
enum { NEVER, WHEN_RISING, WHEN_FALLING, WHEN_EITHER, WHILE_LOW, WHILE_HIGH };

/* The chip's interrupts reach a processor through a table of its own that
   says, for each of them, which of the processor's interrupts it is. The
   pins' is made number 2, which is one that is there for as long as its
   cause is. */
#define INTERRUPT_OF_PINS(second) REG(0x3ff0015cu + 0x114 * (second))

static inline void pin_interrupt(int pin, uint32_t when) {
    int second = processor();
    uint32_t to = when == NEVER ? 0 : second ? PIN_TO_SECOND : PIN_TO_FIRST;
    INTERRUPT_OF_PINS(second) = 2;
    /* What the pin did before now is forgotten before it can wake anyone. */
    GPIO_PIN(pin) = (GPIO_PIN(pin) & PIN_OPEN_DRAIN) | PIN_WHEN(when);
    GPIO_STATUS_CLEAR(pin / 32) = 1u << (pin % 32);
    GPIO_PIN(pin) |= to;
}
/* Whether what was to be noticed on this pin has happened since this was
   last asked. */
static inline int pin_interrupted(int pin) {
    uint32_t bit = 1u << (pin % 32);
    if (!(GPIO_STATUS(pin / 32) & bit)) return 0;
    GPIO_STATUS_CLEAR(pin / 32) = bit;
    return 1;
}

/* Starting again. restart() resets the processors and all of the chip but
   the part that keeps time while the rest sleeps: the ROM then loads the
   program anew, as when the power came on, and every pin is let go; but a
   pull that is kept in that part (pin_rtc_pulls) stays, and so does KEPT,
   a word for the program's own use that only the power going sets to 0.
   started_by() says why the processor last started: the numbers are the
   ROM's, which prints them too ("rst:0x3 (SW_RESET)"). */
#define RTC 0x3ff48000u
#define RTC_OPTIONS REG(RTC + 0x00)
#define RTC_RESET_STATE REG(RTC + 0x34)
#define KEPT REG(RTC + 0x4c)
enum { BY_POWER = 1, BY_RESTART = 3, BY_WATCHDOG = 7, BY_PROCESSOR_RESTART = 12 };

static inline int started_by(void) { return RTC_RESET_STATE >> (6 * processor()) & 63; }
static inline void restart(void) {
    RTC_OPTIONS |= 1u << 31;
    for (;;) {}
}

/* The second processor. It is off until this is called; then it runs
   `work`, on a stack of its own, and sleeps for good when `work` returns.
   Everything here does on the second processor what it does on the first,
   but each has a clock of its own: a time of one means nothing to the
   other. When this returns, the second processor is on its way to `work`.
   (start.S says how it gets there.) */
#define DPORT 0x3ff00000u
#define SECOND_RESET REG(DPORT + 0x2c) /* 1 holds it in reset */
#define SECOND_CLOCK REG(DPORT + 0x30) /* 1 lets its clock run */
#define SECOND_STALL REG(DPORT + 0x34) /* 1 holds it where it is */
#define SECOND_START REG(DPORT + 0x38) /* where it is to start: its ROM waits for this */

static inline void start_second(void (*work)(void)) {
    extern void _start_second(void);
    extern void (*volatile _second_work)(void);
    _second_work = work;
    SECOND_CLOCK = 1;
    SECOND_STALL = 0;
    SECOND_RESET = 1;
    SECOND_RESET = 0;
    SECOND_START = (uint32_t)_start_second;
    /* It takes the address away again when it has got there. */
    while (SECOND_START) {}
}

#endif
