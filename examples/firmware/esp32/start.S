/* Where a program for the ESP32 starts when there is nothing under it, and
   what the processor needs of it while it runs.

   The ESP32's own ROM starts the program: it reads it from the flash at
   0x1000, where it looks for a bootloader, puts it in memory and calls it.
   From there on nothing of the ROM is used, and of what it has set up
   only the serial port is kept as it is.

   The first kilobyte is the processor's table of vectors, sixteen slots of
   64 bytes. The first six are for the windowed ABI, which is what the
   compiler makes unless told otherwise: a call does not save registers, it
   moves on to fresh ones, of which the processor has 64; when they have
   run out, the oldest call's are put in memory, and got back when it is
   returned to. Every ESP32 program has these same six, the ROM too: the
   ABI leaves nothing in them to choose. */

#define TOP 0xf /* PS.INTLEVEL: nothing gets in */

    /* Said so that the .elf is the same wherever it is built: without it
       the linker names this part after the compiler's temporary file. */
    .file "start.S"

    .section .vectors, "ax"
    .globl _vectors, _wake, _vectors_end /* link.ld checks where they are */
_vectors:
    /* 0x000: put away the registers of a call that went on with `call4` */
    s32e  a0, a5, -16
    s32e  a1, a5, -12
    s32e  a2, a5, -8
    s32e  a3, a5, -4
    rfwo
    .balign 64
    /* 0x040: and get them back */
_back4:
    l32e  a0, a5, -16
    l32e  a1, a5, -12
    l32e  a2, a5, -8
    l32e  a3, a5, -4
    rfwu
    .balign 64
    /* 0x080: the same for one that went on with `call8`, which has four
       more: those go at the top of its own stack frame */
    s32e  a0, a9, -16
    l32e  a0, a1, -12
    s32e  a1, a9, -12
    s32e  a2, a9, -8
    s32e  a3, a9, -4
    s32e  a4, a0, -32
    s32e  a5, a0, -28
    s32e  a6, a0, -24
    s32e  a7, a0, -20
    rfwo
    .balign 64
    /* 0x0c0 */
_back8:
    l32e  a0, a9, -16
    l32e  a1, a9, -12
    l32e  a2, a9, -8
    l32e  a7, a1, -12
    l32e  a3, a9, -4
    l32e  a4, a7, -32
    l32e  a5, a7, -28
    l32e  a6, a7, -24
    l32e  a7, a7, -20
    rfwu
    .balign 64
    /* 0x100: and with `call12`, which has eight more */
    s32e  a0, a13, -16
    l32e  a0, a1, -12
    s32e  a1, a13, -12
    s32e  a2, a13, -8
    s32e  a3, a13, -4
    s32e  a4, a0, -48
    s32e  a5, a0, -44
    s32e  a6, a0, -40
    s32e  a7, a0, -36
    s32e  a8, a0, -32
    s32e  a9, a0, -28
    s32e  a10, a0, -24
    s32e  a11, a0, -20
    rfwo
    .balign 64
    /* 0x140 */
_back12:
    l32e  a0, a13, -16
    l32e  a1, a13, -12
    l32e  a2, a13, -8
    l32e  a11, a1, -12
    l32e  a3, a13, -4
    l32e  a4, a11, -48
    l32e  a5, a11, -44
    l32e  a6, a11, -40
    l32e  a7, a11, -36
    l32e  a8, a11, -32
    l32e  a9, a11, -28
    l32e  a10, a11, -24
    l32e  a11, a11, -20
    rfwu
    .balign 64
    /* 0x180 to 0x2c0: interrupts of levels 2 to 5, the debugger's, and the
       one that cannot be masked. Nothing here turns any of them on. */
    j     _fault
    .balign 64
    j     _fault
    .balign 64
    j     _fault
    .balign 64
    j     _fault
    .balign 64
    j     _fault
    .balign 64
    j     _fault
    .balign 64
    /* 0x300: what 0x340 is for, were the program not in user mode */
    j     _fault
    .balign 64
    /* 0x340: an interrupt of level 1, a stack that is to move (below), or
       something gone wrong. An interrupt is not taken by the program: it
       wakes it (see wait_for() in esp32.h), and so that it does not come
       again at once, all of them are turned off. The program turns on
       again what it waits for. */
