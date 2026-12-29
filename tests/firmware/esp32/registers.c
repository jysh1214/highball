/* What a register of the ESP32 has no room for, and what it has no meaning
   for.

   A register often has fewer bits than the 32 that are written to it, and
   sometimes a value for which there is nothing. An ESP32 drops the bits
   that it does not have, and what it makes of the value is its own affair:
   but it goes on. This writes such values to some of the ESP32's devices,
   has each do its work, and prints what came of it:

       rsa: 243 243
       aes: 3561744742
       i2c: 128 128 128 1
       seventeenth: 0 128
       flash: 3455403936 173837065
       clocks: they go on
       done

   RSA is asked for 3 to the power of 5, modulo 1000007, and for 27 times 9,
   the length of the numbers being given with every bit set that its
   registers do not have. (A real one has to be given two more numbers for
   the first, which one on the board does without.)

   AES is started before it was told what to do and with a key of which
   length, and does then what it does when it is told 0: it encrypts with a
   key of 128 bits. This is the first word of what a zero encrypted with a
   key of zeros comes to.

   An I2C controller is to send 255 bytes and has been given one, then to
   send one and has been given none, and then to send none and has been given
   one, which it still has afterwards. 128 is what it says when it is through
   with its commands. It has sixteen registers for them, and at the place of
   a seventeenth nothing: that is what is read there after something was
   written to it, and then the second controller, whose registers lie
   elsewhere, does its work as the first did.

   The flash encryption has registers for 32 bytes, and encrypts them in two
   halves. With no key in its eFuses, which is a key of zeros, these are the
   first words of the two that the numbers from 0 to 7 come to in the last
   sector of the flash: what Espressif's own tool, espsecure, makes of them.

   The real-time clock is told to go by the fourth of its three sources, and
   the processors to go at the fourth of their three speeds. What a real
   ESP32 does then Espressif do not say. Here the first goes on, and the
   processors go as fast as at the third. */
#include "esp32.h"

#define AES 0x3ff01000u
#define AES_START REG(AES + 0x00)
#define AES_IDLE REG(AES + 0x04)
#define AES_TEXT(n) REG(AES + 0x30 + 4 * (n))

#define RSA 0x3ff02000u
#define RSA_MODULUS(n) REG(RSA + 0x000 + 4 * (n))
#define RSA_RESULT(n) REG(RSA + 0x200 + 4 * (n))
#define RSA_EXPONENT(n) REG(RSA + 0x400 + 4 * (n))
#define RSA_NUMBER(n) REG(RSA + 0x600 + 4 * (n))
#define RSA_POWER_LENGTH REG(RSA + 0x804) /* 3 bits: 0 for numbers of 512 bits */
#define RSA_POWER_START REG(RSA + 0x808)
#define RSA_PRODUCT_LENGTH REG(RSA + 0x80c) /* 4 bits: 9 for a product of two such */
#define RSA_PRODUCT_START REG(RSA + 0x810)
#define RSA_THROUGH REG(RSA + 0x814)

#define I2C 0x3ff53000u
#define SECOND_I2C 0x3ff67000u
#define I2C_CONTROL(i2c) REG((i2c) + 0x04)
#define I2C_WAITING(i2c) (REG((i2c) + 0x08) >> 18 & 63) /* bytes to send */
#define I2C_DATA(i2c) REG((i2c) + 0x1c)
#define I2C_EVENTS(i2c) REG((i2c) + 0x20)
#define I2C_EVENTS_CLEAR(i2c) REG((i2c) + 0x24)
#define I2C_COMMAND(i2c, n) REG((i2c) + 0x58 + 4 * (n))
#define I2C_GO (1u << 5 | 1u << 4)
#define I2C_THROUGH (1u << 7)
#define I2C_START (0u << 11)
#define I2C_SEND (1u << 11) /* and how many bytes */
#define I2C_STOP (3u << 11)

#define FLASH 0x3ff42000u
#define FLASH_COMMAND REG(FLASH + 0x00)
#define FLASH_ADDRESS REG(FLASH + 0x04) /* its top byte: how many bytes to program */
#define FLASH_STATUS REG(FLASH + 0x10)
#define FLASH_USER1 REG(FLASH + 0x20)     /* its top six bits: bits of address, less one */
#define FLASH_READ_BITS REG(FLASH + 0x2c) /* less one */
#define FLASH_DATA(n) REG(FLASH + 0x80 + 4 * (n))
#define READ (1u << 31)
#define WRITE_ENABLE (1u << 30)
#define READ_STATUS (1u << 27)
#define PROGRAM (1u << 25)
#define LAST_SECTOR 0x3ff000u /* nothing is in it */

#define ENCRYPTION 0x3ff5b000u
#define ENCRYPTION_TEXT(n) REG(ENCRYPTION + 4 * (n))
#define ENCRYPTION_START REG(ENCRYPTION + 0x20)
#define ENCRYPTION_ADDRESS REG(ENCRYPTION + 0x24)
#define ENCRYPTION_THROUGH REG(ENCRYPTION + 0x28)
#define ENCRYPTION_ALLOW REG(DPORT + 0xc8)
#define WHAT_IS_PROGRAMMED (1u << 8)

