/* A program whose request to the host is there before it runs.
 *
 * Spike looks at the `tohost` word as soon as a program is loaded, before
 * the processor has taken a step, and does what it finds there. Here that is
 * a system call about the file `highball-victim`, already in the image: to
 * remove it (early-unlink.elf) or to open it for reading (early-open.elf).
 *
 * All the program itself does is print what the host answered, as sixteen
 * hex digits: the first word of the request, which starts out as the number
 * of the call and is overwritten with its result. On a breadboard that must
 * be ffffffffffffffff, "not permitted", as for any request that running
 * code makes (see escape.c): the simulator is confined before the program
 * is loaded, not merely before it runs.
 */
#ifdef OPEN
#define CALL 56             /* openat */
#else
#define CALL 35             /* unlinkat */
#endif

    .section .text.start
    .globl _start
_start:
    la   t0, request
    ld   t1, 0(t0)
    li   t2, 0x10000000     /* the serial port */
    li   t3, 60
1:  srl  t4, t1, t3
    andi t4, t4, 15
    addi t5, t4, -10
    bltz t5, 2f
    addi t4, t4, 'a' - '0' - 10
2:  addi t4, t4, '0'
    sb   t4, 0(t2)
    addi t3, t3, -4
    bgez t3, 1b
    li   t4, '\n'
    sb   t4, 0(t2)
    la   t0, tohost         /* and that is all: the program ends, well */
    li   t1, 1
    sd   t1, 0(t0)
3:  wfi
    j    3b

    .section .tohost, "aw", @progbits
    .balign 64
    .globl tohost
tohost:
    .dword request
    .globl fromhost
fromhost:
    .dword 0

    .data
    .balign 64
request:
    .dword CALL
    .dword -100             /* a name, from the directory Spike runs in */
    .dword name
    .dword 16               /* its length, with the zero at the end */
    .dword 0, 0, 0, 0       /* no flags: to open is to open for reading */
name:
    .asciz "highball-victim"