_wake:
    wsr.excsave1 a0
    rsr.exccause a0
    beqi  a0, 4, 1f
    beqi  a0, 5, _move_stack
    j     _fault
1:  movi  a0, 0
    wsr.intenable a0
    rsync
    rsr.excsave1 a0
    rfe
    .balign 64
    /* 0x380: no vector's, and so the place for what 0x340 has no room
       for. A function that makes room on its stack as it goes (for an
       array whose length is not known until then, say) moves its stack
       pointer, and just under that is where the registers of the function
       that called it are put away. So the processor lets the stack move
       only while those registers are still in their place, and comes here
       when they are not: they are got back, as they would be at the
       return, and the instruction is tried again. Which of the three
       routines above gets them back is told by the two highest bits of
       the address that the function returns to. */
_move_stack:
    rsr.windowbase a0
    rotw  -1 /* the function's a0 to a3 are a4 to a7 from here */
    rsr.ps a2
    extui a3, a2, 8, 4
    xor   a3, a3, a4
    rsr.excsave1 a4 /* its a0 again, as it was */
    slli  a3, a3, 8
    xor   a2, a2, a3
    wsr.ps a2 /* PS.OWB: the registers to come back to are the function's */
    rsync
    bbsi  a4, 31, 2f
    j     _back4
2:  rotw  -1
    bbsi  a8, 30, 3f
    j     _back8
3:  rotw  -1
    j     _back12
    .balign 64
    /* 0x3c0: something gone wrong while the processor was already
       dealing with it */
    j     _fault
    .balign 64
_vectors_end:

    .section .text.start, "ax"
    .literal_position
    .balign 4
    .globl _start
    .type _start, @function
_start:
    movi  a0, 0
    wsr.intenable a0
    movi  a2, _vectors
    wsr.vecbase a2
    /* One frame of registers, the first; and the stack. */
    movi  a1, 1
    wsr.windowstart a1
    wsr.windowbase a0
    rsync
    movi  a0, 0
    movi  a1, _stack_top
    /* User mode, register windows, interrupts let in: 0x40020. */
    movi  a2, 0x40020
    wsr.ps a2
    movi  a2, 1
    wsr.cpenable a2 /* floating point */
    rsync
    /* An ESP32 that starts from its flash has two watchdogs running, for
       a bootloader to stop: the real-time clock's and the first timer
       group's. Within a second one of them would start the ESP32 again.
       Each takes a key before it listens. */
    movi  a2, 0x3ff48000
    movi  a3, 0x50d83aa1
    movi  a4, 0
    s32i  a3, a2, 0xa4 /* RTC_CNTL_WDTWPROTECT */
    s32i  a4, a2, 0x8c /* RTC_CNTL_WDTCONFIG0 */
    s32i  a4, a2, 0xa4
    movi  a2, 0x3ff5f000
    s32i  a3, a2, 0x64 /* TIMG0_WDTWPROTECT */
    s32i  a4, a2, 0x48 /* TIMG0_WDTCONFIG0 */
    s32i  a4, a2, 0x64
    /* Memory that C takes to be zero. */
    movi  a2, _bss_start
    movi  a3, _bss_end
2:  bgeu  a2, a3, 3f
    s32i  a4, a2, 0
    addi  a2, a2, 4
    j     2b
    /* With `call4`, not `call8` or `call12`: this has no stack frame of
       its own for four or eight more registers to be put away in. */
3:  call4 main
    /* A program that returns has nothing more to do. */
    movi  a2, 0
    wsr.intenable a2
