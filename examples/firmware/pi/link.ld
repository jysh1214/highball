/* Everything in one piece where a Pi's programs go, then a 64 KiB stack. */
ENTRY(_start)
SECTIONS {
  . = 0x80000;
  .text : { *(.text.start) *(.text*) }
  .rodata : { *(.rodata*) }
  .data : { *(.data*) }
  . = ALIGN(16);
  _bss_start = .;
  .bss : { *(.bss*) *(COMMON) }
  . = ALIGN(16);
  _bss_end = .;
  . += 0x10000;
  . = ALIGN(16);
  _stack_top = .;
  /DISCARD/ : { *(.comment) *(.note*) *(.eh_frame*) }
}
