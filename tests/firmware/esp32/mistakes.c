/* Mistakes that an ESP32 says nothing of.

   A program that reads the serial port when nothing has arrived gets a byte
   of no meaning, and that is all that comes of it. The same goes for every
   other mistake here: the chip does not complain. The QEMU that an ESP32 on
   the board runs in did, on its standard error, each time.

   This makes all of those that a program can make there, and prints "done".
   The last is one that a program can make only once: it burns eFuses of a
   sort that this QEMU does not know. */
#include "esp32.h"

#define I2C 0x3ff53000u
#define I2C_CONTROL REG(I2C + 0x04)
#define I2C_FIFO_CONFIG REG(I2C + 0x18)
#define I2C_DATA REG(I2C + 0x1c)
#define I2C_COMMAND(n) REG(I2C + 0x58 + 4 * (n))
#define I2C_MASTER (1u << 4)
#define I2C_GO (1u << 5)
#define I2C_SEND (1u << 11) /* and how many bytes */
#define I2C_RECEIVE (2u << 11)
#define I2C_STOP (3u << 11)
#define I2C_NO_SUCH_COMMAND (7u << 11)

#define RSA 0x3ff02000u
#define RSA_RESULT(n) REG(RSA + 0x200 + 4 * (n)) /* and the second of two factors */
#define RSA_NUMBER(n) REG(RSA + 0x600 + 4 * (n))
#define RSA_PRODUCT_LENGTH REG(RSA + 0x80c)
#define RSA_PRODUCT_START REG(RSA + 0x810)
#define RSA_THROUGH REG(RSA + 0x814)

#define SD 0x3ff68000u
#define SD_CONTROL REG(SD + 0x00)
#define SD_BLOCK_BYTES REG(SD + 0x1c)
#define SD_BYTES REG(SD + 0x20)
#define SD_COMMAND REG(SD + 0x2c)
#define SD_FIRST REG(SD + 0x88) /* where the first of its descriptors is */
#define SD_BY_DESCRIPTORS (1u << 5)
#define SD_WRITE_BLOCKS (1u << 31 | 1u << 10 | 1u << 9 | 25)

/* This QEMU has a frame buffer where an ESP32 has nothing. Its first register
   is there to be read. */
#define NOT_THERE REG(0x21000000u)

#define EFUSE 0x3ff5a000u
#define EFUSE_BURN(n) REG(EFUSE + 0x1c + 4 * (n)) /* what the next burning adds to word n */
#define EFUSE_MODE REG(EFUSE + 0xfc)
#define EFUSE_COMMAND REG(EFUSE + 0x104)
#define ENCRYPTED_ONCE (1u << 20)  /* in word 0 */
#define OTHER_CODING (1u << 0)     /* in word 6 */

static void rsa_product(uint32_t length) {
    RSA_PRODUCT_LENGTH = length;
    RSA_PRODUCT_START = 1;
    while (!RSA_THROUGH) {}
    RSA_THROUGH = 1;
}

static void efuse(uint32_t mode, uint32_t command) {
    EFUSE_MODE = mode;
    EFUSE_COMMAND = command;
    while (EFUSE_COMMAND) {}
}

int main(void) {
    (void)UART_DATA; /* nothing has arrived */
    (void)I2C_DATA;
    NOT_THERE = 0;

    I2C_COMMAND(0) = I2C_SEND | 1;     /* there is nothing to send */
    I2C_COMMAND(1) = I2C_RECEIVE | 33; /* there is room for 32 */
    I2C_COMMAND(2) = I2C_NO_SUCH_COMMAND;
    I2C_COMMAND(3) = I2C_STOP;
    I2C_CONTROL = I2C_MASTER | I2C_GO;
    for (int i = 0; i < 33; i++) I2C_DATA = 0;
    /* (Two ways to work that an ESP32 has, and this QEMU has not:) */
    I2C_CONTROL = 0;
    I2C_FIFO_CONFIG = 1u << 10;

    rsa_product(0); /* modulo 0, which is what is in its memory */
    for (int i = 0; i < 128; i++) RSA_NUMBER(i) = RSA_RESULT(i) = 0xffffffffu;
    rsa_product(15); /* longer than its memory */

    SD_CONTROL = SD_BY_DESCRIPTORS;
    SD_BLOCK_BYTES = SD_BYTES = 512;
    SD_FIRST = SD; /* among its own registers */
    SD_COMMAND = SD_WRITE_BLOCKS;
    while (SD_COMMAND >> 31) {}

    EFUSE_BURN(0) = ENCRYPTED_ONCE;
    EFUSE_BURN(6) = OTHER_CODING;
    efuse(0x5a5a, 2); /* burn them */
    efuse(0x5aa5, 1); /* and read them again */

    print("done\n");
    return 0;
}