4:  waiti 0
    j     4b
    .size _start, . - _start

    /* Where the second processor starts, once start_second() in esp32.h
       has said so. It comes here from its own ROM, which does for it what
       the first one's does but for the flash: it makes its registers and
       its memory ready, takes a stack, and then goes round and round until
       it finds an address in the register that start_second() writes last
       (DPORT_APPCPU_CTRL_D), and calls it. Here it takes the address away
       again, which tells the first processor that it has come; has the same
       vectors and a stack of its own; and does the work it was given. */
    .literal_position
    .balign 4
    .globl _start_second
    .type _start_second, @function
_start_second:
    movi  a0, 0
    wsr.intenable a0
    movi  a2, 0x3ff00000
    s32i  a0, a2, 0x38 /* DPORT_APPCPU_CTRL_D */
    movi  a2, _vectors
    wsr.vecbase a2
    movi  a1, 1
    wsr.windowstart a1
    wsr.windowbase a0
    rsync
    movi  a0, 0
    movi  a1, _second_stack_top
    movi  a2, 0x40020
    wsr.ps a2
    movi  a2, 1
    wsr.cpenable a2
    rsync
    movi  a2, _second_work
    l32i  a2, a2, 0
    callx4 a2
    movi  a2, 0
    wsr.intenable a2
5:  waiti 0
    j     5b
    .size _start_second, . - _start_second

    /* Something went wrong: an address that is not there, an instruction
       that is not one, a division by zero. Say what and where on the
       serial port, as

           fault 28 at 0x400805a3, address 0x00000000

       (the number is the processor's EXCCAUSE: 0 an instruction that is
       not one, 6 a division by zero, 28 and 29 a read and a write where
       there is nothing), and stop: this processor does, the other goes on.
       This uses no memory: the stack may be what went wrong. */
    .literal_position
    .balign 4
_fault:
    movi  a0, 0
    wsr.intenable a0
    movi  a1, 1
    wsr.windowstart a1
    wsr.windowbase a0
    rsync
    movi  a2, TOP
    wsr.ps a2
    rsync
    movi  a6, 0x3ff40000 /* UART0 */
    movi  a2, _fault_text
    call0 _fault_print
    rsr.exccause a3
    movi  a4, 10
    quou  a5, a3, a4
    remu  a3, a3, a4
    addi  a2, a5, '0'
    call0 _fault_put
    addi  a2, a3, '0'
    call0 _fault_put
    movi  a2, _fault_at
    call0 _fault_print
    rsr.epc1 a3
    call0 _fault_hex
    movi  a2, _fault_address
    call0 _fault_print
    rsr.excvaddr a3
    call0 _fault_hex
    movi  a2, '\r'
    call0 _fault_put
    movi  a2, '\n'
    call0 _fault_put
6:  waiti TOP
    j     6b

    /* Send the character in a2. (a6 is the serial port; a7 is used.) */
_fault_put:
    l32i  a7, a6, 0x1c
    extui a7, a7, 16, 8
    bgeui a7, 64, _fault_put
    s32i  a2, a6, 0
    ret
    /* Send the text at a2, which ends with a zero. (a8 and a9 are used.) */
_fault_print:
    mov   a8, a0
    mov   a9, a2
7:  l8ui  a2, a9, 0
    beqz  a2, 8f
    call0 _fault_put
    addi  a9, a9, 1
    j     7b
8:  jx    a8
    /* Send a3 as eight hexadecimal digits. (a8, a9 and a10 are used.) */
_fault_hex:
    mov   a8, a0
    movi  a9, 8
9:  extui a2, a3, 28, 4
    slli  a3, a3, 4
    movi  a10, '0'
    blti  a2, 10, 10f
    movi  a10, 'a' - 10
10: add   a2, a2, a10
    call0 _fault_put
    addi  a9, a9, -1
    bnez  a9, 9b
    jx    a8

    .section .rodata
_fault_text:
    .asciz "\r\nfault "
_fault_at:
    .asciz " at 0x"
_fault_address:
    .asciz ", address 0x"

    /* What the second processor is to do: start_second() says. */
    .bss
    .balign 4
    .globl _second_work
_second_work:
    .space 4
