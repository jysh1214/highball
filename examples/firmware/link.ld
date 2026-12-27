/* Everything in one piece at the start of memory, then a 64 KiB stack. */
ENTRY(_start)
SECTIONS {
  . = 0x80000000;
  .text : { *(.text.start) *(.text*) }
  .rodata : { *(.rodata*) *(.srodata*) }
  .tohost : { *(.tohost) }
  .data : { *(.data*) *(.sdata*) }
  . = ALIGN(8);
  _bss_start = .;
  .bss : { *(.bss*) *(.sbss*) *(COMMON) }
  . = ALIGN(8);
  _bss_end = .;
  . += 0x10000;
  . = ALIGN(16);
  _stack_top = .;
  /DISCARD/ : { *(.comment) *(.riscv.attributes) *(.note*) *(.eh_frame*) }
}
