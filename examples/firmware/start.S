/* Where the processor starts: give C a stack and zeroed memory, call main,
   and switch the machine off with what main returned. */
    .section .text.start
    .globl _start
_start:
    la sp, _stack_top
    la t0, fault
    csrw mtvec, t0
    la t0, _bss_start
    la t1, _bss_end
1:  bgeu t0, t1, 2f
    sd zero, 0(t0)
    addi t0, t0, 8
    j 1b
2:  call main
    /* Writing (code << 1 | 1) to `tohost` is how a program tells Spike
       that it has finished. */
exit:
    slli a0, a0, 1
    ori a0, a0, 1
    la t0, tohost
    sd a0, 0(t0)
3:  j 3b

    /* Something went wrong (a bad address, an instruction that is not
       one): stop, and say so with exit code 255. */
    .balign 4
fault:
    li a0, 255
    j exit

    .section .tohost, "aw", @progbits
    .balign 64
    .globl tohost
tohost:
    .dword 0
    .globl fromhost
fromhost:
    .dword 0
