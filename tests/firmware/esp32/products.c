/* One RSA multiplication after the other, for as long as the ESP32 is on:
   6 times 7 modulo 8, in numbers of 4096 bits. It prints a dot after every
   thousand.

   What matters here is not what comes of it (modulo an even number RSA
   gives nothing of use; see harmless.c) but what it costs the QEMU that
   the ESP32 runs in: that takes memory for the numbers each time, and has
   to give all of it back. */
#include "esp32.h"

#define RSA 0x3ff02000u
#define WORDS 128
#define RSA_MODULUS(n) REG(RSA + 0x000 + 4 * (n))
#define RSA_RESULT(n) REG(RSA + 0x200 + 4 * (n)) /* and the second of the two factors */
#define RSA_NUMBER(n) REG(RSA + 0x600 + 4 * (n))
#define RSA_PRODUCT_LENGTH REG(RSA + 0x80c) /* 7: numbers of 4096 bits */
#define RSA_PRODUCT_START REG(RSA + 0x810)
#define RSA_THROUGH REG(RSA + 0x814)

int main(void) {
    for (int i = 0; i < WORDS; i++) {
        RSA_MODULUS(i) = i ? 0 : 8;
        RSA_NUMBER(i) = i ? 0 : 6;
        RSA_RESULT(i) = i ? 0 : 7;
    }
    RSA_PRODUCT_LENGTH = 7;
    for (;;) {
        for (int i = 0; i < 1000; i++) {
            RSA_PRODUCT_START = 1;
            while (!RSA_THROUGH) {}
            RSA_THROUGH = 1;
        }
        print(".");
    }
}
