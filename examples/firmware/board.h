/* The computer module, as a program with no operating system sees it.
 *
 * A 64-bit RISC-V processor (RV64GC) that runs a thousand million
 * instructions a second, with memory from 0x80000000 and four devices:
 *
 *   0x02000000  timer        counts tenths of a microsecond
 *   0x10000000  serial port  what is written here shows on the console,
 *                            and what is typed there can be read here
 *   0x10012000  pins         GP0 to GP15, one bit each in every register
 *   0x50000000  screen       640 x 480 pixels of 32 bits, top row first
 *
 * The pins work in time slices of 5 us: they are read when a slice begins,
 * and what a program does to them shows on the board within the slice. So
 * after changing a pin, or switching a pull-up on, give it 5 us before
 * reading what the board made of it.
 */
#ifndef BOARD_H
#define BOARD_H

#include <stdint.h>

#define REG32(address) (*(volatile uint32_t *)(address))
#define REG64(address) (*(volatile uint64_t *)(address))

/* The pins: the register map of SiFive's GPIO block. */
#define GPIO_INPUT REG32(0x10012000)     /* what the enabled inputs read */
#define GPIO_INPUT_EN REG32(0x10012004)  /* which pins are read at all */
#define GPIO_OUTPUT_EN REG32(0x10012008) /* which pins are outputs */
#define GPIO_OUTPUT REG32(0x1001200c)    /* what the outputs drive */
#define GPIO_PULLUP REG32(0x10012010)    /* which inputs are pulled up */
#define GPIO_RISE_IE REG32(0x10012018)   /* interrupt when a pin goes high ... */
#define GPIO_RISE_IP REG32(0x1001201c)   /* ... and which have (write 1 to clear) */
#define GPIO_FALL_IE REG32(0x10012020)   /* the same for a pin going low */
#define GPIO_FALL_IP REG32(0x10012024)
#define GP(n) (1u << (n))

/* The interrupt controller: a PLIC. Pin n is interrupt GPIO_IRQ(n), and the
   serial port is interrupt UART_IRQ. */
#define GPIO_IRQ(n) (8 + (n))
#define UART_IRQ 1
#define PLIC_PRIORITY(irq) REG32(0x0c000000 + 4 * (irq))
#define PLIC_ENABLE REG32(0x0c002000)
#define PLIC_THRESHOLD REG32(0x0c200000)
#define PLIC_CLAIM REG32(0x0c200004) /* read: which interrupt; write it back when done */

/* The timer. */
#define MTIME REG64(0x0200bff8)
#define MTIMECMP REG64(0x02004000)
#define TICKS_PER_US 10
#define TICKS_PER_MS 10000

/* The serial port: a 16550. */
#define UART_DATA (*(volatile uint8_t *)0x10000000)       /* write to send, read what came */
#define UART_INTERRUPTS (*(volatile uint8_t *)0x10000001) /* 1: interrupt when something came */
#define UART_BUFFER (*(volatile uint8_t *)0x10000002)     /* 1: take in what is typed */
#define UART_STATUS (*(volatile uint8_t *)0x10000005)
#define UART_READY 0x20    /* there is room to send */
#define UART_RECEIVED 0x01 /* something came, and waits in UART_DATA */

/* The screen: a pixel is 0x00BBGGRR. */
#define SCREEN ((volatile uint32_t *)0x50000000)
#define SCREEN_WIDTH 640
#define SCREEN_HEIGHT 480
#define RGB(r, g, b) ((uint32_t)(r) | (uint32_t)(g) << 8 | (uint32_t)(b) << 16)

static inline void put(char character) {
    while (!(UART_STATUS & UART_READY)) {}
    UART_DATA = character;
}

static inline void print(const char *text) {
    for (; *text; text++) put(*text);
}

/* Start taking in what is typed at the console. Until this is called the
   serial port only sends, and what is typed waits. */
static inline void listen(void) { UART_BUFFER = 1; }

/* The next character that was typed, or -1 if there is none. */
static inline int typed(void) { return UART_STATUS & UART_RECEIVED ? UART_DATA : -1; }

static inline void print_number(unsigned long number) {
    char digits[21];
    char *digit = digits + sizeof digits - 1;
    *digit = 0;
    do *--digit = '0' + number % 10; while (number /= 10);
    print(digit);
}

static inline uint64_t now(void) { return MTIME; }

/* Which interrupts may wake the processor: the timer's, or those of the
   devices behind the interrupt controller (the pins, the serial port). */
#define WAKE_ON_TIMER 0x80UL
#define WAKE_ON_DEVICES 0x800UL
static inline void wake_on(unsigned long what) { __asm__ volatile("csrs mie, %0" : : "r"(what)); }
static inline void no_wake_on(unsigned long what) { __asm__ volatile("csrc mie, %0" : : "r"(what)); }

/* Stop the processor until an interrupt that may wake it is pending. The
   interrupt is not taken: the program goes on from here and looks for
   itself what it was. */
static inline void sleep(void) { __asm__ volatile("wfi"); }

/* Sleep until the timer reads `when`. */
static inline void sleep_until(uint64_t when) {
    MTIMECMP = when;
    wake_on(WAKE_ON_TIMER);
    while ((int64_t)(MTIME - when) < 0) sleep();
    no_wake_on(WAKE_ON_TIMER);
}

static inline void sleep_ms(unsigned ms) { sleep_until(now() + (uint64_t)ms * TICKS_PER_MS); }

static inline void fill(int x, int y, int width, int height, uint32_t color) {
    for (int row = y; row < y + height; row++)
        for (int column = x; column < x + width; column++) SCREEN[row * SCREEN_WIDTH + column] = color;
}

#endif
