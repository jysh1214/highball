/* Print the device tree that this was started with: a line for each of its
   properties, with the path of the node, the name, and the value as
   hexadecimal digits. This is a kernel, as far as the Pi is concerned: not
   an ELF file but the bare image, which is started at its first byte, with
   the address of the tree in x0. */
#include "pi.h"

__asm__(".section .text.start, \"ax\"\n"
        ".globl _start\n"
        "_start: ldr x1, =_stack_top\n"
        "mov sp, x1\n"
        "b print_tree\n");

/* A tree is made of words, the most significant byte first. */
static uint32_t word(const uint8_t *at) {
    return (uint32_t)at[0] << 24 | at[1] << 16 | at[2] << 8 | at[3];
}
static uint32_t whole_words(uint32_t bytes) { return (bytes + 3) & ~3u; }

static void print_byte(uint8_t byte) {
    static const char digits[] = "0123456789abcdef";
    put(digits[byte >> 4]);
    put(digits[byte & 15]);
}

void print_tree(const uint8_t *tree) {
    const uint8_t *at = tree + word(tree + 8);
    const char *names = (const char *)tree + word(tree + 12);
    const char *path[16];
    int depth = 0;

    serial_on();
    for (;;) {
        uint32_t kind = word(at), size = 0;
        at += 4;
        switch (kind) {
        case 1: /* a node begins, with its name */
            path[depth++] = (const char *)at;
            while (at[size++]) {}
            at += whole_words(size);
            break;
        case 2: /* and ends */
            depth--;
            break;
        case 3: /* a property: how long it is, where its name is, its value */
            size = word(at);
            for (int i = 1; i < depth; i++) {
                put('/');
                print(path[i]);
            }
            put(':');
            print(names + word(at + 4));
            put('=');
            at += 8;
            for (uint32_t i = 0; i < size; i++) print_byte(at[i]);
            print("\n");
            at += whole_words(size);
            break;
        case 4: /* nothing: something was taken out here */
            break;
        default: /* the end */
            power_off();
        }
    }
}