#define PROCESSOR_SPEED REG(0x3ff0003cu) /* 2 bits */
#define RTC_TIME_TAKE REG(RTC + 0x0c)
#define RTC_TIME REG(RTC + 0x10)
#define RTC_CLOCKS REG(RTC + 0x70) /* its top two bits: the source of the slow clock */
#define FROM_THE_PLL (1u << 27)    /* the processors go by PROCESSOR_SPEED */

static uint32_t rsa_result(void) {
    while (!RSA_THROUGH) {}
    RSA_THROUGH = 1;
    return RSA_RESULT(0);
}

/* A start, so many bytes to send, and a stop: what the controller says when
   it is through. */
static uint32_t i2c_send(uint32_t i2c, uint32_t bytes) {
    I2C_COMMAND(i2c, 0) = I2C_START;
    I2C_COMMAND(i2c, 1) = I2C_SEND | bytes;
    I2C_COMMAND(i2c, 2) = I2C_STOP;
    I2C_CONTROL(i2c) = I2C_GO;
    while (!(I2C_EVENTS(i2c) & I2C_THROUGH)) {}
    uint32_t events = I2C_EVENTS(i2c);
    I2C_EVENTS_CLEAR(i2c) = events;
    return events;
}

static void flash(uint32_t command) {
    FLASH_COMMAND = command;
    while (FLASH_COMMAND & command) {}
}

static uint32_t rtc_time(void) {
    RTC_TIME_TAKE = 1u << 31;
    while (!(RTC_TIME_TAKE & 1u << 30)) {}
    return RTC_TIME;
}

/* What the processor counts at this speed while it does something. */
static uint32_t ticks_at(uint32_t speed) {
    PROCESSOR_SPEED = speed;
    RTC_CLOCKS |= FROM_THE_PLL;
    uint32_t begun = now();
    for (volatile int i = 0; i < 1000; i++) {}
    uint32_t took = now() - begun;
    RTC_CLOCKS &= ~FROM_THE_PLL;
    PROCESSOR_SPEED = 0;
    return took;
}

int main(void) {
    for (int i = 0; i < 128; i++)
        RSA_MODULUS(i) = RSA_RESULT(i) = RSA_EXPONENT(i) = RSA_NUMBER(i) = 0;
    RSA_NUMBER(0) = 3;
    RSA_EXPONENT(0) = 5;
    RSA_MODULUS(0) = 1000007;
    RSA_POWER_LENGTH = 0xfffffff8u | 0;
    RSA_POWER_START = 1;
    print("rsa: ");
    print_number(rsa_result());
    RSA_NUMBER(0) = 27;
    RSA_RESULT(0) = 0;
    RSA_RESULT(16) = 9; /* the second of the two goes here, behind 512 zeros */
    RSA_PRODUCT_LENGTH = 0xfffffff0u | 9;
    RSA_PRODUCT_START = 1;
    print(" ");
    print_number(rsa_result());

    AES_START = 1;
    while (!AES_IDLE) {}
    print("\naes: ");
    print_number(AES_TEXT(0));

    print("\ni2c: ");
    I2C_DATA(I2C) = 0x48 << 1; /* for whoever is at 0x48 */
    print_number(i2c_send(I2C, 255));
    print(" ");
    print_number(i2c_send(I2C, 1));
    print(" ");
    I2C_DATA(I2C) = 0x48 << 1;
    print_number(i2c_send(I2C, 0));
    print(" ");
    print_number(I2C_WAITING(I2C));

    print("\nseventeenth: ");
    I2C_COMMAND(I2C, 16) = 0x1234;
    print_number(I2C_COMMAND(I2C, 16));
    print(" ");
    I2C_DATA(SECOND_I2C) = 0x48 << 1;
    print_number(i2c_send(SECOND_I2C, 1));

    for (int i = 0; i < 8; i++) ENCRYPTION_TEXT(i) = i;
    ENCRYPTION_ADDRESS = LAST_SECTOR;
    ENCRYPTION_START = 1;
    while (!ENCRYPTION_THROUGH) {}
    ENCRYPTION_ALLOW = WHAT_IS_PROGRAMMED;
    flash(WRITE_ENABLE);
    FLASH_USER1 = (FLASH_USER1 & 0x03ffffffu) | 23u << 26;
    FLASH_ADDRESS = LAST_SECTOR | 32u << 24;
    flash(PROGRAM);
    do flash(READ_STATUS);
    while (FLASH_STATUS & 1);
    ENCRYPTION_ALLOW = 0;
    FLASH_READ_BITS = 8 * 32 - 1;
    FLASH_ADDRESS = LAST_SECTOR;
    flash(READ);
    print("\nflash: ");
    print_number(FLASH_DATA(0));
    print(" ");
    print_number(FLASH_DATA(4));

    print("\nclocks: ");
    RTC_CLOCKS |= 3u << 30;
    uint32_t begun = rtc_time();
    sleep_ms(1);
    int right = rtc_time() != begun;
    uint32_t third = ticks_at(2), fourth = ticks_at(3);
    /* (Give or take the turn of the other processor.) */
    if (fourth < third / 2 || fourth > third * 2) right = 0;
    print(right ? "they go on\n" : "they do not go on\n");
    print("done\n");
    return 0;
}
