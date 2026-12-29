/* A number that was just written to the ESP32's flash, read where the
   flash is in the processor's memory.

   A program can read its flash in two ways: by asking the controller of
   the flash chip, as flash.c does, and in its memory, where a cache shows
   the flash from 0x3f400000 on, in pages of 64 KB. A table says which page
   of the flash is where. It is how a program of any size runs, and how
   ESP-IDF checks an update of the program that it has just written.

   This erases the last sector of a flash of 4 MB, writes a number to it
   through the controller, has the cache show the page that this sector is
   in, and prints the number that it finds there, as

       mapped: 12345678

   and "done", and ends. A sector that has been erased and not yet written
   reads 4294967295. */
#include "esp32.h"

#define FLASH 0x3ff42000u
#define FLASH_COMMAND REG(FLASH + 0x00)
#define FLASH_ADDRESS REG(FLASH + 0x04) /* and in its top byte, how many bytes */
#define FLASH_STATUS REG(FLASH + 0x10)  /* the chip's own, once it has been read */
#define FLASH_USER1 REG(FLASH + 0x20)   /* its top six bits: bits of address, less one */
#define FLASH_DATA REG(FLASH + 0x80)
/* The commands, a bit each: the bit reads 0 again when it is done. */
#define WRITE_ENABLE (1u << 30)
#define READ_STATUS (1u << 27)
#define PROGRAM (1u << 25)
#define ERASE_SECTOR (1u << 24)

#define LAST_SECTOR 0x3ff000u

#define CACHE REG(DPORT + 0x40)
#define CACHE_ON (1u << 3)
#define CACHE_EMPTY (1u << 4)     /* writing a 1 has it forget what it holds, */
#define CACHE_IS_EMPTY (1u << 5)  /* and this is 1 when it has */
#define CACHE_HIDES REG(DPORT + 0x44)
#define DATA_PAGES (1u << 4) /* those from 0x3f400000 on */
#define PAGE_AT(n) REG(0x3ff10000u + 4 * (n)) /* the table for those */
#define PAGE_BYTES 0x10000u

static void command(uint32_t which) {
    FLASH_COMMAND = which;
    while (FLASH_COMMAND & which) {}
}

/* An erase and a write each have to be allowed first, and take their time,
   which bit 0 of the chip's status tells. */
static void change(uint32_t which, uint32_t address) {
    command(WRITE_ENABLE);
    FLASH_ADDRESS = address;
    command(which);
    do command(READ_STATUS);
    while (FLASH_STATUS & 1);
}

int main(void) {
    /* Addresses of 24 bits, whatever the ROM last read with. */
    FLASH_USER1 = (FLASH_USER1 & 0x03ffffffu) | 23u << 26;
    change(ERASE_SECTOR, LAST_SECTOR);
    FLASH_DATA = 12345678;
    change(PROGRAM, LAST_SECTOR | 4u << 24);

    CACHE &= ~CACHE_ON;
    PAGE_AT(0) = LAST_SECTOR / PAGE_BYTES;
    CACHE |= CACHE_EMPTY;
    while (!(CACHE & CACHE_IS_EMPTY)) {}
    CACHE_HIDES &= ~DATA_PAGES;
    CACHE |= CACHE_ON;

    print("mapped: ");
    print_number(REG(0x3f400000u + LAST_SECTOR % PAGE_BYTES));
    print("\ndone\n");
    return 0;
}
