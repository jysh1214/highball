/* Writes to registers that do an ESP32 no harm.

   Each of these once ended the QEMU that an ESP32 on the board runs in, or
   kept it busy for ever: a write to the random number generator, which is
   only there to be read; RSA with a modulus of 0, which is what its memory
   holds when the chip starts; and a watchdog whose clock, or whose stages,
   take no time; and the controller for SD cards, with a list of data that has
   no end and no data. This does all of it, and prints what came of it:

       random: goes on
       power: 0 0
       product: 0 0 0 42
       descriptors: 1 0 0
       watchdog: 10 0
       round and round: 0
       done

   "power" is what RSA has for 0 to the power of 0 modulo 0, with its memory
   as the chip's start left it, and for 3 to the power of 5 modulo 0. There
   is no such number, and Espressif do not say what a real ESP32 gives. Here
   it is 0.

   "product" is 6 times 7 modulo 0, 6 and 1, and then modulo 2^512 - 1, to
   see that the next one is right again. (RSA divides such a product by 2^512
   as well, which changes nothing modulo 2^512 - 1, and cannot be done modulo
   an even number: the first two are 0 for want of anything better.)

   "descriptors": what is to go to an SD card the controller finds by a list
   of descriptors, each of which has the address of some data, that of the
   next, and a bit which says that it is the controller's until this has gone
   through it. The first is without data, and in registers of a timer which
   stands still: what it has at the place of that bit cannot be changed by
   writing to it, and as the next it has itself. The other two are in memory:
   one without data, as the first of a list may be, and one with all of it.
   The numbers are the bits as they are afterwards. (There is no card.)

   "watchdog" is after how many tenths of a millisecond it calls: first with
   a prescaler of 0, which counts for 1, and stages of 40000 ticks, each of
   them a tick of the 40 MHz clock then; and with a prescaler of 1 and stages
   of 0 ticks, which last one. In the second case it goes round all four of its
   stages ten million times a second, and calls every time. The last number
   is what the five registers hold that were set to 0. */
#include "esp32.h"

#define RANDOM REG(0x3ff75144u)

/* RSA, for numbers of 512 bits, which is what it takes unless told otherwise */
#define RSA 0x3ff02000u
#define WORDS 16
#define RSA_MODULUS(n) REG(RSA + 0x000 + 4 * (n))
#define RSA_RESULT(n) REG(RSA + 0x200 + 4 * (n)) /* and the second of two factors */
#define RSA_EXPONENT(n) REG(RSA + 0x400 + 4 * (n))
#define RSA_NUMBER(n) REG(RSA + 0x600 + 4 * (n))
#define RSA_POWER_START REG(RSA + 0x808)
#define RSA_PRODUCT_START REG(RSA + 0x810)
#define RSA_THROUGH REG(RSA + 0x814)

#define SD 0x3ff68000u
#define SD_CONTROL REG(SD + 0x00)
#define SD_BLOCK_BYTES REG(SD + 0x1c)
#define SD_BYTES REG(SD + 0x20)
#define SD_COMMAND REG(SD + 0x2c)
#define SD_FIRST REG(SD + 0x88) /* where the first descriptor is */
#define SD_BY_DESCRIPTORS (1u << 5)
#define SD_WRITE_BLOCKS (1u << 31 | 1u << 10 | 1u << 9 | 25)
#define THE_CONTROLLERS (1u << 31)

#define TIMERS 0x3ff5f000u
#define TIMER_CONFIG REG(TIMERS + 0x00)
#define TIMER_COUNT REG(TIMERS + 0x04) /* as it was when last taken; more behind it */
#define TIMER_COUNT_TAKE REG(TIMERS + 0x0c)
#define TIMER_ALARM REG(TIMERS + 0x10)
#define TIMER_LOAD REG(TIMERS + 0x18)
#define TIMER_LOAD_NOW REG(TIMERS + 0x20)
#define WATCHDOG_CONFIG REG(TIMERS + 0x48)
#define WATCHDOG_PRESCALE REG(TIMERS + 0x4c)
#define WATCHDOG_AFTER(stage) REG(TIMERS + 0x50 + 4 * (stage))
#define WATCHDOG_FEED REG(TIMERS + 0x60)
#define WATCHDOG_KEY REG(TIMERS + 0x64)
#define TIMERS_CALLS REG(TIMERS + 0x9c)
#define TIMERS_CALLS_CLEAR REG(TIMERS + 0xa4)
#define WATCHDOG_CALLS (1u << 2)

