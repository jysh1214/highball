/* One word of the ESP32's flash, read in every way that firmware reads it.

   A flash chip can be asked for its data on one, two or four lines, and be
   given the address on as many. For each of these it has a command, and
   each has its own number of clock cycles between the address and the data.
   ESP-IDF gives it one cycle more at 40 MHz and two more at 80 MHz, to
   allow for the time that the answer takes through the pads; so does the
   ROM, which divides the address and the cycles otherwise.

   The word is the first of this program's own image, at 0x1000: its first
   byte is 0xe9, by which the ROM knows an image. It is read with the
   controller's own command for a plain read first, and printed, as

       quad: the flash has 537002729

   and then in each of the ways, with no cycle more, with one and with two:

       plain same same same

   or, for "same", the number that came instead. Then it prints "done".

   (The chip's clock stays as the ROM has set it, which an ESP32 on the
   board does not mind. A real one wants the cycles that go with its clock
   and no others.) */
#include "esp32.h"

#define FLASH 0x3ff42000u
#define FLASH_COMMAND REG(FLASH + 0x00)
#define FLASH_ADDRESS REG(FLASH + 0x04)
#define FLASH_CONTROL REG(FLASH + 0x08)    /* on how many lines */
#define FLASH_STATUS REG(FLASH + 0x10)
#define FLASH_USER REG(FLASH + 0x1c)       /* what a command of one's own is made of: */
#define FLASH_USER1 REG(FLASH + 0x20)      /* bits of address and cycles, less one each */
#define FLASH_USER2 REG(FLASH + 0x24)      /* the command, and its bits, less one */
#define FLASH_WRITE_BITS REG(FLASH + 0x28) /* bits to send, less one */
#define FLASH_READ_BITS REG(FLASH + 0x2c)  /* bits to receive, less one */
#define FLASH_DATA REG(FLASH + 0x80)
/* FLASH_COMMAND */
#define READ (1u << 31)
#define WRITE_ENABLE (1u << 30)
#define READ_STATUS (1u << 27)
#define OWN (1u << 18)
/* FLASH_CONTROL */
#define FAST (1u << 13)
#define DUAL_OUTPUT (FAST | 1u << 14)
#define QUAD_OUTPUT (FAST | 1u << 20)
#define DUAL (FAST | 1u << 23)
#define QUAD (FAST | 1u << 24)
/* FLASH_USER */
#define WITH_COMMAND (1u << 31)
#define WITH_ADDRESS (1u << 30)
#define WITH_CYCLES (1u << 29)
#define RECEIVE (1u << 28)
#define SEND (1u << 27)

#define IMAGE_AT 0x1000u

static const struct way {
    const char *name;
    uint32_t command, lines, address_bits, cycles;
    uint32_t address; /* the first bit to be sent is the highest */
} ways[] = {
    /* As ESP-IDF does it. After an address on two or four lines come 8 bits
       that say how the read goes on: 4 of them count as address. */
    {"plain", 0x03, 0, 24, 0, IMAGE_AT << 8},
    {"fast", 0x0b, FAST, 24, 8, IMAGE_AT << 8},
    {"dual output", 0x3b, DUAL_OUTPUT, 24, 8, IMAGE_AT << 8},
    {"quad output", 0x6b, QUAD_OUTPUT, 24, 8, IMAGE_AT << 8},
    {"dual", 0xbb, DUAL, 28, 2, IMAGE_AT << 8},
    {"quad", 0xeb, QUAD, 28, 5, IMAGE_AT << 8},
    /* As the ROM does it, where that is different: all 8 do. */
    {"dual by the ROM", 0xbb, DUAL, 32, 0, IMAGE_AT << 8},
    {"quad by the ROM", 0xeb, QUAD, 32, 4, IMAGE_AT << 8},
    /* The command for flashes of more than 16 MB, which others know too: it
       takes 32 bits of address. */
    {"quad with a long address", 0xec, QUAD, 36, 5, IMAGE_AT},
};

static void command(uint32_t which) {
    FLASH_COMMAND = which;
    while (FLASH_COMMAND & which) {}
}

/* Two of a flash chip's four data lines have another use until bit 1 of its
   second status register is set. */
static void use_four_lines(void) {
    command(WRITE_ENABLE);
    FLASH_USER = WITH_COMMAND | SEND;
    FLASH_USER2 = 7u << 28 | 0x31;
    FLASH_WRITE_BITS = 7;
    FLASH_DATA = 2;
    command(OWN);
    do command(READ_STATUS);
    while (FLASH_STATUS & 1);
}

static uint32_t read_by(const struct way *way, uint32_t more) {
    uint32_t cycles = way->cycles + more;
    FLASH_CONTROL = (FLASH_CONTROL & ~(DUAL_OUTPUT | QUAD_OUTPUT | DUAL | QUAD)) | way->lines;
    FLASH_USER = WITH_COMMAND | WITH_ADDRESS | RECEIVE | (cycles ? WITH_CYCLES : 0);
    FLASH_USER1 = (way->address_bits - 1) << 26 | (cycles ? cycles - 1 : 0);
    FLASH_USER2 = 7u << 28 | way->command;
    FLASH_READ_BITS = 31;
    FLASH_ADDRESS = way->address;
    command(OWN);
    return FLASH_DATA;
}

int main(void) {
    FLASH_USER1 = (FLASH_USER1 & 0x03ffffffu) | 23u << 26;
    FLASH_READ_BITS = 31;
    FLASH_ADDRESS = IMAGE_AT;
    command(READ);
    uint32_t there = FLASH_DATA;
    print("quad: the flash has ");
    print_number(there);
    print("\n");

    use_four_lines();
    for (unsigned i = 0; i < sizeof ways / sizeof *ways; i++) {
        print(ways[i].name);
        for (uint32_t more = 0; more < 3; more++) {
            uint32_t got = read_by(&ways[i], more);
            print(" ");
            if (got == there) print("same");
            else print_number(got);
        }
        print("\n");
    }
    print("done\n");
    return 0;
}
