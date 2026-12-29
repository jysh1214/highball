/* More than an SPI controller's buffer holds, received and sent at once.

   The ESP32's SPI controllers have a buffer of 64 bytes each, and for the
   length of a transfer a register that has room for 2 MB. When the buffer
   is full, what an ESP32 receives goes on from its beginning, as often as
   it has to: byte n of a transfer is put at n modulo 64, and at the end
   the last 64 are there.

   First this writes 256 bytes to the flash, no two alike. Then it reads:
   more every time, up to the last of those. For each it prints

       beyond: 4096 bytes read: the last 64 of them

   if those are what the buffer has, and "something else" if they are not.
   After each it looks at the buffers of the two controllers that have
   nothing to do with the flash, which are to have kept what was put into
   them; if they have not, it says so.

   Then it erases the last sector of the flash, of 4 MB, by the address of
   its last byte, which stands for the whole of it, and writes 255 bytes
   there from the buffer. (Those are the buffer four times, less the last
   byte, if it is sent as it is filled; Espressif do not say.) It prints

       beyond: the last sector is erased
       beyond: 255 bytes written: the buffer four times

   And one of the other two sends 64 bytes and receives as many while it
   does. There is nothing on its bus to answer, which here is zeros:

       beyond: received while sending: zeros

   It does so again and receives 4, which leaves the other 60 as they were.
   The flash's controller programs four bytes and receives eight: with the
   last four of them it sends zeros, and the flash takes them for data.

       beyond: 64 sent and 4 received: the first 4 are zeros
       beyond: 4 sent and 8 received: 4 of them in the flash, and zeros

   An address, too, can be longer than the register it is sent from, which
   has 32 bits. The flash takes the first 24 of any. With 40 bits, this reads
   four bytes, two of which go by while the address is still being sent, and
   erases a sector and then a block of 64 KB; with 64 bits, it programs what
   follows the 24 as data: the register's last byte, and then zeros. (A real
   ESP32 has another register for them, which holds zeros unless a program
   has written to it.)

       beyond: 40 bits of address: read, sector erased, block erased
       beyond: 64 bits of address: the register, and zeros

   The registers for the lengths have 24 bits, whatever is written to them:

       beyond: the longest transfer: 16777215 16777215

   Last it sleeps for a millisecond, and prints "done". */
#include "esp32.h"

/* The flash's controller, and the two that a program has for itself. */
#define FLASH 0x3ff42000u
#define SPI2 0x3ff64000u
#define SPI3 0x3ff65000u

#define COMMAND(spi) REG((spi) + 0x00)
#define ADDRESS(spi) REG((spi) + 0x04)    /* its top byte: how many bytes to program */
#define STATUS(spi) REG((spi) + 0x10)
#define USER(spi) REG((spi) + 0x1c)       /* what a transfer of one's own is made of */
#define USER1(spi) REG((spi) + 0x20)      /* its top six bits: bits of address, less one */
#define USER2(spi) REG((spi) + 0x24)      /* the command, and its bits, less one */
#define SEND_BITS(spi) REG((spi) + 0x28)  /* less one */
#define READ_BITS(spi) REG((spi) + 0x2c)  /* less one */
#define DATA(spi, n) REG((spi) + 0x80 + 4 * (n))
/* COMMAND */
#define READ (1u << 31)
#define WRITE_ENABLE (1u << 30)
#define READ_STATUS (1u << 27)
#define PROGRAM (1u << 25)
#define ERASE_SECTOR (1u << 24)
#define ERASE_BLOCK (1u << 23)
#define OWN (1u << 18)
/* USER */
#define WITH_COMMAND (1u << 31)
#define WITH_ADDRESS (1u << 30)
#define WITH_CYCLES (1u << 29)
#define RECEIVE (1u << 28)
#define SEND (1u << 27)
#define AT_ONCE (1u << 0)

#define FLASH_SIZE (4u << 20)
#define LAST_SECTOR (FLASH_SIZE - 4096)
#define ALL_BYTES (LAST_SECTOR - 4096) /* where the 256 are, 0 to 255 */

static void command(uint32_t spi, uint32_t which) {
    COMMAND(spi) = which;
    while (COMMAND(spi) & which) {}
}

static void change(uint32_t which, uint32_t address) {
    command(FLASH, WRITE_ENABLE);
    ADDRESS(FLASH) = address;
    command(FLASH, which);
    do command(FLASH, READ_STATUS);
    while (STATUS(FLASH) & 1);
}

static void address_bits(uint32_t bits) {
    USER1(FLASH) = (USER1(FLASH) & 0x03ffffffu) | (bits - 1) << 26;
}

/* A page program as a transfer of one's own. The first bit of the address is
   the highest. */
static void program_by_hand(uint32_t address, uint32_t bits, uint32_t with) {
    command(FLASH, WRITE_ENABLE);
    USER(FLASH) = WITH_COMMAND | WITH_ADDRESS | with;
    USER1(FLASH) = (bits - 1) << 26 | 7; /* and 8 cycles, if it is with those */
    USER2(FLASH) = 7u << 28 | 0x02;
    ADDRESS(FLASH) = address;
    command(FLASH, OWN);
    do command(FLASH, READ_STATUS);
    while (STATUS(FLASH) & 1);
    address_bits(24);
}

static void read_up_to(uint32_t end, uint32_t bytes) {
    READ_BITS(FLASH) = 8 * bytes - 1;
    ADDRESS(FLASH) = end - bytes;
    command(FLASH, READ);
}

static uint8_t in_buffer(uint32_t n) { return DATA(FLASH, n / 4) >> 8 * (n % 4); }