/* The result, once RSA says that it is through: its words, all of them in
   one, which for a small number is the number. */
static uint32_t rsa_result(void) {
    while (!RSA_THROUGH) {}
    RSA_THROUGH = 1;
    uint32_t all = 0;
    for (int i = 0; i < WORDS; i++) all |= RSA_RESULT(i);
    return all;
}

static uint32_t product(uint32_t low, uint32_t rest) {
    for (int i = 0; i < WORDS; i++) {
        RSA_MODULUS(i) = i ? rest : low;
        RSA_NUMBER(i) = i ? 0 : 6;
        RSA_RESULT(i) = i ? 0 : 7;
    }
    RSA_PRODUCT_START = 1;
    return rsa_result();
}

static void sd_write(volatile uint32_t *first) {
    SD_CONTROL = SD_BY_DESCRIPTORS;
    SD_BLOCK_BYTES = SD_BYTES = 512;
    SD_FIRST = (uint32_t)first;
    SD_COMMAND = SD_WRITE_BLOCKS;
    while (SD_COMMAND >> 31) {}
}

/* The watchdog of the first timer group, set to call at the end of the first
   of its stages and to do nothing at the end of the others: how long it is
   until it has called, in ticks of the processor's clock. */
static uint32_t watchdog(uint32_t prescaler, uint32_t stage) {
    WATCHDOG_KEY = 0x50d83aa1;
    WATCHDOG_PRESCALE = prescaler << 16;
    for (int i = 0; i < 4; i++) WATCHDOG_AFTER(i) = stage;
    TIMERS_CALLS_CLEAR = WATCHDOG_CALLS;
    WATCHDOG_CONFIG = 1u << 31 | 1u << 29 | 1u << 21;
    uint32_t begun = now();
    WATCHDOG_FEED = 1;
    while (!(TIMERS_CALLS & WATCHDOG_CALLS)) {}
    return now() - begun;
}

int main(void) {
    RANDOM = 1;
    uint32_t one = RANDOM, two = RANDOM;
    print(one != two ? "random: goes on\n" : "random: is stuck\n");

    print("power: ");
    RSA_POWER_START = 1;
    print_number(rsa_result());
    for (int i = 0; i < WORDS; i++) RSA_RESULT(i) = 0xffffffff;
    RSA_NUMBER(0) = 3;
    RSA_EXPONENT(0) = 5;
    RSA_POWER_START = 1;
    print(" ");
    print_number(rsa_result());

    print("\nproduct: ");
    print_number(product(0, 0));
    print(" ");
    print_number(product(6, 0));
    print(" ");
    print_number(product(1, 0));
    print(" ");
    print_number(product(0xffffffff, 0xffffffff));

    print("\ndescriptors: ");
    TIMER_CONFIG = 0;
    TIMER_LOAD = THE_CONTROLLERS;
    TIMER_LOAD_NOW = 1;
    TIMER_COUNT_TAKE = 1;
    TIMER_ALARM = (uint32_t)&TIMER_COUNT;
    sd_write(&TIMER_COUNT);
    print_number(TIMER_COUNT >> 31);
    static volatile uint32_t list[2][4]; /* the bit, the length, the data, the next */
    list[0][0] = list[1][0] = THE_CONTROLLERS;
    list[0][3] = (uint32_t)list[1];
    list[1][1] = 512;
    list[1][2] = (uint32_t)list; /* anything will do */
    sd_write(list[0]);
    for (int i = 0; i < 2; i++) {
        print(" ");
        print_number(list[i][0] >> 31);
    }

    print("\nwatchdog: ");
    print_number(watchdog(0, 40000) / (TICKS_PER_MS / 10));
    uint32_t left = WATCHDOG_PRESCALE;
    print(" ");
    print_number(watchdog(1, 0) / (TICKS_PER_MS / 10));
    print("\nround and round: ");
    for (int i = 0; i < 100; i++) {
        TIMERS_CALLS_CLEAR = WATCHDOG_CALLS;
        while (!(TIMERS_CALLS & WATCHDOG_CALLS)) {}
    }
    sleep_ms(1);
    for (int i = 0; i < 4; i++) left |= WATCHDOG_AFTER(i);
    print_number(left);
    WATCHDOG_CONFIG = 0;
    WATCHDOG_KEY = 0;
    print("\ndone\n");
    return 0;
}
