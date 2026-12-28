/* Where a program for the Pi starts when there is nothing under it. All
   four processors begin here; the first one goes on, and the others, which
   highball does not run, would sleep. */
    .section .text.start, "ax"
    .globl _start
_start:
    mrs  x0, mpidr_el1
    and  x0, x0, #3
    cbz  x0, 2f
1:  wfi
    b    1b
2:  adrp x0, _stack_top
    add  x0, x0, :lo12:_stack_top
    mov  sp, x0
    adrp x0, _bss_start
    add  x0, x0, :lo12:_bss_start
    adrp x1, _bss_end
    add  x1, x1, :lo12:_bss_end
3:  cmp  x0, x1
    b.hs 4f
    str  xzr, [x0], #8
    b    3b
4:  bl   main
    /* A program that returns has nothing more to do: off. */
    ldr  x1, =0xfe100000
    ldr  w0, =0x5a000555
    str  w0, [x1, #0x20]
    ldr  w0, =0x5a00000a
    str  w0, [x1, #0x24]
    ldr  w0, =0x5a000020
    str  w0, [x1, #0x1c]
5:  wfi
    b    5b
