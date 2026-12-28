/* Print the text that the SD card begins with, write another over it, and
   print what the card begins with then. */
#include "pi.h"

/* The card is behind a host controller of the usual kind (SDHCI). */
#define CARD (PERIPHERALS + 0x300000)
#define CARD_BLOCKS REG(CARD + 0x04) /* how many to move, and their size */
#define CARD_ARGUMENT REG(CARD + 0x08)
#define CARD_COMMAND REG(CARD + 0x0c)
#define CARD_ANSWER REG(CARD + 0x10)
#define CARD_DATA REG(CARD + 0x20)
#define CARD_CLOCK REG(CARD + 0x2c)
#define CARD_EVENTS REG(CARD + 0x30)
#define CARD_EVENTS_ON REG(CARD + 0x34)
enum { ANSWERED = 1 << 0, MOVED = 1 << 1, WRITABLE = 1 << 4, READABLE = 1 << 5 };
/* What goes with a command: its answer, and a block of data. */
enum { NONE = 0, LONG = 1 << 16, SHORT = 2 << 16, WRITE = 1 << 21, READ = 1 << 21 | 1 << 4 };

static union {
    uint32_t words[128];
    char text[512];
} block;

static void await(uint32_t event) {
    while (!(CARD_EVENTS & event)) {}
    CARD_EVENTS = event;
}

static uint32_t command(uint32_t number, uint32_t with, uint32_t argument) {
    CARD_ARGUMENT = argument;
    CARD_COMMAND = number << 24 | with;
    await(ANSWERED);
    return CARD_ANSWER;
}

static void print_first_block(void) {
    command(17, SHORT | READ, 0);
    await(READABLE);
    for (int i = 0; i < 128; i++) block.words[i] = CARD_DATA;
    await(MOVED);
    print(block.text);
    print("\n");
}

int main(void) {
    static const char mark[] = "the Pi was here";
    uint32_t address;

    serial_on();
    CARD_CLOCK = 1 << 0 | 1 << 2;
    while (!(CARD_CLOCK & 1 << 1)) {}
    CARD_EVENTS_ON = 0xffffffff;
    CARD_BLOCKS = 1 << 16 | 512;

    /* As every card is started: reset, asked whether it is ready until it
       is, given an address, and called by it. */
    command(0, NONE, 0);
    command(8, SHORT, 0x1aa);
    do command(55, SHORT, 0);
    while (!(command(41, SHORT, 0x40ff8000) & 1u << 31));
    command(2, LONG, 0);
    address = command(3, SHORT, 0) & 0xffff0000;
    command(7, SHORT, address);

    print_first_block();
    for (unsigned i = 0; i < sizeof mark; i++) block.text[i] = mark[i];
    command(24, SHORT | WRITE, 0);
    await(WRITABLE);
    for (int i = 0; i < 128; i++) CARD_DATA = block.words[i];
    await(MOVED);
    print_first_block();
    return 0;
}
