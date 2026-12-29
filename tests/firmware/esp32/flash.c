/* A number kept in the ESP32's flash: the how-manieth start of the program
   this is since the flash was new. Whatever starts the ESP32 again, its
   flash stays as it was last written: so the number is one higher at every
   start, until the ESP32 is flashed anew.

   At every start it reads a word from the last sector of a flash of 4 MB
   (at 0x3ff000, a long way from the program itself, which is at 0x1000):
   the number of the start before this one, or all ones, which is how a
   flash reads that has not been written. It prints which start this is, as

       flash: start 3

   Then it erases the sector, writes that number, reads the word back and
   prints it, as

       flash: wrote 3

   and "done", and ends.

   The flash chip is on the controller that the ESP32 calls SPI1, which has
   a command of its own for each thing that a flash chip is asked to do:
   the ROM loaded the program with the same. Nothing else reads the flash
   meanwhile, since the program runs from memory. */
#include "esp32.h"

#define FLASH 0x3ff42000u
#define FLASH_COMMAND REG(FLASH + 0x00)
#define FLASH_ADDRESS REG(FLASH + 0x04)   /* and in its top byte, how many bytes */
#define FLASH_STATUS REG(FLASH + 0x10)    /* the chip's own, once it has been read */
#define FLASH_USER1 REG(FLASH + 0x20)     /* its top six bits: bits of address, less one */
#define FLASH_READ_BITS REG(FLASH + 0x2c) /* bits to read, less one */
#define FLASH_DATA REG(FLASH + 0x80)
/* The commands, a bit each: the bit reads 0 again when it is done. */
#define READ (1u << 31)
#define WRITE_ENABLE (1u << 30)
#define READ_STATUS (1u << 27)
#define PROGRAM (1u << 25)
#define ERASE_SECTOR (1u << 24)

#define WORD_AT 0x3ff000u

static void command(uint32_t which) {
    FLASH_COMMAND = which;
    while (FLASH_COMMAND & which) {}
}

/* A flash chip takes its time over an erase or a write, and says in bit 0
   of its status that it is still at it. */
static void change(uint32_t which) {
    command(which);
    do command(READ_STATUS);
    while (FLASH_STATUS & 1);
}

static uint32_t read_word(uint32_t at) {
    FLASH_READ_BITS = 31;
    FLASH_ADDRESS = at | 4u << 24;
    command(READ);
    return FLASH_DATA;
}

int main(void) {
    /* Addresses of 24 bits, whatever the ROM last read with. */
    FLASH_USER1 = (FLASH_USER1 & 0x03ffffffu) | 23u << 26;

    uint32_t before = read_word(WORD_AT);
    uint32_t start = before == 0xffffffffu ? 1 : before + 1;
    print("flash: start ");
    print_number(start);
    print("\n");

    /* An erase and a write each have to be allowed first, every time. */
    command(WRITE_ENABLE);
    FLASH_ADDRESS = WORD_AT;
    change(ERASE_SECTOR);
    command(WRITE_ENABLE);
    FLASH_DATA = start;
    FLASH_ADDRESS = WORD_AT | 4u << 24;
    change(PROGRAM);

    print("flash: wrote ");
    print_number(read_word(WORD_AT));
    print("\ndone\n");
    return 0;
}