/* 64 bytes that count up from `first`. */
static void count_from(uint32_t first) {
    for (uint32_t i = 0; i < 16; i++) DATA(FLASH, i) = 0x03020100u + 0x01010101u * (first + 4 * i);
}

static void fill(uint32_t spi) {
    for (int i = 0; i < 16; i++) DATA(spi, i) = spi + i;
}
static int kept(uint32_t spi) {
    for (int i = 0; i < 16; i++)
        if (DATA(spi, i) != spi + i) return 0;
    return 1;
}

int main(void) {
    static const uint32_t lengths[] = {64, 100, 128, 4096, 65536, 2u << 20};
    int right;
    address_bits(24);
    for (uint32_t at = 0; at < 256; at += 64) {
        count_from(at);
        change(PROGRAM, (ALL_BYTES + at) | 64u << 24);
    }
    fill(SPI2);
    fill(SPI3);

    for (unsigned n = 0; n < sizeof lengths / sizeof *lengths; n++) {
        uint32_t bytes = lengths[n];
        print("beyond: ");
        print_number(bytes);
        print(" bytes read: ");
        read_up_to(ALL_BYTES + 256, bytes);
        right = 1;
        for (uint32_t i = 0; i < 64; i++)
            if (in_buffer((bytes + i) % 64) != 192 + i) right = 0;
        print(right ? "the last 64 of them\n" : "something else\n");
        if (!kept(SPI2) || !kept(SPI3)) print("beyond: another controller has changed\n");
    }

    /* Something has to be there for an erase to be seen. */
    DATA(FLASH, 0) = 0;
    change(PROGRAM, LAST_SECTOR | 4u << 24);
    change(ERASE_SECTOR, FLASH_SIZE - 1);
    read_up_to(LAST_SECTOR + 4, 4);
    print(DATA(FLASH, 0) == 0xffffffffu ? "beyond: the last sector is erased\n" : "beyond: the last sector is not erased\n");

    count_from(0);
    change(PROGRAM, LAST_SECTOR | 255u << 24);
    right = 1;
    for (uint32_t block = 0; block < 4; block++) {
        read_up_to(LAST_SECTOR + 64 * (block + 1), 64);
        for (uint32_t i = 0; i < 64; i++)
            if (in_buffer(i) != (64 * block + i == 255 ? 0xff : i)) right = 0;
    }
    print("beyond: 255 bytes written: ");
    print(right ? "the buffer four times\n" : "something else\n");

    USER(SPI2) = SEND | RECEIVE | AT_ONCE;
    SEND_BITS(SPI2) = READ_BITS(SPI2) = 8 * 64 - 1;
    command(SPI2, OWN);
    right = 1;
    for (int i = 0; i < 16; i++)
        if (DATA(SPI2, i) != 0) right = 0;
    print("beyond: received while sending: ");
    print(right ? "zeros\n" : "something else\n");

    fill(SPI2);
    READ_BITS(SPI2) = 8 * 4 - 1;
    command(SPI2, OWN);
    right = DATA(SPI2, 0) == 0;
    DATA(SPI2, 0) = SPI2;
    if (!kept(SPI2)) right = 0;
    print("beyond: 64 sent and 4 received: ");
    print(right ? "the first 4 are zeros\n" : "something else\n");

    change(ERASE_SECTOR, LAST_SECTOR);
    count_from(1);
    SEND_BITS(FLASH) = 8 * 4 - 1;
    READ_BITS(FLASH) = 8 * 8 - 1;
    program_by_hand(LAST_SECTOR << 8, 24, SEND | RECEIVE | AT_ONCE);
    read_up_to(LAST_SECTOR + 12, 12);
    right = DATA(FLASH, 0) == 0x04030201 && DATA(FLASH, 1) == 0 && DATA(FLASH, 2) == 0xffffffffu;
    print("beyond: 4 sent and 8 received: ");
    print(right ? "4 of them in the flash, and zeros\n" : "something else\n");

    /* (The last sector has something in it again, and so has the last block.) */
    print("beyond: 40 bits of address:");
    address_bits(40);
    READ_BITS(FLASH) = 31;
    ADDRESS(FLASH) = (ALL_BYTES + 0x40) << 8;
    command(FLASH, READ);
    print(DATA(FLASH, 0) == 0x45444342 ? " read," : " something else read,");
    for (int i = 0; i < 2; i++) {
        change(i ? ERASE_BLOCK : ERASE_SECTOR, (i ? ALL_BYTES : LAST_SECTOR) << 8);
        address_bits(24);
        read_up_to((i ? ALL_BYTES : LAST_SECTOR) + 8, 4);
        print(i ? " block" : " sector");
        print(DATA(FLASH, 0) == 0xffffffffu ? " erased" : " not erased");
        print(i ? "\n" : ",");
        address_bits(40);
    }

    program_by_hand(LAST_SECTOR << 8 | 0x5a, 64, WITH_CYCLES);
    read_up_to(LAST_SECTOR + 8, 8);
    right = DATA(FLASH, 0) == 0x5a && (DATA(FLASH, 1) & 0xff) == 0;
    print("beyond: 64 bits of address: ");
    print(right ? "the register, and zeros\n" : "something else\n");

    print("beyond: the longest transfer:");
    SEND_BITS(SPI3) = READ_BITS(SPI3) = 0xffffffffu;
    print(" ");
    print_number(SEND_BITS(SPI3));
    print(" ");
    print_number(READ_BITS(SPI3));
    print("\n");

    sleep_ms(1);
    print("done\n");
    return 0;
}
